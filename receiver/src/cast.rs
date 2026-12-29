//! Diffusion de l'écran d'un PC : réception UDP, décodage, affichage direct et son.
use crate::avc::Decoder;
use crate::config::Config;
use crate::kms::{BUFFERS, Kms};
use crate::sound::Sound;
use anyhow::Context;
use rustycast_common::packet::{AUDIO_BYTES, Assembler, Feedback, Opener, Packet, Sealer, Side};
use serde::Deserialize;
use std::collections::VecDeque;
use std::io::Write;
use std::net::{SocketAddr, UdpSocket};
use std::os::fd::AsRawFd;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const FIRST_PACKET: Duration = Duration::from_secs(8);
const SILENCE: Duration = Duration::from_secs(3);
/// Au-delà, le décodeur ne rattrapera pas son retard : mieux vaut sauter à une image complète.
const MAX_WAITING: u32 = 8;
/// Réserve de son, en paquets de 5 ms : assez pour les à-coups du Wi-Fi.
const AUDIO_TARGET: usize = 10;
const AUDIO_MAX: usize = 24;

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Params {
    pub width: usize,
    pub height: usize,
    pub fps: u32,
    #[serde(default)]
    pub device: String,
}

impl Params {
    pub fn valid(&self) -> bool {
        matches!((self.width, self.height), (1920, 1080) | (1280, 720)) && (1..=60).contains(&self.fps)
    }
}

pub struct Session {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub port: u16,
    pub key: [u8; 32],
    pub volume: Arc<AtomicU32>,
}

/// Tampon prêt, en attente d'affichage.
struct Ready { buffer: usize, frame: u32 }

#[derive(Default)]
struct Screen {
    ready: Option<Ready>,
    on_screen: [Option<usize>; 2],
    report: Feedback,
}

struct Shared {
    stop: Arc<AtomicBool>,
    start: Instant,
    /// Images confiées au décodeur et pas encore sorties.
    waiting: AtomicU32,
    screen: Mutex<Screen>,
    changed: Condvar,
    audio: Mutex<VecDeque<Vec<u8>>>,
    volume: Arc<AtomicU32>,
    sound: Arc<Sound>,
    failure: Mutex<Option<String>>,
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stop.load(Relaxed)
    }
    fn fail(&self, why: String) {
        if !self.stopped() {
            self.failure.lock().unwrap().get_or_insert(why);
        }
        self.stop.store(true, Relaxed);
    }
}

pub(crate) fn pipe_size(fd: &impl AsRawFd, bytes: i32) {
    // SAFETY: simple réglage d'un descripteur ouvert ; un refus est sans conséquence.
    unsafe { libc::fcntl(fd.as_raw_fd(), libc::F_SETPIPE_SZ, bytes) };
}

impl Session {
    /// `connector` vaut `None` pour les essais sans écran ni son.
    pub fn start(cfg: &Config, p: &Params, connector: Option<&str>, hdmi: bool, volume: u32, sound: Arc<Sound>, on_end: impl FnOnce(Option<String>) + Send + 'static) -> anyhow::Result<Self> {
        let socket = UdpSocket::bind("0.0.0.0:0")?;
        socket.set_read_timeout(Some(Duration::from_millis(50)))?;
        // SAFETY: option standard d'une socket ouverte ; un refus est sans conséquence.
        unsafe { libc::setsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_RCVBUF, (&raw const RCVBUF).cast(), size_of::<libc::c_int>() as u32) };
        let port = socket.local_addr()?.port();
        let mut key = [0; 32];
        getrandom::fill(&mut key).map_err(|e| anyhow::anyhow!("{e}"))?;

        let kms = connector.map(|c| Kms::open(c, p.width, p.height, p.fps)).transpose().context("écran indisponible")?.map(Arc::new);
        let decoder = Decoder::new().context("décodeur vidéo")?;
        let device = match (&*cfg.audio_device, hdmi) {
            ("", true) => "hdmi:CARD=Intel,DEV=0",
            ("", false) => "plughw:CARD=Intel,DEV=0",
            (d, _) => d.strip_prefix("alsa/").unwrap_or(d),
        };
        let speaker = Command::new("aplay")
            .args(["-q", "-D", device, "-t", "raw", "-f", "S16_LE", "-r", "48000", "-c", "2", "--period-time=10000", "--buffer-time=40000"])
            .stdin(Stdio::piped()).stderr(Stdio::null()).spawn();
        if let Err(e) = &speaker {
            eprintln!("diffusion sans son : {e}");
        }

