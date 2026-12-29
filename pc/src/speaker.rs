//! Joue sur ce PC le son du récepteur, à l'heure de l'image : l'enceinte Bluetooth se branche ici.
use crate::net;
use crate::stream::now_ms;
use anyhow::Context;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::net::SocketAddrV4;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Error, Message};
use windows::Win32::Media::Audio::*;
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx};

/// Images sonores par milliseconde.
const RATE: f64 = 48.0;
/// Bloc écrit d'un coup : 5 ms.
const STEP: usize = 240;
type Frame = [u8; 4];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub error_ms: f64,
    pub jumps: u32,
    pub played: u64,
}

/// Aligne les blocs reçus sur l'horloge de la carte son.
#[derive(Default)]
struct Pacer {
    /// Heure locale du premier échantillon (`None` : dès que possible) et échantillons restants.
    blocks: VecDeque<(Option<f64>, VecDeque<Frame>)>,
    locked: bool,
    error: f64,
    stats: Stats,
}

impl Pacer {
    fn push(&mut self, at: Option<f64>, pcm: &[u8]) {
        self.blocks.push_back((at, pcm.as_chunks::<4>().0.iter().copied().collect()));
        // Diffusion en direct : au-delà de 150 ms d'attente, on rattrape.
        let waiting: usize = self.blocks.iter().filter(|b| b.0.is_none()).map(|b| b.1.len()).sum();
        if waiting > 150 * 48 {
            let mut extra = waiting - 60 * 48;
            while extra > 0 && let Some(b) = self.blocks.front() {
                extra = extra.saturating_sub(b.1.len());
                self.blocks.pop_front();
            }
            self.stats.jumps += 1;
        }
    }
    fn flush(&mut self) {
        self.blocks.clear();
        self.locked = false;
    }
    /// Un bloc de 5 ms qui s'entendra à `play_at`.
    fn pull(&mut self, play_at: f64) -> Vec<Frame> {
        let mut out: Vec<Frame> = Vec::with_capacity(STEP + 1);
        while out.len() < STEP {
            let here = play_at + out.len() as f64 / RATE;
            let Some((at, frames)) = self.blocks.front_mut() else {
                self.locked = false;
                break;
            };
            if frames.is_empty() {
                self.blocks.pop_front();
                continue;
            }
            if let Some(due) = at {
                let e = *due - here;
                let slack = if self.locked { 20.0 } else { 0.5 };
                if e > slack {
                    let n = ((e * RATE) as usize).clamp(1, STEP - out.len());
                    out.resize(out.len() + n, [0; 4]);
                    self.stats.jumps += u32::from(self.locked);
                    self.locked = false;
                    continue;
                }
                if e < -slack {
                    let n = ((-e * RATE) as usize).clamp(1, frames.len());
                    frames.drain(..n);
                    *due += n as f64 / RATE;
                    self.stats.jumps += u32::from(self.locked);
                    self.locked = false;
                    continue;
                }
                if !self.locked {
                    (self.locked, self.error) = (true, 0.0);
                }
                self.error += (e - self.error) / 64.0;
                // Les deux horloges dérivent : un échantillon de plus ou de moins ne s'entend pas.
                if self.error > 1.5 && let Some(f) = frames.front().copied() {
                    out.push(f);
                } else if self.error < -1.5 {
                    frames.pop_front();
                    *due += 1.0 / RATE;
                }
            }
            let n = frames.len().min(STEP.saturating_sub(out.len()));
            out.extend(frames.drain(..n));
            if let Some(due) = at {
                *due += n as f64 / RATE;
            }
            self.stats.played += n as u64;
        }
        self.stats.error_ms = self.error;
        out.resize(STEP, [0; 4]);
        out
    }
}

/// Écart entre l'horloge du récepteur et la nôtre, pris sur l'aller-retour le plus rapide.
#[derive(Default)]
struct Offset(VecDeque<(f64, f64)>);

impl Offset {
    fn add(&mut self, sent: f64, received: f64, theirs: f64) {
        self.0.push_back((received - sent, theirs - (sent + received) / 2.0));
        if self.0.len() > 20 {
            self.0.pop_front();
        }
    }
    fn get(&self) -> Option<f64> {
        self.0.iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|x| x.1)
    }
}

struct Shared {
    stop: AtomicBool,
    pacer: Mutex<Pacer>,
    /// Réglage à l'oreille, en millisecondes : négatif pour avancer le son.
    delay: Arc<AtomicI32>,
    end: Mutex<Option<String>>,
}

