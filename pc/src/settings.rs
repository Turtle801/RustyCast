//! Réglages locaux de RustyCast.
use crate::stream::Quality;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Receiver {
    pub name: String,
    pub host: std::net::Ipv4Addr,
    pub port: u16,
    pub token: String,
    /// Reconnaît le récepteur quand la box change son adresse.
    #[serde(default)]
    pub mac: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Identité de ce PC pour les téléphones, qui le retrouvent même si son adresse change.
    pub id: String,
    pub receiver: Option<Receiver>,
    pub screen: String,
    pub quality: Quality,
    /// Réglage à l'oreille du son joué ici, en millisecondes.
    pub sound_delay: i32,
}

impl Default for Settings {
    fn default() -> Self {
        let mut id = [0u8; 8];
        rustycast_common::auth::fill_random(&mut id);
        Self { id: id.iter().map(|b| format!("{b:02x}")).collect(), receiver: None, screen: String::new(), quality: Quality::Sharp, sound_delay: 0 }
    }
}

/// `RUSTYCAST_DIR` sert aux essais, pour ne pas toucher aux vrais réglages.
pub fn dir() -> PathBuf {
    std::env::var_os("RUSTYCAST_DIR").map_or_else(|| PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".rustycast"), PathBuf::from)
}

impl Settings {
    /// Un fichier absent donne des réglages neufs, aussitôt enregistrés pour garder l'identité.
    pub fn load(dir: &Path) -> Self {
        let read = std::fs::read(dir.join("pc.json")).ok().and_then(|d| serde_json::from_slice::<Self>(&d).ok());
        read.unwrap_or_else(|| {
            let s = Self::default();
            s.save(dir);
            s
        })
    }
    pub fn save(&self, dir: &Path) {
        let write = || -> std::io::Result<()> {
            std::fs::create_dir_all(dir)?;
            let tmp = dir.join("pc.tmp");
            std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
            std::fs::rename(tmp, dir.join("pc.json"))
        };
        if let Err(e) = write() {
            eprintln!("réglages non enregistrés : {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_and_keep_their_identity() {
        let d = std::env::temp_dir().join(format!("rustycast-pc-{}", std::process::id()));
        let mut s = Settings::load(&d);
        assert_eq!(s.id.len(), 16);
        assert_eq!(Settings::load(&d), s);
        s.receiver = Some(Receiver { name: "Salon".into(), host: [192, 168, 1, 9].into(), port: 8787, token: "x".into(), mac: Some("00:11".into()) });
        s.quality = Quality::Smooth30;
        s.save(&d);
        assert_eq!(Settings::load(&d), s);
        std::fs::remove_dir_all(d).unwrap();
    }
}
