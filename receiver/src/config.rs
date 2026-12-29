use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub name: String,
    pub port: u16,
    pub max_height: u32,
    /// Cadence maximale au-dessus du 720p.
    pub max_fps: u32,
    /// "drm" pour l'écran réel, sinon une sortie mpv ("null", "gpu") pour les essais.
    pub video_output: String,
    /// Force une sortie audio mpv. Vide : choix automatique selon l'écran.
    pub audio_device: String,
    pub light_after_secs: u64,
    pub paused_after_secs: u64,
    pub deep_after_secs: u64,
    /// À n'activer qu'une fois le Wake-on-LAN vérifié sur la machine.
    pub deep_sleep: bool,
    /// Interface filaire. Vide : détection automatique.
    pub ethernet: String,
    pub ytdlp: PathBuf,
    /// Node récent, pour les liens que yt-dlp ne sait pas ouvrir sans JavaScript.
    pub node: PathBuf,
    pub mpv: PathBuf,
    pub curl: PathBuf,
    pub state_dir: PathBuf,
    pub runtime_dir: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            name: "RustyCast".into(),
            port: 8787,
            max_height: 1080,
            max_fps: 30,
            video_output: "drm".into(),
            audio_device: String::new(),
            light_after_secs: 600,
            paused_after_secs: 1800,
            deep_after_secs: 1800,
            deep_sleep: false,
            ethernet: String::new(),
            ytdlp: "/usr/local/lib/rustycast/yt-dlp".into(),
            node: "/usr/bin/node".into(),
            mpv: "mpv".into(),
            curl: "curl".into(),
            state_dir: "/var/lib/rustycast".into(),
            runtime_dir: "/run/rustycast".into(),
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> anyhow::Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(toml::from_str(&text)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }
}
