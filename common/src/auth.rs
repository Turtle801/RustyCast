//! Association des téléphones : code court affiché à l'écran, puis jeton aléatoire.
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const CODE_TTL: Duration = Duration::from_secs(120);
const MAX_ATTEMPTS: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(60);

#[derive(Debug, PartialEq, Eq)]
pub enum PairError {
    Invalid,
    NoCode,
    Locked,
}

#[derive(Serialize, Deserialize, Clone)]
struct Device {
    name: String,
    token_sha256: String,
}

struct Pending {
    code: String,
    expires: Instant,
    attempts: u32,
}

pub struct Auth {
    file: PathBuf,
    devices: Vec<Device>,
    pending: Option<Pending>,
    locked_until: Option<Instant>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

pub fn fill_random(buf: &mut [u8]) {
    getrandom::fill(buf).expect("générateur aléatoire du système indisponible");
}

fn random<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    fill_random(&mut buf);
    buf
}

impl Auth {
    pub fn load(file: PathBuf) -> anyhow::Result<Self> {
        let devices = match std::fs::read(&file) {
            Ok(data) => serde_json::from_slice(&data)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self { file, devices, pending: None, locked_until: None })
    }

    /// Renvoie le code à afficher et sa durée restante. Un code encore valable est
    /// réutilisé, pour qu'une nouvelle demande ne remette pas les essais à zéro.
    pub fn start(&mut self, now: Instant) -> Result<(String, Duration), PairError> {
        if self.locked_until.is_some_and(|t| now < t) {
            return Err(PairError::Locked);
        }
        if let Some(p) = self.pending.as_ref().filter(|p| now < p.expires) {
            return Ok((p.code.clone(), p.expires - now));
        }
        let code = format!("{:06}", u64::from_le_bytes(random()) % 1_000_000);
        self.pending = Some(Pending { code: code.clone(), expires: now + CODE_TTL, attempts: 0 });
        Ok((code, CODE_TTL))
    }

    pub fn finish(&mut self, code: &str, device: &str, now: Instant) -> anyhow::Result<Result<String, PairError>> {
        if self.locked_until.is_some_and(|t| now < t) {
            return Ok(Err(PairError::Locked));
        }
        let Some(p) = self.pending.as_mut().filter(|p| now < p.expires) else {
            return Ok(Err(PairError::NoCode));
        };
        if p.code != code {
            p.attempts += 1;
            if p.attempts >= MAX_ATTEMPTS {
                self.pending = None;
                self.locked_until = Some(now + LOCKOUT);
                return Ok(Err(PairError::Locked));
            }
            return Ok(Err(PairError::Invalid));
        }
        let token = hex(&random::<32>());
        let name = device.chars().filter(|c| !c.is_control()).take(60).collect();
        let mut devices = self.devices.clone();
        devices.push(Device { name, token_sha256: hash(&token) });
        // Écriture atomique : une coupure de courant ne doit pas perdre les téléphones associés.
        let tmp = self.file.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&devices)?)?;
        std::fs::rename(&tmp, &self.file)?;
        self.devices = devices;
        self.pending = None;
        Ok(Ok(token))
    }

    pub fn check(&self, token: &str) -> bool {
        let h = hash(token);
        self.devices.iter().any(|d| d.token_sha256 == h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn auth(name: &str) -> Auth {
        let f = std::env::temp_dir().join(format!("rustycast-{name}-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&f);
        Auth::load(f).unwrap()
    }
    fn wrong(code: &str) -> &'static str {
        if code == "000000" { "000001" } else { "000000" }
    }

    #[test]
    fn pairing_gives_a_persistent_token() {
        let mut a = auth("ok");
        let now = Instant::now();
        let (code, _) = a.start(now).unwrap();
        let token = a.finish(&code, "tel", now).unwrap().unwrap();
        assert!(a.check(&token));
        assert!(!a.check("autre"));
        assert!(!std::fs::read_to_string(&a.file).unwrap().contains(&token));
        assert!(Auth::load(a.file.clone()).unwrap().check(&token));
        assert_eq!(a.finish(&code, "tel", now).unwrap(), Err(PairError::NoCode));
    }

    #[test]
    fn code_expires() {
        let mut a = auth("exp");
        let now = Instant::now();
        let (code, _) = a.start(now).unwrap();
        assert_eq!(a.finish(&code, "t", now + CODE_TTL).unwrap(), Err(PairError::NoCode));
    }

    #[test]
    fn five_failures_lock_even_if_restarted() {
        let mut a = auth("lock");
        let now = Instant::now();
        let (code, _) = a.start(now).unwrap();
        for _ in 0..4 {
            assert_eq!(a.finish(wrong(&code), "t", now).unwrap(), Err(PairError::Invalid));
            assert_eq!(a.start(now).unwrap().0, code);
        }
        assert_eq!(a.finish(wrong(&code), "t", now).unwrap(), Err(PairError::Locked));
        assert_eq!(a.finish(&code, "t", now).unwrap(), Err(PairError::Locked));
        assert_eq!(a.start(now), Err(PairError::Locked));
        assert!(a.start(now + LOCKOUT).is_ok());
    }
}
