//! Liaison avec le récepteur. Toujours par la carte du réseau local : sur ce PC, Tailscale
//! capterait sinon le trafic et lui ferait faire un détour.
use anyhow::{Context, bail};
use serde_json::Value;
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::time::Duration;

/// Adresse privée d'une maison. Exclut Internet et les adresses de Tailscale.
pub fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_private() || a.is_loopback() || a.is_link_local(),
        IpAddr::V6(a) => a.is_loopback() || a.to_ipv4_mapped().is_some_and(|a| is_local(a.into())),
    }
}

fn same_network(a: Ipv4Addr, mask: Ipv4Addr, b: Ipv4Addr) -> bool {
    u32::from(a) & u32::from(mask) == u32::from(b) & u32::from(mask)
}

/// Notre adresse sur le réseau de la cible.
fn source_for(target: Ipv4Addr) -> anyhow::Result<Ipv4Addr> {
    if target.is_loopback() {
        return Ok(Ipv4Addr::LOCALHOST);
    }
    if_addrs::get_if_addrs()?
        .into_iter()
        .filter_map(|i| match i.addr {
            if_addrs::IfAddr::V4(a) if same_network(a.ip, a.netmask, target) => Some(a.ip),
            _ => None,
        })
        .next()
        .context("Le récepteur n'est pas sur le même réseau que ce PC.")
}

pub fn udp(target: SocketAddrV4) -> anyhow::Result<UdpSocket> {
    let s = UdpSocket::bind((source_for(*target.ip())?, 0))?;
    s.connect(target)?;
    let _ = socket2::SockRef::from(&s).set_send_buffer_size(1 << 20);
    Ok(s)
}

/// Refus du récepteur, avec un texte affichable.
#[derive(Debug)]
pub struct Refused {
    pub status: u16,
    pub message: String,
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}
impl std::error::Error for Refused {}

pub fn connect(to: SocketAddrV4) -> anyhow::Result<TcpStream> {
    let s = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::STREAM, None)?;
    s.bind(&SocketAddr::from((source_for(*to.ip())?, 0)).into())?;
    s.connect_timeout(&SocketAddr::V4(to).into(), Duration::from_secs(3)).context("Récepteur injoignable.")?;
    Ok(s.into())
}

/// Une requête, une connexion. Le corps vide vaut `Value::Null`.
pub fn request(to: SocketAddrV4, method: &str, path: &str, token: Option<&str>, body: Option<&Value>) -> anyhow::Result<Value> {
    let mut s = connect(to)?;
    s.set_read_timeout(Some(Duration::from_secs(12)))?;
    let body = body.map(Value::to_string).unwrap_or_default();
    let auth = token.map(|t| format!("Authorization: Bearer {t}\r\n")).unwrap_or_default();
    s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: {to}\r\nConnection: close\r\nContent-Type: application/json\r\n{auth}Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes())?;
    let mut raw = vec![];
    s.take(64 * 1024).read_to_end(&mut raw).context("Le récepteur ne répond pas.")?;
    parse(&raw)
}

fn parse(raw: &[u8]) -> anyhow::Result<Value> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").context("Réponse illisible du récepteur.")?;
    let head = std::str::from_utf8(&raw[..end])?;
    let status: u16 = head.split(' ').nth(1).and_then(|s| s.parse().ok()).context("Réponse illisible du récepteur.")?;
    let body = &raw[end + 4..];
    let json: Value = if body.is_empty() { Value::Null } else { serde_json::from_slice(body).unwrap_or(Value::Null) };
    if !(200..300).contains(&status) {
        let message = json["error"]["message"].as_str().map_or(format!("Erreur {status}"), String::from);
        bail!(Refused { status, message });
    }
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_home_addresses() {
        for ok in ["192.168.1.42", "10.0.0.2", "127.0.0.1", "::ffff:192.168.1.4"] {
            assert!(is_local(ok.parse().unwrap()), "{ok}");
        }
        for no in ["8.8.8.8", "100.100.100.100", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!is_local(no.parse().unwrap()), "{no}");
        }
        assert!(same_network([192, 168, 1, 15].into(), [255, 255, 255, 0].into(), [192, 168, 1, 129].into()));
        assert!(!same_network([192, 168, 56, 1].into(), [255, 255, 255, 0].into(), [192, 168, 1, 129].into()));
    }

    #[test]
    fn answers_and_refusals() {
        assert_eq!(parse(b"HTTP/1.1 202 Accepted\r\nx: y\r\n\r\n").unwrap(), Value::Null);
        assert_eq!(parse(b"HTTP/1.1 200 OK\r\n\r\n{\"port\":5}").unwrap()["port"], 5);
        let e = parse("HTTP/1.1 401 X\r\n\r\n{\"error\":{\"message\":\"Non associé.\"}}".as_bytes()).unwrap_err();
        assert_eq!(e.downcast_ref::<Refused>().map(|r| (r.status, r.message.as_str())), Some((401, "Non associé.")));
        assert!(parse(b"bonjour").is_err());
    }
}
