//! Paquets UDP de la diffusion : chiffrement, format et réassemblage des images.
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit};
use std::collections::BTreeMap;

/// Tient dans une trame Ethernet, en-têtes et sceau compris.
pub const MAX_DATA: usize = 1200;
/// 5 ms de son 48 kHz stéréo 16 bits.
pub const AUDIO_BYTES: usize = 960;
const HEADER: usize = 9;
const MAX_PARTS: u16 = 2000;

/// Sens du paquet, mêlé au nonce : les deux côtés partagent la même clé.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Pc = 1,
    Receiver = 2,
}

fn nonce(side: u8, n: u64) -> [u8; 12] {
    let mut v = [0; 12];
    v[0] = side;
    v[4..].copy_from_slice(&n.to_be_bytes());
    v
}

pub struct Sealer {
    cipher: ChaCha20Poly1305,
    side: Side,
    n: u64,
}

impl Sealer {
    pub fn new(key: &[u8; 32], side: Side) -> Self {
        Self { cipher: ChaCha20Poly1305::new(key.into()), side, n: 0 }
    }
    pub fn seal(&mut self, p: &Packet) -> Vec<u8> {
        self.n += 1;
        let mut out = vec![self.side as u8];
        out.extend(self.n.to_be_bytes());
        let body = self
            .cipher
            .encrypt(&nonce(self.side as u8, self.n).into(), Payload { msg: &p.encode(), aad: &out })
            .expect("paquet de taille raisonnable");
        out.extend(body);
        out
    }
}

pub struct Opener {
    cipher: ChaCha20Poly1305,
    from: Side,
    max: u64,
    /// Bit i : le numéro `max - i` a déjà été vu.
    seen: u128,
}

impl Opener {
    pub fn new(key: &[u8; 32], from: Side) -> Self {
        Self { cipher: ChaCha20Poly1305::new(key.into()), from, max: 0, seen: 0 }
    }
    /// `None` pour tout paquet étranger, altéré ou rejoué.
    pub fn open(&mut self, d: &[u8]) -> Option<Packet> {
        let (head, body) = d.split_at_checked(HEADER)?;
        let n = u64::from_be_bytes(head[1..].try_into().ok()?);
        let back = self.max.saturating_sub(n);
        if head[0] != self.from as u8 || n == 0 || (n <= self.max && (back >= 128 || self.seen >> back & 1 == 1)) {
            return None;
        }
        let plain = self.cipher.decrypt(&nonce(head[0], n).into(), Payload { msg: body, aad: head }).ok()?;
        if n > self.max {
            let step = n - self.max;
            self.seen = if step >= 128 { 1 } else { self.seen << step | 1 };
            self.max = n;
        } else {
            self.seen |= 1 << back;
        }
        Packet::decode(&plain)
    }
}

/// Bilan envoyé par le récepteur. Les heures sont en millisecondes de son horloge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Feedback {
    pub need_key: bool,
    pub shown_frame: u32,
    pub shown_at: u32,
    pub shown: u32,
    pub skipped: u32,
    pub lost: u32,
    /// Images reçues mais pas encore décodées.
    pub waiting: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    Video { frame: u32, key: bool, part: u16, parts: u16, data: Vec<u8> },
    Audio { seq: u32, data: Vec<u8> },
    Ping { t: u32 },
    Pong { t: u32, now: u32 },
    Feedback(Feedback),
    Bye,
}

struct Reader<'a>(&'a [u8]);
impl Reader<'_> {
    fn u8(&mut self) -> Option<u8> {
        let (a, b) = self.0.split_first()?;
        self.0 = b;
        Some(*a)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes([self.u8()?, self.u8()?]))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from(self.u16()?) << 16 | u32::from(self.u16()?))
    }
}