        let stop = Arc::new(AtomicBool::new(false));
        let volume = Arc::new(AtomicU32::new(volume));
        let shared = Arc::new(Shared {
            stop: stop.clone(), start: Instant::now(), waiting: AtomicU32::new(0), screen: Mutex::default(),
            changed: Condvar::new(), audio: Mutex::default(), volume: volume.clone(), sound, failure: Mutex::default(),
        });
        let (width, height) = (p.width, p.height);
        let thread = std::thread::Builder::new().name("diffusion".into()).spawn(move || {
            let (tx, rx) = mpsc::channel();
            let mut children = vec![];
            let (s, k) = (shared.clone(), kms.clone());
            let mut threads = vec![std::thread::spawn(move || decode(&s, decoder, &rx, k.as_deref(), (width, height)))];
            if let Some(k) = kms {
                let s = shared.clone();
                threads.push(std::thread::spawn(move || present(&s, &k)));
            }
            if let Ok(mut c) = speaker {
                let (s, pipe) = (shared.clone(), c.stdin.take().expect("entrée"));
                pipe_size(&pipe, 4096);
                threads.push(std::thread::spawn(move || play(&s, pipe)));
                children.push(c);
            }
            receive(&shared, &socket, &key, &tx);
            shared.stop.store(true, Relaxed);
            drop(tx);
            shared.changed.notify_all();
            children.iter_mut().for_each(kill);
            for t in threads {
                let _ = t.join();
            }
            on_end(shared.failure.lock().unwrap().take());
        })?;
        Ok(Self { stop, thread: Some(thread), port, key, volume })
    }
}

