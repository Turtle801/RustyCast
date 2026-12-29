//! Son déporté sur un téléphone ou un PC. ALSA recopie dans un tube ce que joue mpv et envoie du
//! silence à l'écran, qui garde le rythme. Chaque bloc part avec l'heure exacte où il doit s'entendre.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::sync::{broadcast, mpsc};

/// Avance du son sur l'image : le temps du Wi-Fi et d'une enceinte Bluetooth.
pub const LEAD: Duration = Duration::from_millis(700);
/// Le greffon « file » d'ALSA retient un tampon entier avant d'écrire : 100 ms demandés par mpv.
const HELD: i64 = 100_000;
/// Octets par milliseconde : 48 kHz, stéréo, 16 bits.
const PER_MS: usize = 192;

#[derive(Clone)]
pub enum Block {
    /// Heure de lecture en microsecondes (0 : dès que possible), puis les échantillons.
    Sound(Arc<[u8]>),
    /// Pause ou saut : ce qui attend n'a plus lieu d'être.
    Flush,
    /// L'utilisateur a remis le son sur l'écran.
    Leave,
}

pub struct Sound {
    pub spectrum: Mutex<crate::spectrum::Spectrum>,
    pub music: AtomicBool,
    start: Instant,
    pub blocks: broadcast::Sender<Block>,
    listeners: Mutex<Vec<(u64, String)>>,
    next: AtomicU64,
    /// Vrai tant que quelqu'un écoute : l'écran se tait.
    pub away: AtomicBool,
    changed: mpsc::UnboundedSender<()>,
}

pub struct Listener {
    sound: Arc<Sound>,
    id: u64,
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.sound.listeners.lock().unwrap().retain(|l| l.0 != self.id);
        self.sound.update();
    }
}

impl Sound {
    pub fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<()>) {
        let (changed, rx) = mpsc::unbounded_channel();
        let s = Self { spectrum:Mutex::default(),music:AtomicBool::new(false),start: Instant::now(), blocks: broadcast::channel(256).0, listeners: Mutex::default(), next: AtomicU64::new(1), away: AtomicBool::new(false), changed };
        (Arc::new(s), rx)
    }
    pub fn now(&self) -> u64 {
        self.start.elapsed().as_micros() as u64
    }
    pub fn join(self: &Arc<Self>, name: String) -> Listener {
        let id = self.next.fetch_add(1, Relaxed);
        self.listeners.lock().unwrap().push((id, name));
        self.update();
        Listener { sound: self.clone(), id }
    }
    pub fn names(&self) -> Vec<String> {
        self.listeners.lock().unwrap().iter().map(|l| l.1.clone()).collect()
    }
    fn update(&self) {
        self.away.store(!self.listeners.lock().unwrap().is_empty(), Relaxed);
        let _ = self.changed.send(());
    }
    pub fn send(&self, at: u64, pcm: &[u8]) {
        let _ = self.blocks.send(Block::Sound([&at.to_le_bytes(), pcm].concat().into()));
    }
    pub fn flush(&self) {
        *self.spectrum.lock().unwrap()=Default::default();
        let _ = self.blocks.send(Block::Flush);
    }
}

/// Fichiers donnés à mpv : la configuration d'ALSA et le tube.
pub fn config_path(runtime: &Path) -> PathBuf {
    runtime.join("alsa.conf")
}

/// `device` est la sortie réelle, par exemple "hdmi:CARD=Intel,DEV=0".
pub fn write_config(runtime: &Path, device: &str) -> std::io::Result<()> {
    let tap = runtime.join("son");
    std::fs::write(
        config_path(runtime),
        format!(
            "</usr/share/alsa/alsa.conf>\npcm.rustycast_music {{ type plug slave {{ format S16_LE rate 48000 channels 2 pcm {{ type file format raw file \"{}\" slave.pcm \"{device}\" }} }} }}\npcm.rustycast_away {{ type plug slave {{ format S16_LE rate 48000 channels 2 pcm {{\n\
             type file format raw file \"{}\"\nslave.pcm {{ type route slave {{ pcm \"{device}\" channels 2 }} ttable.0.0 0 ttable.1.1 0 }}\n}} }} }}\n",
            tap.display(),tap.display()
        ),
    )
}