impl Packet {
    fn encode(&self) -> Vec<u8> {
        let mut o = Vec::with_capacity(MAX_DATA + 16);
        let put = |o: &mut Vec<u8>, v: &[u32]| v.iter().for_each(|x| o.extend(x.to_be_bytes()));
        match self {
            Self::Video { frame, key, part, parts, data } => {
                o.push(1);
                put(&mut o, &[*frame]);
                o.push(u8::from(*key));
                o.extend(part.to_be_bytes());
                o.extend(parts.to_be_bytes());
                o.extend(data);
            }
            Self::Audio { seq, data } => {
                o.push(2);
                put(&mut o, &[*seq]);
                o.extend(data);
            }
            Self::Ping { t } => {
                o.push(3);
                put(&mut o, &[*t]);
            }
            Self::Pong { t, now } => {
                o.push(4);
                put(&mut o, &[*t, *now]);
            }
            Self::Feedback(f) => {
                o.extend([5, u8::from(f.need_key)]);
                put(&mut o, &[f.shown_frame, f.shown_at, f.shown, f.skipped, f.lost, f.waiting]);
            }
            Self::Bye => o.push(6),
        }
        o
    }

    fn decode(d: &[u8]) -> Option<Self> {
        let mut r = Reader(d);
        Some(match r.u8()? {
            1 => {
                let (frame, key, part, parts) = (r.u32()?, r.u8()? != 0, r.u16()?, r.u16()?);
                if part >= parts || parts > MAX_PARTS || r.0.len() > MAX_DATA {
                    return None;
                }
                Self::Video { frame, key, part, parts, data: r.0.to_vec() }
            }
            2 => Self::Audio { seq: r.u32()?, data: r.0.to_vec() },
            3 => Self::Ping { t: r.u32()? },
            4 => Self::Pong { t: r.u32()?, now: r.u32()? },
            5 => Self::Feedback(Feedback {
                need_key: r.u8()? != 0, shown_frame: r.u32()?, shown_at: r.u32()?, shown: r.u32()?,
                skipped: r.u32()?, lost: r.u32()?, waiting: r.u32()?,
            }),
            6 => Self::Bye,
            _ => return None,
        })
    }
}

/// Découpe une image encodée.
pub fn split(frame: u32, key: bool, data: &[u8]) -> impl Iterator<Item = Packet> {
    let parts = data.len().div_ceil(MAX_DATA) as u16;
    data.chunks(MAX_DATA).enumerate().map(move |(i, c)| Packet::Video { frame, key, part: i as u16, parts, data: c.to_vec() })
}

struct Partial {
    key: bool,
    have: usize,
    parts: Vec<Option<Vec<u8>>>,
}

/// Rend les images entières et dans l'ordre. Après une perte, il attend une image complète :
/// décoder la suite d'une image manquante ne donnerait que des débris.
#[derive(Default)]
pub struct Assembler {
    frames: BTreeMap<u32, Partial>,
    next: u32,
    synced: bool,
    pub lost: u32,
}

impl Assembler {
    pub fn need_key(&self) -> bool {
        !self.synced
    }
    /// Abandonne le retard et repart de la prochaine image complète.
    pub fn resync(&mut self) {
        self.synced = false;
    }

