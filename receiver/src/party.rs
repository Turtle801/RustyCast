//! Mode fête : les invités ajoutent des musiques depuis une page web ouverte par QR code.
use crate::display;
use qrcodegen::{QrCode, QrCodeEcc};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::path::Path;
use std::time::{Duration, Instant};

/// Un invité ne peut pas remplir la file à lui seul.
pub const PER_GUEST: usize = 5;
/// Avec les QR codes affichés, l'écran reste allumé tant que quelqu'un ajoute de la musique.
const AWAKE: Duration = Duration::from_secs(4 * 3600);

pub struct Party {
    /// Secret contenu dans le QR code : il change à chaque fête.
    pub code: String,
    pub show: bool,
    pub new_year: Option<crate::scene::Countdown>,
    pub active: Instant,
}

impl Party {
    pub fn new() -> Self {
        const LETTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
        let mut raw = [0u8; 12];
        rustycast_common::auth::fill_random(&mut raw);
        Self { new_year:None, code: raw.iter().map(|b| char::from(LETTERS[usize::from(b % 32)])).collect(), show: true, active: Instant::now() }
    }
    // Reprise unique d'une fête vide pendant une mise à jour contrôlée.
    pub fn handoff(dir:&Path)->Option<Self>{
        use std::os::unix::fs::PermissionsExt;
        let path=dir.join("party-handoff.json");
        let meta=path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.permissions().mode()&0o077!=0 || meta.len()>256 {return None}
        let (code,show):(String,bool)=serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
        if code.len()!=12 || !code.bytes().all(|c|b"abcdefghijkmnpqrstuvwxyz23456789".contains(&c)) {return None}
        std::fs::remove_file(path).ok()?;
        if meta.modified().ok()?.elapsed().ok()?>Duration::from_secs(30){return None}
        Some(Self{code,show,new_year:None,active:Instant::now()})
    }
    pub fn keeps_awake(&self) -> bool {
        self.show && self.active.elapsed() < AWAKE
    }
}

/// Ce que voient les téléphones associés.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Shown {
    #[serde(skip)]
    pub code: String,
    /// Page des invités, absente sans réseau.
    pub url: Option<String>,
    pub qr: bool,
    pub new_year:Option<crate::scene::Countdown>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Wifi {
    pub ssid: String,
    #[serde(default)]
    pub password: String,
}

impl Wifi {
    pub fn valid(&self) -> bool {
        let p = self.password.len();
        (1..=32).contains(&self.ssid.len()) && (p == 0 || (8..=64).contains(&p)) && !self.ssid.chars().chain(self.password.chars()).any(char::is_control)
    }
    pub fn load(dir: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(dir.join("wifi.json")).ok()?).ok()
    }
    /// Le mot de passe n'est lisible que par le compte du service.
    pub fn save(&self, dir: &Path) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let tmp = dir.join("wifi.tmp");
        let _ = std::fs::remove_file(&tmp);
        std::fs::File::options().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(&serde_json::to_vec(self)?)?;
        std::fs::rename(tmp, dir.join("wifi.json"))
    }
    /// Texte compris par l'appareil photo d'Android et d'iOS.
    pub fn qr_text(&self) -> String {
        let esc = |s: &str| s.chars().flat_map(|c| matches!(c, '\\' | ';' | ',' | ':' | '"').then_some('\\').into_iter().chain([c])).collect::<String>();
        if self.password.is_empty() { format!("WIFI:T:nopass;S:{};;", esc(&self.ssid)) } else { format!("WIFI:T:WPA;S:{};P:{};;", esc(&self.ssid), esc(&self.password)) }
    }
}

/// Notre adresse sur le réseau de la maison. Aucun paquet n'est envoyé.
pub fn address() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect("192.0.2.1:9").ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(a) if a.is_private() => Some(a),
        _ => None,
    }
}