/// Lit le tube tant que le programme tourne.
pub fn tap(sound: Arc<Sound>, runtime: &Path) -> std::io::Result<()> {
    let path = runtime.join("son");
    let _ = std::fs::remove_file(&path);
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes())?;
    // SAFETY: chaîne valide, terminée par un zéro.
    if unsafe { libc::mkfifo(c.as_ptr(), 0o600) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // Ouvert aussi en écriture : le tube survit aux arrêts de mpv.
    let mut pipe = tokio::net::unix::pipe::OpenOptions::new().read_write(true).open_receiver(&path)?;
    tokio::spawn(async move {
        let (mut buf, mut have, mut clock) = (vec![0u8; 16 * 1024], 0, Clock::default());
        while let Ok(n) = pipe.read(&mut buf[have..]).await {
            have += n;
            let whole = have / 4 * 4;
            if whole == 0 {
                continue;
            }
            // Le dernier échantillon lu sortirait de la carte son après `delay`, moins ce qui est retenu.
            let end = sound.now() as i64 + delay().unwrap_or(HELD) - HELD + LEAD.as_micros() as i64;
            let at = clock.stamp(end, whole);
            let away=sound.away.load(Relaxed);
            if sound.music.load(Relaxed) {
                sound.spectrum.lock().unwrap().push(&buf[..whole],if away {at.max(1) as u64+(whole*1000/PER_MS) as u64}else{sound.now()});
            }
            if away { sound.send(at.max(1) as u64, &buf[..whole]); }
            buf.copy_within(whole..have, 0);
            have -= whole;
        }
    });
    Ok(())
}

/// Horaires continus : une correction douce, sauf après une vraie coupure.
#[derive(Default)]
struct Clock {
    next: Option<i64>,
}

impl Clock {
    fn stamp(&mut self, end: i64, bytes: usize) -> i64 {
        let length = (bytes * 1000 / PER_MS) as i64;
        let measured = end - length;
        let at = match self.next {
            Some(n) if (measured - n).abs() < 40_000 => n + (measured - n) / 32,
            _ => measured,
        };
        self.next = Some(at + length);
        at
    }
}

/// Microsecondes de son dans la carte qui joue en ce moment.
fn delay() -> Option<i64> {
    let cards = std::fs::read_dir("/proc/asound").ok()?.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("card"));
    for pcm in cards.filter_map(|c| std::fs::read_dir(c.path()).ok()).flat_map(|d| d.flatten()) {
        let name = pcm.file_name();
        if name.to_string_lossy().starts_with("pcm") && name.to_string_lossy().ends_with('p')
            && let Ok(s) = std::fs::read_to_string(pcm.path().join("sub0/status")) && let Some(d) = running_delay(&s)
        {
            return Some(d * 1000 / 48);
        }
    }
    None
}

fn running_delay(status: &str) -> Option<i64> {
    status.contains("RUNNING").then(|| status.lines().find_map(|l| l.strip_prefix("delay")?.trim_start_matches([' ', ':']).trim().parse().ok()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamps_are_smooth_but_follow_cuts() {
        let mut c = Clock::default();
        let block = 25 * PER_MS;
        assert_eq!(c.stamp(125_000, block), 100_000);
        let at = c.stamp(153_200, block);
        assert_eq!(at, 125_100);
        assert_eq!(c.stamp(2_025_000, block), 2_000_000);
    }

    #[test]
    fn card_status() {
        assert_eq!(running_delay("state: RUNNING\nowner_pid   : 7\ndelay       : 4800\navail : 0\n"), Some(4800));
        assert_eq!(running_delay("closed\n"), None);
        assert_eq!(running_delay("state: PREPARED\ndelay : 3\n"), None);
    }

    #[tokio::test]
    async fn listeners_move_the_sound() {
        let (s, mut changed) = Sound::new();
        let mut rx = s.blocks.subscribe();
        let a = s.join("A".into());
        let b = s.join("B".into());
        assert!(s.away.load(Relaxed) && s.names() == ["A", "B"]);
        s.send(7, &[1, 2, 3, 4]);
        assert!(matches!(rx.try_recv(), Ok(Block::Sound(d)) if d[..] == [7, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4]));
        drop(a);
        assert!(s.away.load(Relaxed));
        drop(b);
        assert!(!s.away.load(Relaxed));
        for _ in 0..4 {
            changed.recv().await.unwrap();
        }
    }
}