    pub fn push(&mut self, frame: u32, key: bool, part: u16, parts: u16, data: Vec<u8>) -> Vec<(u32, Vec<u8>)> {
        // Une image très en avance ne doit pas faire grossir la mémoire.
        if frame < self.next || part >= parts {
            return vec![];
        }
        let p = self.frames.entry(frame).or_insert_with(|| Partial { key, have: 0, parts: vec![None; parts as usize] });
        if p.parts.len() != parts as usize || p.parts[part as usize].is_some() {
            return vec![];
        }
        p.parts[part as usize] = Some(data);
        p.have += 1;
        let whole = |p: &Partial| p.have == p.parts.len();
        if self.synced && !self.frames.get(&self.next).is_some_and(whole) && self.frames.iter().any(|(&f, p)| f > self.next && whole(p)) {
            self.lost += 1;
            self.synced = false;
        }
        if !self.synced && let Some(k) = self.frames.iter().rev().find(|(_, p)| p.key && whole(p)).map(|(&f, _)| f) {
            self.next = k;
            self.synced = true;
        }
        while self.frames.len() > 16 {
            self.frames.pop_first();
        }
        let mut out = vec![];
        while self.synced && self.frames.get(&self.next).is_some_and(whole) {
            let p = self.frames.remove(&self.next).expect("présente");
            out.push((self.next, p.parts.into_iter().flatten().flatten().collect()));
            self.next += 1;
        }
        self.frames = self.frames.split_off(&self.next);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const KEY: [u8; 32] = [7; 32];

    fn feed(a: &mut Assembler, p: Packet) -> Vec<u32> {
        let Packet::Video { frame, key, part, parts, data } = p else { panic!() };
        a.push(frame, key, part, parts, data).into_iter().map(|f| f.0).collect()
    }
    fn image(n: u32, key: bool) -> Vec<Packet> {
        split(n, key, &vec![n as u8; MAX_DATA * 2 + 5]).collect()
    }

    #[test]
    fn packets_survive_the_trip() {
        let (mut s, mut o) = (Sealer::new(&KEY, Side::Pc), Opener::new(&KEY, Side::Pc));
        let f = Feedback { need_key: true, shown_frame: 1, shown_at: 2, shown: 3, skipped: 4, lost: 5, waiting: 6 };
        for p in [Packet::Audio { seq: 9, data: vec![1; AUDIO_BYTES] }, Packet::Ping { t: 5 }, Packet::Pong { t: 5, now: 8 }, Packet::Feedback(f), Packet::Bye, image(3, true).remove(2)] {
            assert_eq!(o.open(&s.seal(&p)), Some(p));
        }
        assert!(s.seal(&image(1, true)[0]).len() <= 1472);
    }

    #[test]
    fn strangers_forgeries_and_replays_are_ignored() {
        let (mut s, mut o) = (Sealer::new(&KEY, Side::Pc), Opener::new(&KEY, Side::Pc));
        let (a, b) = (s.seal(&Packet::Bye), s.seal(&Packet::Bye));
        let mut bad = b.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(o.open(&bad), None);
        assert_eq!(o.open(&Sealer::new(&[8; 32], Side::Pc).seal(&Packet::Bye)), None);
        assert_eq!(o.open(&Sealer::new(&KEY, Side::Receiver).seal(&Packet::Bye)), None);
        assert_eq!(o.open(b"x"), None);
        assert!(o.open(&b).is_some() && o.open(&a).is_some());
        assert!(o.open(&b).is_none() && o.open(&a).is_none());
        for _ in 0..200 {
            assert!(o.open(&s.seal(&Packet::Bye)).is_some());
        }
        assert_eq!(o.open(&a), None);
    }

    #[test]
    fn disorder_and_duplicates_are_repaired() {
        let mut a = Assembler::default();
        let (k, f) = (image(0, true), image(1, false));
        assert!(a.need_key());
        assert!(feed(&mut a, k[2].clone()).is_empty());
        assert!(feed(&mut a, k[2].clone()).is_empty());
        assert!(feed(&mut a, f[0].clone()).is_empty());
        assert!(feed(&mut a, k[0].clone()).is_empty());
        assert_eq!(feed(&mut a, k[1].clone()), [0]);
        feed(&mut a, f[2].clone());
        assert_eq!(a.push(1, false, 1, 3, vec![1; MAX_DATA]), [(1, vec![1u8; MAX_DATA * 2 + 5])]);
        assert_eq!((a.lost, a.need_key()), (0, false));
    }

    #[test]
    fn a_loss_waits_for_a_full_image() {
        let mut a = Assembler::default();
        for p in image(0, true) {
            feed(&mut a, p);
        }
        feed(&mut a, image(1, false).remove(0));
        for n in 2..40 {
            for p in image(n, false) {
                assert!(feed(&mut a, p).is_empty());
            }
        }
        assert_eq!((a.lost, a.need_key()), (1, true));
        assert!(a.frames.len() <= 16);
        let got: Vec<u32> = image(40, true).into_iter().chain(image(41, false)).flat_map(|p| feed(&mut a, p)).collect();
        assert_eq!((got, a.need_key()), (vec![40, 41], false));
    }
}