/// Identifiant d'une vidéo YouTube dans un texte partagé. Rien d'autre n'est accepté des invités.
pub fn video_id(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|w| {
        let at = w.find("http://").or_else(|| w.find("https://")).map_or(0, |i| i + w[i..].find("//").unwrap_or(0) + 2);
        let (host, rest) = w[at..].split_once('/')?;
        let host = host.to_ascii_lowercase();
        let host = ["www.", "m.", "music."].iter().find_map(|p| host.strip_prefix(p)).unwrap_or(&host).to_owned();
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let id = match (host.as_str(), path.split('/').collect::<Vec<_>>().as_slice()) {
            ("youtu.be", [id, ..]) => id,
            ("youtube.com", ["watch", ..]) => query.split(['&', '#']).find_map(|p| p.strip_prefix("v="))?,
            ("youtube.com", ["shorts" | "live" | "embed", id, ..]) => id,
            _ => return None,
        };
        let id: String = id.chars().take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')).collect();
        (id.len() == 11).then_some(id)
    })
}

/// QR code sur fond blanc, coin haut gauche en (x, y), et sa largeur. Un module fait `m` points.
fn qr(text: &str, x: usize, y: usize, m: usize) -> Option<(String, usize)> {
    let q = QrCode::encode_text(text, QrCodeEcc::Low).ok()?;
    let n = q.size();
    // Quatre modules blancs autour : sans eux, beaucoup de téléphones ne lisent rien.
    let side = (n as usize + 8) * m;
    let mut path = String::new();
    for r in 0..n {
        let mut c = 0;
        while c < n {
            let from = c;
            while c < n && q.get_module(c, r) {
                c += 1;
            }
            if c > from {
                let (l, t, r2, b) = ((from as usize + 4) * m, (r as usize + 4) * m, (c as usize + 4) * m, (r as usize + 5) * m);
                path += &format!("m {l} {t} l {r2} {t} {r2} {b} {l} {b} ");
            }
            c += 1;
        }
    }
    let head = format!("{{\\an7\\pos({x},{y})\\bord0\\shad0\\p1");
    // Le chemin noir commence au coin du fond : libass place un dessin d'après son propre cadre.
    Some((format!("{head}\\c&HFFFFFF&}}m 0 0 l {side} 0 {side} {side} 0 {side}\n{head}\\c&H000000&}}m 0 0 l 0 0 {path}m {side} {side} l {side} {side}"), side))
}

fn text(an: u8, x: usize, y: usize, size: u32, color: &str, s: &str) -> String {
    format!("{{\\an{an}\\pos({x},{y})\\fs{size}\\bord0\\shad0\\c&H{color}&}}{s}")
}

const PAPER: &str = "F2F6F7";
const MIST: &str = "B8C4C8";
const AMBER: &str = "5CC8FF";

/// Grand écran d'accueil de la fête : le Wi-Fi d'abord, puis la page.
pub fn home(url: Option<&str>, wifi: Option<&Wifi>, line: &str) -> String {
    let mut out = vec![text(7, 72, 48, 64, PAPER, "Mode fête"), text(1, 72, 676, 32, AMBER, &display::escape(line))];
    let join = wifi.map(|w| ("Rejoins le Wi-Fi", w.qr_text(), display::escape(&w.ssid)));
    let add = url.map(|u| ("Ajoute ta musique", u.to_owned(), "Avec un lien YouTube".to_owned()));
    let cards: Vec<_> = join.into_iter().chain(add).collect();
    for (i, (title, data, note)) in cards.iter().enumerate() {
        let center = 1280 * (2 * i + 1) / (2 * cards.len());
        let modules = QrCode::encode_text(data, QrCodeEcc::Low).map_or(45, |q| q.size() as usize + 8);
        let m = (350 / modules).max(1);
        let Some((code, side)) = qr(data, center - modules * m / 2, 210, m) else { continue };
        let title = if cards.len() > 1 { format!("{}. {title}", i + 1) } else { (*title).into() };
        out.extend([text(2, center, 194, 40, PAPER, &title), code, text(8, center, 222 + side, 28, MIST, note)]);
    }
    if cards.is_empty() {
        out.push(text(5, 640, 360, 40, MIST, "Aucun réseau : les invités ne peuvent pas se connecter."));
    }
    out.join("\n")
}

