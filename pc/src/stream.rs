//! Une diffusion : capture, encodage, envoi, et suivi de ce que le récepteur affiche.
use crate::audio;
use crate::capture::{Capture, Monitor};
use crate::encoder::Encoder;
use crate::net;
use anyhow::Context;
use rustycast_common::packet::{Feedback, Opener, Packet, Sealer, Side, split};
use serde_json::json;
use std::collections::VecDeque;
use std::net::{SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Quality {
    Sharp,
    Smooth,
    Sharp30,
    Smooth30,
}

impl Quality {
    pub fn select(hd:bool,fast:bool)->Self {
        match (hd,fast) {
            (true,true)=>Self::Sharp,(true,false)=>Self::Sharp30,
            (false,true)=>Self::Smooth,(false,false)=>Self::Smooth30,
        }
    }
    pub fn tip(self)->&'static str {
        match self {
            Self::Sharp=>"Ethernet ou Wi-Fi 5 GHz stable · mouvements fluides, détails fins. Vidéo jusqu’à 8 Mbit/s.",
            Self::Sharp30=>"Wi-Fi moyen · texte et présentations nets, moins de débit. Vidéo jusqu’à 5 Mbit/s.",
            Self::Smooth=>"Wi-Fi correct · privilégie la fluidité et réduit la charge de décodage. Vidéo jusqu’à 6 Mbit/s.",
            Self::Smooth30=>"Wi-Fi faible ou encombré · priorité à la stabilité. Vidéo jusqu’à 3 Mbit/s.",
        }
    }
    pub fn format(self) -> ((u32, u32), u32, u32) {
        match self {
            Self::Sharp30 => ((1920,1080),30,5_000_000),
            Self::Smooth30 => ((1280,720),30,3_000_000),
            Self::Sharp => ((1920, 1080), 60, 8_000_000),
            Self::Smooth => ((1280, 720), 60, 6_000_000),
        }
    }
}