pub struct Speaker {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Speaker {
    pub fn start(to: SocketAddrV4, token: String, device: String, delay: Arc<AtomicI32>) -> Self {
        let shared = Arc::new(Shared { stop: AtomicBool::new(false), pacer: Mutex::default(), delay, end: Mutex::default() });
        let (a, b) = (shared.clone(), shared.clone());
        let threads = vec![std::thread::spawn(move || follow(&a, to, &token, &device)), std::thread::spawn(move || output(&b))];
        Self { shared, threads }
    }
    pub fn stats(&self) -> Stats {
        self.shared.pacer.lock().unwrap().stats
    }
    /// Raison de la fin, si le son est reparti ailleurs.
    pub fn ended(&self) -> Option<String> {
        self.shared.stop.load(Relaxed).then(|| self.shared.end.lock().unwrap().clone().unwrap_or_default())
    }
}

impl Drop for Speaker {
    fn drop(&mut self) {
        self.shared.stop.store(true, Relaxed);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
    }
}

/// Garde la liaison, et la reprend pendant une minute si elle tombe.
fn follow(s: &Shared, to: SocketAddrV4, token: &str, device: &str) {
    let mut lost = Instant::now();
    while !s.stop.load(Relaxed) {
        let mut linked = false;
        let r = listen(s, to, token, device, &mut linked);
        s.pacer.lock().unwrap().flush();
        if linked {
            lost = Instant::now();
        }
        let why = match r {
            Ok(why) => why,
            Err(_) if lost.elapsed() < Duration::from_secs(60) => {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            }
            Err(e) => format!("Son revenu sur le projecteur : {e:#}"),
        };
        *s.end.lock().unwrap() = Some(why);
        s.stop.store(true, Relaxed);
    }
}

fn listen(s: &Shared, to: SocketAddrV4, token: &str, device: &str, linked: &mut bool) -> anyhow::Result<String> {
    let tcp = net::connect(to)?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut request = format!("ws://{to}/api/sound").into_client_request()?;
    request.headers_mut().insert("Authorization", format!("Bearer {token}").parse()?);
    let mut ws = match tungstenite::client(request, tcp) {
        Ok((ws, _)) => ws,
        Err(tungstenite::HandshakeError::Failure(Error::Http(r))) if r.status() == 401 => return Ok("Ce PC n'est plus associé au récepteur.".into()),
        Err(tungstenite::HandshakeError::Failure(Error::Http(r))) if r.status() == 404 => return Ok("Le récepteur doit être mis à jour pour envoyer son son.".into()),
        Err(e) => return Err(e).context("Récepteur injoignable."),
    };
    *linked = true;
    ws.get_ref().set_read_timeout(Some(Duration::from_millis(200)))?;
    ws.send(Message::text(json!({"device":device}).to_string()))?;
    let (mut offset, mut asked, mut heard, mut asks) = (Offset::default(), None::<Instant>, Instant::now(), 0u32);
    while !s.stop.load(Relaxed) {
        // Quelques mesures rapprochées au début, puis une par seconde.
        if asked.is_none_or(|t| t.elapsed() > Duration::from_millis(if asks < 8 { 60 } else { 1000 })) {
            asked = Some(Instant::now());
            asks += 1;
            ws.send(Message::text(json!({"time":(now_ms() * 1000.0) as u64}).to_string()))?;
        }
        let m = match ws.read() {
            Ok(m) => m,
            Err(Error::Io(e)) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {
                anyhow::ensure!(heard.elapsed() < Duration::from_secs(5), "Le récepteur ne répond plus.");
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        heard = Instant::now();
        match m {
            Message::Binary(d) if d.len() > 8 => {
                let (at, pcm) = d.split_at(8);
                let at = u64::from_le_bytes(at.try_into()?);
                let mut pacer = s.pacer.lock().unwrap();
                match (at, offset.get()) {
                    (0, _) => pacer.push(None, pcm),
                    (at, Some(o)) => pacer.push(Some(at as f64 / 1000.0 - o + f64::from(s.delay.load(Relaxed))), pcm),
                    _ => {}
                }
            }
            Message::Text(t) => {
                let v: Value = serde_json::from_str(&t)?;
                if v["leave"] == true {
                    return Ok("Son remis sur le projecteur.".into());
                } else if v["flush"] == true {
                    s.pacer.lock().unwrap().flush();
                } else if let (Some(sent), Some(now)) = (v["time"].as_f64(), v["now"].as_f64()) {
                    offset.add(sent / 1000.0, now_ms(), now / 1000.0);
                }
            }
            _ => {}
        }
    }
    let _ = ws.close(None);
    let _ = ws.flush();
    Ok(String::new())
}

fn output(s: &Shared) {
    // SAFETY: initialisation de COM pour ce fil.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    while !s.stop.load(Relaxed) {
        if let Err(e) = render(s) {
            eprintln!("sortie du son : {}", e.message());
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

/// Suit la sortie par défaut de Windows : brancher l'enceinte suffit.
fn render(s: &Shared) -> windows::core::Result<()> {
    let format = WAVEFORMATEX {
        wFormatTag: WAVE_FORMAT_PCM as u16, nChannels: 2, nSamplesPerSec: 48_000, nAvgBytesPerSec: 192_000,
        nBlockAlign: 4, wBitsPerSample: 16, cbSize: 0,
    };
    // SAFETY: suite d'appels WASAPI documentée ; on n'écrit que la taille demandée à GetBuffer.
    unsafe {
        let devices: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = devices.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let id = device.GetId()?.to_hstring();
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, 1_000_000, 0, &format, None)?;
        let sink: IAudioRenderClient = client.GetService()?;
        let latency = client.GetStreamLatency()? as f64 / 10_000.0;
        client.Start()?;
        let mut turns = 0u32;
        while !s.stop.load(Relaxed) {
            loop {
                let queued = client.GetCurrentPadding()?;
                if queued as usize + STEP > 45 * 48 {
                    break;
                }
                let block = s.pacer.lock().unwrap().pull(now_ms() + f64::from(queued) / RATE + latency);
                let to = sink.GetBuffer(STEP as u32)?;
                std::ptr::copy_nonoverlapping(block.as_ptr().cast::<u8>(), to, STEP * 4);
                sink.ReleaseBuffer(STEP as u32, 0)?;
            }
            std::thread::sleep(Duration::from_millis(4));
            turns += 1;
            if turns.is_multiple_of(200) && devices.GetDefaultAudioEndpoint(eRender, eConsole)?.GetId()?.to_hstring() != id {
                break;
            }
        }
        client.Stop()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(from: u32, n: u32) -> Vec<u8> {
        (from..from + n).flat_map(u32::to_le_bytes).collect()
    }
    fn first(out: &[Frame]) -> (usize, u32) {
        let i = out.iter().position(|f| *f != [0; 4]).unwrap();
        (i, u32::from_le_bytes(out[i]))
    }

    #[test]
    fn sound_starts_exactly_on_time() {
        let mut p = Pacer::default();
        p.push(Some(1012.0), &block(1, 4800));
        assert!(p.pull(1000.0).iter().chain(&p.pull(1005.0)).all(|f| *f == [0; 4]));
        let (i, v) = first(&p.pull(1010.0));
        assert!((95..=97).contains(&i) && v == 1, "{i} {v}");
        // En retard, on saute ce qui est passé.
        let mut p = Pacer::default();
        p.push(Some(990.0), &block(1, 4800));
        let (i, v) = first(&p.pull(1000.0));
        assert!(i == 0 && (455..=482).contains(&v), "{v}");
    }

    #[test]
    fn drift_is_absorbed_without_jumps() {
        let mut p = Pacer::default();
        // L'horloge de la carte avance de 200 millionièmes de trop, dix fois plus qu'en vrai.
        for i in 0..24_000u32 {
            let t = f64::from(i) * 5.0;
            p.push(Some(100.0 + t), &block(1, STEP as u32));
            p.pull(t * 1.0002);
        }
        assert!(p.stats.jumps == 0 && p.error.abs() < 2.5, "{:?}", p.stats);
    }

    #[test]
    fn live_sound_never_piles_up() {
        let mut p = Pacer::default();
        for _ in 0..200 {
            p.push(None, &block(1, STEP as u32));
        }
        assert!(p.blocks.len() <= 30);
        p.flush();
        assert_eq!(p.pull(0.0), vec![[0; 4]; STEP]);
    }

    #[test]
    fn the_fastest_round_trip_wins() {
        let mut o = Offset::default();
        o.add(0.0, 40.0, 1035.0);
        o.add(100.0, 102.0, 1101.0);
        assert_eq!(o.get(), Some(1000.0));
    }
}
