use std::collections::VecDeque;
#[derive(Default)]
pub struct Spectrum {
    samples: Vec<f32>,
    frames: VecDeque<(u64, [f32; 24])>,
    last: [f32; 24],
}
impl Spectrum {
    pub fn push(&mut self, pcm: &[u8], end: u64) {
        for (i, p) in pcm.chunks_exact(4).enumerate() {
            let l = i16::from_le_bytes([p[0], p[1]]) as f32;
            let r = i16::from_le_bytes([p[2], p[3]]) as f32;
            self.samples.push((l + r) / 65536.);
            if self.samples.len() == 2048 {
                let frame = analyse(&self.samples);
                self.samples.clear();
                let at = end.saturating_sub(((pcm.len() / 4 - i - 1) * 1000 / 48) as u64);
                if self.frames.len() == 32 {
                    self.frames.pop_front();
                }
                self.frames.push_back((at, frame));
            }
        }
    }
    pub fn read(&mut self, now: u64) -> [f32; 24] {
        self.last.iter_mut().for_each(|v| *v *= 0.77);
        while self.frames.front().is_some_and(|(t, _)| *t <= now) {
            let (_, frame) = self.frames.pop_front().unwrap();
            for (v, f) in self.last.iter_mut().zip(frame) {
                *v = v.max(f)
            }
        }
        self.last
    }
}
// Goertzel sur une fenêtre de Hann, de 47 Hz à 12 kHz.
fn analyse(samples: &[f32]) -> [f32; 24] {
    let mut x = [0.; 2048];
    for (i, v) in samples.iter().enumerate() {
        x[i] = v * (0.5 - 0.5 * (i as f32 * std::f32::consts::TAU / 2048.).cos())
    }
    std::array::from_fn(|i| {
        let freq = 46.875 * 2f32.powf(i as f32 * 8. / 23.);
        let c = 2. * (std::f32::consts::TAU * freq / 48000.).cos();
        let (mut a, mut b) = (0., 0.);
        for &v in &x {
            (a, b) = (v + c * a - b, a)
        }
        let power = (a * a + b * b - c * a * b).max(0.) / 512f32.powi(2);
        ((10. * power.max(1e-8).log10() + 68.) / 58.).clamp(0., 1.)
    })
}
#[test]
fn bass_and_silence() {
    assert_eq!(analyse(&[0.; 2048]), [0.; 24]);
    let tone: Vec<_> = (0..2048)
        .map(|i| (i as f32 * std::f32::consts::TAU / 1024.).sin())
        .collect();
    let b = analyse(&tone);
    assert!(b[0] > 0.9 && b[20] < 0.01);
}