#[test]
fn profiles_match_the_encoder(){
    for hd in [true,false] {
        for fast in [true,false] {
            let profile=Quality::select(hd,fast);
            let (size,fps,rate)=profile.format();
            assert_eq!(size,if hd{(1920,1080)}else{(1280,720)});
            assert_eq!(fps,if fast{60}else{30});
            assert!(profile.tip().contains(&format!("{} Mbit/s",rate/1_000_000)));
            assert_eq!(serde_json::from_str::<Quality>(&serde_json::to_string(&profile).unwrap()).unwrap(),profile);
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub latency_ms: Option<f64>,
    pub worst_ms: f64,
    pub fps: f64,
    pub mbps: f64,
    pub encode_ms: f64,
    pub lost: u32,
    pub skipped: u32,
}

/// Millisecondes de l'horloge utilisée par la capture de Windows.
pub fn now_ms() -> f64 {
    let (mut n, mut f) = (0, 0);
    // SAFETY: ces deux appels écrivent un entier et n'échouent pas depuis Windows XP.
    unsafe {
        let _ = QueryPerformanceCounter(&mut n);
        let _ = QueryPerformanceFrequency(&mut f);
    }
    n as f64 * 1000.0 / f as f64
}

struct Link {
    socket: UdpSocket,
    sealer: Mutex<Sealer>,
    stop: AtomicBool,
    need_key: AtomicBool,
    lost: AtomicU32,
    bytes: AtomicU64,
    encode: Mutex<(f64, u32)>,
    /// Heure de capture des dernières images envoyées.
    sent: Mutex<VecDeque<(u32, f64)>>,
    stats: Mutex<Stats>,
    end: Mutex<Option<String>>,
}

impl Link {
    fn send(&self, p: &Packet) {
        let d = self.sealer.lock().unwrap().seal(p);
        self.bytes.fetch_add(d.len() as u64, Relaxed);
        let _ = self.socket.send(&d);
    }
    fn finish(&self, why: Option<String>) {
        if let Some(w) = why {
            self.end.lock().unwrap().get_or_insert(w);
        }
        self.stop.store(true, Relaxed);
    }
}

pub struct Session {
    link: Arc<Link>,
    threads: Vec<JoinHandle<()>>,
    pub encoder: String,
}

impl Session {
    pub fn start(to: SocketAddrV4, token: &str, device: &str, monitor: &Monitor, with_sound: bool, ((w, h), fps, bitrate): ((u32, u32), u32, u32)) -> anyhow::Result<Self> {
        // L'encodeur d'abord : s'il manque, inutile d'interrompre ce que joue le récepteur.
        let (ready_tx, ready) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<Arc<Link>>();
        let m = monitor.clone();
        let video = std::thread::Builder::new().name("image".into()).spawn(move || {
            let made = Encoder::open((w, h), fps, bitrate).and_then(|e| Ok((Capture::start(&m, &e.device).context("Cet écran ne peut pas être capturé.")?, e)));
            let (capture, encoder) = match made {
                Ok((c, e)) => {
                    let _ = ready_tx.send(Ok(e.name.clone()));
                    (c, e)
                }
                Err(e) => return drop(ready_tx.send(Err(e))),
            };
            if let Ok(link) = wait.recv() {
                let r = images(&link, capture, encoder, fps, bitrate);
                link.finish(r.err().map(|e| format!("{e:#}")));
            }
        })?;
        let encoder = ready.recv().context("L'encodeur ne répond pas.")??;

        let answer = net::request(to, "POST", "/api/cast/start", Some(token), Some(&json!({"width":w,"height":h,"fps":fps,"device":device})))?;
        let port = answer["port"].as_u64().and_then(|p| u16::try_from(p).ok()).context("Réponse illisible du récepteur.")?;
        let key = answer["key"].as_str().and_then(key).context("Réponse illisible du récepteur.")?;
        let socket = net::udp(SocketAddrV4::new(*to.ip(), port))?;
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;
        let link = Arc::new(Link {
            socket, sealer: Mutex::new(Sealer::new(&key, Side::Pc)), stop: AtomicBool::new(false), need_key: AtomicBool::new(true),
            lost: AtomicU32::new(0), bytes: AtomicU64::new(0), encode: Mutex::default(), sent: Mutex::default(), stats: Mutex::default(), end: Mutex::default(),
        });
        let _ = go.send(link.clone());
        let mut threads = vec![video];
        let l = link.clone();
        threads.push(std::thread::spawn(move || follow(&l, &key)));
        let l = link.clone();
        // Sans ça, le son reste sur ce PC et sur l'enceinte qui y est reliée.
        if with_sound {
        threads.push(std::thread::spawn(move || {
            let mut seq = 0;
            audio::run(|| l.stop.load(Relaxed), |d| {
                seq += 1;
                l.send(&Packet::Audio { seq, data: d.to_vec() });
            });
        }));
        }
        Ok(Self { link, threads, encoder })
    }

    pub fn stats(&self) -> Stats {
        *self.link.stats.lock().unwrap()
    }
    /// `Some` quand la diffusion est finie, avec la raison si elle n'a pas été demandée.
    pub fn ended(&self) -> Option<Option<String>> {
        self.link.stop.load(Relaxed).then(|| self.link.end.lock().unwrap().clone())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.link.finish(None);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        // Une perte ici n'est pas grave : le récepteur s'arrête aussi après 3 s de silence.
        for _ in 0..3 {
            self.link.send(&Packet::Bye);
        }
    }
}

fn key(hex: &str) -> Option<[u8; 32]> {
    let mut k = [0; 32];
    if hex.len() != 64 || !hex.is_ascii() {
        return None;
    }
    for (i, b) in k.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(k)
}

fn images(l: &Link, mut capture: Capture, mut encoder: Encoder, fps: u32, max: u32) -> anyhow::Result<()> {
    let period = Duration::from_secs(1) / fps;
    let (mut due, mut number, mut fresh_at) = (Instant::now(), 0u32, Instant::now());
    let (mut last, mut fresh) = (None, false);
    let (mut rate, mut known_loss, mut calm) = (max, 0, Instant::now());
    while !l.stop.load(Relaxed) {
        for f in encoder.poll(Duration::from_millis(1))? {
            emit(l, &mut number, f);
        }
        // Lue sans attendre son tour, pour que l'image encodée soit toujours la dernière.
        if let Some(f) = capture.latest()? {
            (last, fresh, fresh_at) = (Some(f), true, Instant::now());
        }
        let late = due.elapsed();
        if late.is_zero() || !encoder.can_encode() {
            continue;
        }
        // Rien de neuf : on répète un peu l'image pour l'affiner, puis dix fois par seconde.
        let pause = if fresh_at.elapsed() < Duration::from_millis(300) { period } else { Duration::from_millis(100) };
        if !fresh && !l.need_key.load(Relaxed) && late < pause {
            continue;
        }
        let Some(f) = &last else { continue };
        if l.need_key.swap(false, Relaxed) {
            encoder.force_key();
        }
        let lost = l.lost.load(Relaxed);
        if lost != known_loss {
            (known_loss, calm) = (lost, Instant::now());
            rate = (rate * 4 / 5).max(max / 4);
            encoder.bitrate(rate);
        } else if rate < max && calm.elapsed() > Duration::from_secs(5) {
            calm = Instant::now();
            rate = (rate + max / 10).min(max);
            encoder.bitrate(rate);
        }
        // Une image répétée ne compte pas dans la latence : son contenu est déjà affiché.
        encoder.encode(&f.texture, fresh.then_some(f.at))?;
        fresh = false;
        let now = Instant::now();
        due = if now > due + period { now + period.mul_f32(0.5) } else { due + period };
    }
    Ok(())
}

fn emit(l: &Link, number: &mut u32, f: crate::encoder::Encoded) {
    if let Some(at) = f.at {
        let mut e = l.encode.lock().unwrap();
        *e = (e.0 + now_ms() - at, e.1 + 1);
        drop(e);
        let mut s = l.sent.lock().unwrap();
        s.push_back((*number, at));
        if s.len() > 256 {
            s.pop_front();
        }
    }
    for p in split(*number, f.key, &f.data) {
        l.send(&p);
    }
    *number += 1;
}

/// Écoute le récepteur, mesure le décalage des horloges et en déduit la latence réelle.
fn follow(l: &Link, key: &[u8; 32]) {
    let mut opener = Opener::new(key, Side::Receiver);
    let mut buf = [0; 2048];
    let start = now_ms();
    let (mut pinged, mut heard) = (0.0, now_ms());
    let mut offsets: VecDeque<(f64, f64)> = VecDeque::new();
    let mut seconds = (now_ms(), 0u32, 0u64);
    let (mut seen, mut lags): (u32, Vec<f64>) = (u32::MAX, vec![]);
    while !l.stop.load(Relaxed) {
        let now = now_ms();
        if now - pinged > 100.0 {
            pinged = now;
            l.send(&Packet::Ping { t: ((now - start) * 10.0) as u32 });
        }
        if now - heard > 5000.0 {
            return l.finish(Some("Le récepteur ne répond plus.".into()));
        }
        let Some(p) = l.socket.recv(&mut buf).ok().and_then(|n| opener.open(&buf[..n])) else { continue };
        heard = now_ms();
        match p {
            Packet::Pong { t, now: theirs } => {
                let sent = start + f64::from(t) / 10.0;
                offsets.push_back((heard - sent, f64::from(theirs) + 0.5 - (sent + heard) / 2.0));
                if offsets.len() > 100 {
                    offsets.pop_front();
                }
            }
            Packet::Feedback(f) => {
                let best = offsets.iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|o| o.1);
                on_feedback(l, &f, best, &mut seen, &mut lags);
                let t = (heard - seconds.0) / 1000.0;
                if t >= 1.0 {
                    let bytes = l.bytes.load(Relaxed);
                    let (sum, n) = std::mem::take(&mut *l.encode.lock().unwrap());
                    lags.sort_by(f64::total_cmp);
                    let mut s = l.stats.lock().unwrap();
                    *s = Stats {
                        latency_ms: lags.get(lags.len() / 2).copied().or(s.latency_ms), worst_ms: lags.last().copied().unwrap_or(s.worst_ms),
                        fps: f64::from(f.shown.saturating_sub(seconds.1)) / t, mbps: (bytes - seconds.2) as f64 * 8e-6 / t,
                        encode_ms: if n > 0 { sum / f64::from(n) } else { s.encode_ms }, lost: f.lost, skipped: f.skipped,
                    };
                    lags.clear();
                    seconds = (heard, f.shown, bytes);
                }
            }
            Packet::Bye => return l.finish(Some("La diffusion a été arrêtée depuis le récepteur.".into())),
            _ => {}
        }
    }
}

fn on_feedback(l: &Link, f: &Feedback, offset: Option<f64>, seen: &mut u32, lags: &mut Vec<f64>) {
    l.lost.store(f.lost, Relaxed);
    if f.need_key {
        l.need_key.store(true, Relaxed);
    }
    if f.shown == 0 || *seen == f.shown_frame {
        return;
    }
    *seen = f.shown_frame;
    let at = l.sent.lock().unwrap().iter().find(|s| s.0 == f.shown_frame).map(|s| s.1);
    if let (Some(at), Some(o)) = (at, offset) {
        lags.push(f64::from(f.shown_at) - o - at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_key() {
        assert_eq!(key(&"0a".repeat(32)), Some([10; 32]));
        assert_eq!(key("0a"), None);
        assert_eq!(key(&"é".repeat(32)), None);
        assert_eq!(key(&"zz".repeat(32)), None);
    }
}