impl Drop for Session {
    /// Rend l'écran et la carte son avant de continuer.
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

static RCVBUF: libc::c_int = 1 << 20;

fn kill(c: &mut Child) {
    let _ = c.kill();
    let _ = c.wait();
}

fn receive(s: &Shared, socket: &UdpSocket, key: &[u8; 32], decoder: &mpsc::Sender<(u32, Vec<u8>)>) {
    let (mut opener, mut sealer) = (Opener::new(key, Side::Pc), Sealer::new(key, Side::Receiver));
    let mut video = Assembler::default();
    let mut peer: Option<SocketAddr> = None;
    let (mut last, mut reported, mut last_audio) = (Instant::now(), Instant::now(), None);
    let mut buf = [0u8; 2048];
    while !s.stopped() {
        let got = socket.recv_from(&mut buf).ok().and_then(|(n, from)| Some((opener.open(&buf[..n])?, from)));
        if let Some((packet, from)) = got {
            peer = Some(from);
            last = Instant::now();
            match packet {
                Packet::Video { frame, key, part, parts, data } => {
                    let waiting = s.waiting.load(Relaxed);
                    if waiting > MAX_WAITING {
                        video.resync();
                    }
                    for image in video.push(frame, key, part, parts, data) {
                        s.waiting.fetch_add(1, Relaxed);
                        if decoder.send(image).is_err() {
                            return s.fail("Le décodeur s'est arrêté.".into());
                        }
                    }
                }
                Packet::Audio { seq, mut data } if data.len() == AUDIO_BYTES && last_audio.is_none_or(|l| seq > l) => {
                    last_audio = Some(seq);
                    amplify(&mut data, s.volume.load(Relaxed));
                    if s.sound.away.load(Relaxed) {
                        s.sound.send(0, &data);
                        continue;
                    }
                    let mut q = s.audio.lock().unwrap();
                    q.push_back(data);
                    if q.len() > AUDIO_MAX {
                        let extra = q.len() - AUDIO_TARGET;
                        q.drain(..extra);
                    }
                }
                Packet::Ping { t } => {
                    let now = s.start.elapsed().as_millis() as u32;
                    let _ = socket.send_to(&sealer.seal(&Packet::Pong { t, now }), from);
                }
                Packet::Bye => return,
                _ => {}
            }
        }
        let limit = if peer.is_some() { SILENCE } else { FIRST_PACKET };
        if last.elapsed() > limit {
            return s.fail(if peer.is_some() { "La liaison avec le PC est coupée." } else { "Le PC n'a rien envoyé." }.into());
        }
        let need_key = video.need_key() && peer.is_some();
        if let Some(to) = peer && reported.elapsed() > Duration::from_millis(if need_key { 50 } else { 200 }) {
            reported = Instant::now();
            let waiting = s.waiting.load(Relaxed);
            let f = Feedback { need_key, lost: video.lost, waiting, ..s.screen.lock().unwrap().report };
            let _ = socket.send_to(&sealer.seal(&Packet::Feedback(f)), to);
        }
    }
    if let Some(to) = peer {
        let _ = socket.send_to(&sealer.seal(&Packet::Bye), to);
    }
}

fn decode(s: &Shared, mut decoder: Decoder, images: &mpsc::Receiver<(u32, Vec<u8>)>, kms: Option<&Kms>, size: (usize, usize)) {
    while let Ok((frame, data)) = images.recv() {
        if s.stopped() {
            return;
        }
        let decoded = decoder.decode(&data);
        let behind = s.waiting.fetch_sub(1, Relaxed) > 1;
        let image = match decoded {
            Ok(Some(i)) if (i.w, i.h) == size => i,
            Ok(None) => continue,
            Ok(Some(_)) => return s.fail("Le PC a envoyé une image d'une autre taille.".into()),
            Err(e) => return s.fail(format!("Le décodeur s'est arrêté : {e}")),
        };
        // En retard, une image de moins à l'écran fait regagner tout le temps de sa recopie.
        if behind {
            s.screen.lock().unwrap().report.skipped += 1;
            continue;
        }
        let Some(kms) = kms else {
            let mut screen = s.screen.lock().unwrap();
            screen.report.shown += 1;
            (screen.report.shown_frame, screen.report.shown_at) = (frame, s.start.elapsed().as_millis() as u32);
            continue;
        };
        let buffer = {
            let mut screen = s.screen.lock().unwrap();
            let free = (0..BUFFERS).find(|&b| !screen.on_screen.contains(&Some(b)) && screen.ready.as_ref().is_none_or(|r| r.buffer != b));
            if screen.ready.is_some() {
                screen.report.skipped += 1;
            }
            free.expect("quatre tampons, trois occupés au plus")
        };
        kms.write(buffer, &image);
        s.screen.lock().unwrap().ready = Some(Ready { buffer, frame });
        s.changed.notify_one();
    }
}

fn present(s: &Shared, kms: &Kms) {
    loop {
        let ready = {
            let mut screen = s.screen.lock().unwrap();
            loop {
                if s.stopped() {
                    return;
                }
                if let Some(r) = screen.ready.take() {
                    screen.on_screen = [Some(r.buffer), screen.on_screen[0]];
                    break r;
                }
                screen = s.changed.wait_timeout(screen, Duration::from_millis(200)).unwrap().0;
            }
        };
        match kms.show(ready.buffer) {
            Ok(_) => {
                let mut screen = s.screen.lock().unwrap();
                screen.report.shown += 1;
                (screen.report.shown_frame, screen.report.shown_at) = (ready.frame, s.start.elapsed().as_millis() as u32);
            }
            Err(e) => return s.fail(format!("L'écran a refusé l'image : {e}")),
        }
    }
}

pub(crate) fn amplify(chunk: &mut [u8], volume: u32) {
    let volume = volume as i32;
    for v in chunk.as_chunks_mut::<2>().0 {
        *v = (i32::from(i16::from_le_bytes(*v)) * volume * volume / 10_000).to_le_bytes()[..2].try_into().expect("deux octets");
    }
}

/// aplay règle l'allure : il n'accepte un bloc que quand il a de la place.
fn play(s: &Shared, mut pipe: impl Write) {
    let mut filling = true;
    while !s.stopped() {
        let chunk = {
            let mut q = s.audio.lock().unwrap();
            filling = if filling { q.len() < AUDIO_TARGET } else { q.is_empty() };
            if filling { None } else { q.pop_front() }
        };
        let chunk = chunk.unwrap_or_else(|| vec![0; AUDIO_BYTES]);
        if pipe.write_all(&chunk).is_err() {
            // Sans carte son, l'image continue seule.
            if !s.stopped() {
                eprintln!("diffusion sans son : aplay s'est arrêté");
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_supported_sizes() {
        let p = |w, h, fps| Params { width: w, height: h, fps, device: String::new() };
        assert!(p(1920, 1080, 50).valid() && p(1280, 720, 60).valid());
        assert!(!p(1920, 1080, 0).valid() && !p(1920, 1080, 61).valid() && !p(4096, 4096, 30).valid());
    }

    #[test]
    fn a_silent_pc_ends_the_session() {
        let (tx, rx) = mpsc::channel();
        let p = Params { width: 1280, height: 720, fps: 30, device: String::new() };
        let cfg = Config { audio_device: "null".into(), ..Config::default() };
        let s = Session::start(&cfg, &p, None, false, 50, Sound::new().0, move |e| tx.send(e).unwrap()).unwrap();
        let pc = UdpSocket::bind("127.0.0.1:0").unwrap();
        pc.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        pc.send_to(b"n'importe quoi", ("127.0.0.1", s.port)).unwrap();
        pc.send_to(&Sealer::new(&s.key, Side::Pc).seal(&Packet::Ping { t: 42 }), ("127.0.0.1", s.port)).unwrap();
        let (mut buf, mut o) = ([0; 2048], Opener::new(&s.key, Side::Receiver));
        let n = pc.recv(&mut buf).unwrap();
        assert!(matches!(o.open(&buf[..n]), Some(Packet::Pong { t: 42, .. })));
        let t = Instant::now();
        assert_eq!(rx.recv_timeout(Duration::from_secs(5)).unwrap().as_deref(), Some("La liaison avec le PC est coupée."));
        assert!(t.elapsed() > Duration::from_secs(2));
    }
}
