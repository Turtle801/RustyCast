//! Annonces sur le réseau local : trouver les récepteurs, et faire connaître ce PC aux téléphones.
use crate::net::is_local;
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub host: Ipv4Addr,
    pub port: u16,
}

pub struct Network {
    daemon: ServiceDaemon,
    found: Arc<Mutex<BTreeMap<String, Found>>>,
}

/// Adresses de ce PC sur un réseau domestique, sans Tailscale ni la boucle locale.
fn home_addresses() -> Vec<IpAddr> {
    if_addrs::get_if_addrs().unwrap_or_default().into_iter().map(|i| i.ip()).filter(|a| a.is_ipv4() && is_local(*a) && !a.is_loopback()).collect()
}

impl Network {
    pub fn start(changed: impl Fn() + Send + 'static) -> anyhow::Result<Self> {
        let daemon = ServiceDaemon::new()?;
        daemon.disable_interface(IfKind::All)?;
        for a in home_addresses() {
            daemon.enable_interface(IfKind::Addr(a))?;
        }
        let events = daemon.browse("_novacast._tcp.local.")?;
        let found: Arc<Mutex<BTreeMap<String, Found>>> = Arc::default();
        let list = found.clone();
        std::thread::spawn(move || {
            while let Ok(e) = events.recv() {
                match e {
                    ServiceEvent::ServiceResolved(s) => {
                        let name = s.get_fullname().trim_end_matches("._novacast._tcp.local.").to_owned();
                        let Some(host) = s.get_addresses_v4().into_iter().find(|a| is_local((*a).into())) else { continue };
                        list.lock().unwrap().insert(s.get_fullname().to_owned(), Found { name, host, port: s.get_port() });
                    }
                    ServiceEvent::ServiceRemoved(_, full) => {
                        list.lock().unwrap().remove(&full);
                    }
                    _ => continue,
                }
                changed();
            }
        });
        Ok(Self { daemon, found })
    }

    pub fn receivers(&self) -> Vec<Found> {
        self.found.lock().unwrap().values().cloned().collect()
    }

    /// Annonce le serveur de mises à jour. Le nom contient l'identité du PC : il est unique.
    pub fn announce(&self, id: &str, port: u16) -> anyhow::Result<()> {
        let host = format!("rustycast-{id}.local.");
        let info = ServiceInfo::new("_novacast-pc._tcp.local.", &format!("RustyCast PC {id}"), &host, &*home_addresses(), port, &[("id", id)][..])?;
        self.daemon.register(info)?;
        Ok(())
    }
}

impl Drop for Network {
    fn drop(&mut self) {
        let _ = self.daemon.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Demande un vrai récepteur allumé : `cargo test -- --ignored`.
    #[test]
    #[ignore = "utilise le réseau de la maison"]
    fn sees_the_receiver_and_is_seen() {
        let n = Network::start(|| {}).unwrap();
        n.announce("essai", 8790).unwrap();
        std::thread::sleep(std::time::Duration::from_secs(8));
        let all = n.receivers();
        println!("{all:?}");
        assert!(!all.is_empty());
    }
}