/// Petits QR codes en bas à droite, par-dessus la vidéo.
pub fn corner(url: Option<&str>, wifi: Option<&Wifi>) -> String {
    let (mut out, mut right) = (vec![], 1256);
    for (label, data) in url.map(|u| ("Musique", u.to_owned())).into_iter().chain(wifi.map(|w| ("Wi-Fi", w.qr_text()))) {
        let modules = QrCode::encode_text(&data, QrCodeEcc::Low).map_or(45, |q| q.size() as usize + 8);
        let m = (190 / modules).max(3);
        let side = modules * m;
        let Some((code, _)) = qr(&data, right - side, 696 - side, m) else { continue };
        out.extend([code, format!("{{\\an2\\pos({},{})\\fs24\\bord2\\shad0\\c&H{PAPER}&}}{label}", right - side / 2, 690 - side)]);
        right -= side + 20;
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_youtube_videos_from_guests() {
        let id = Some("aqz-KE-bpKQ".to_owned());
        for ok in [
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ", "https://youtu.be/aqz-KE-bpKQ?si=abc", "http://m.youtube.com/watch?list=x&v=aqz-KE-bpKQ&t=3",
            "https://music.youtube.com/watch?v=aqz-KE-bpKQ", "youtube.com/shorts/aqz-KE-bpKQ", "Écoute ça https://youtu.be/aqz-KE-bpKQ !", "https://www.youtube.com/live/aqz-KE-bpKQ?x=1",
        ] {
            assert_eq!(video_id(ok), id, "{ok}");
        }
        for no in ["", "bonjour", "https://example.com/watch?v=aqz-KE-bpKQ", "https://youtube.com.evil.fr/watch?v=aqz-KE-bpKQ", "https://youtu.be/court", "https://youtube.com/@chaine", "file:///etc/passwd"] {
            assert_eq!(video_id(no), None, "{no}");
        }
    }

    #[test]
    fn wifi_text_is_escaped_and_private() {
        let w = Wifi { ssid: "Chez;Nova".into(), password: "a:b\\c\"d,".into() };
        assert_eq!(w.qr_text(), r#"WIFI:T:WPA;S:Chez\;Nova;P:a\:b\\c\"d\,;;"#);
        assert!(w.valid() && !Wifi { password: "court".into(), ..w.clone() }.valid() && !Wifi { ssid: String::new(), ..w.clone() }.valid());
        assert_eq!(Wifi { ssid: "x".into(), password: String::new() }.qr_text(), "WIFI:T:nopass;S:x;;");
        let d = std::env::temp_dir().join(format!("rustycast-wifi-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        w.save(&d).unwrap();
        w.save(&d).unwrap();
        assert_eq!(Wifi::load(&d), Some(w));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(d.join("wifi.json")).unwrap().permissions().mode() & 0o777, 0o600);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn screens_fit() {
        let w = Wifi { ssid: "{\\fs900}".into(), password: "x".repeat(64) };
        let url = "http://192.168.100.129:8787/fete/abcdefghijkm";
        for s in [home(Some(url), Some(&w), "Prêt"), home(None, None, ""), corner(Some(url), Some(&w))] {
            assert!(!s.contains("fs900}") || s.contains("(/fs900)"));
            for l in s.lines().filter(|l| l.contains("c&HFFFFFF&}m")) {
                let nums = |a: &str, b: &str| l.split(a).nth(1).unwrap().split(b).next().unwrap().split([',', ' ']).filter_map(|n| n.parse::<usize>().ok()).collect::<Vec<_>>();
                let (p, side) = (nums("pos(", ")"), nums(" l ", " 0"));
                assert!(p[0] + side[0] <= 1280 && p[1] + side[0] <= 720, "{l}");
            }
        }
        assert_ne!(Party::new().code, Party::new().code);
    }
}
