use crate::display::escape;
use serde::{Deserialize, Serialize};
use std::fmt::Write;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Countdown {
    pub year: i32,
    pub always: bool,
}

impl Countdown {
    pub fn remaining(&self) -> i64 {
        // mktime applique le fuseau local du récepteur, y compris les changements d'heure.
        unsafe {
            let mut tm: libc::tm = std::mem::zeroed();
            tm.tm_year = self.year.clamp(1970, 9999) - 1900;
            tm.tm_mday = 1;
            tm.tm_isdst = -1;
            libc::mktime(&mut tm) - libc::time(std::ptr::null_mut())
        }
    }
    pub fn frame(&self, left: i64, phase: f32) -> String {
        if left <= -30 || (!self.always && left > 7200) {
            return String::new();
        }
        let mut s = String::new();
        if left > 10 {
            let days = if left >= 86400 {
                format!("{} j  ", left / 86400)
            } else {
                String::new()
            };
            rect(&mut s, 668, 32, 552, 74, "261A15");
            label(
                &mut s,
                944,
                69,
                34,
                "5CC8FF",
                &format!(
                    "{}   /   {days}{:02}:{:02}:{:02}",
                    self.year,
                    left / 3600 % 24,
                    left / 60 % 60,
                    left % 60
                ),
            );
        } else {
            rect(&mut s, 0, 0, 1280, 720, "211510");
            let colors = ["5CC8FF", "C09CFF", "EDE28A", "EDF5FF", "9671FF"];
            for i in 0..96 {
                let t = (phase * 0.42 + (i % 4) as f32 * 0.25).fract();
                let a = i as f32 * 2.39996;
                let r = (1. - (1. - t).powi(3)) * 245.;
                let x = [145, 1110, 180, 1150][i % 4] + (a.cos() * r) as i32;
                let y = [140, 430, 490, 175][i % 4] + (a.sin() * r + 95. * t * t) as i32;
                rect(&mut s, x, y, 5, 6 + (i % 9) as i32, colors[i % 5]);
            }
            let pulse = (phase * std::f32::consts::TAU).cos();
            let (top, main) = if left > 0 {
                (format!("CAP SUR {}", self.year), left.to_string())
            } else {
                ("Bonne année !".into(), self.year.to_string())
            };
            label(&mut s, 640, 208, 64, "5CC8FF", &top);
            label(&mut s, 640, 406, 210 + (pulse * 8.) as i32, "F2F6F7", &main);
        }
        s
    }
}
fn rect(s: &mut String, x: i32, y: i32, w: i32, h: i32, color: &str) {
    let _ = writeln!(
        s,
        "{{\\an7\\pos({x},{y})\\bord0\\shad0\\c&H{color}&\\p1}}m 0 0 l {w} 0 {w} {h} 0 {h}{{\\p0}}"
    );
}
fn label(s: &mut String, x: i32, y: i32, size: i32, color: &str, text: &str) {
    let _ = writeln!(
        s,
        "{{\\an5\\pos({x},{y})\\q2\\bord0\\shad0\\fs{size}\\b1\\c&H{color}&}}{}",
        escape(text)
    );
}
fn short(t: &str, n: usize) -> String {
    if t.chars().count() > n {
        t.chars().take(n - 1).chain(['…']).collect()
    } else {
        t.into()
    }
}
fn stamp(t: f64) -> String {
    let t = t as u64;
    format!("{}:{:02}", t / 60, t % 60)
}
pub fn song(
    title: &str,
    artist: &str,
    pos: f64,
    duration: Option<f64>,
    paused: bool,
    bands: [f32; 24],
    qr: bool,
    art: bool,
) -> String {
    let mut s = String::new();
    if art {
        rect(&mut s, 0, 0, 1280, 348, "201612");
        rect(&mut s, 0, 348, 66, 204, "201612");
        rect(&mut s, 270, 348, 1010, 204, "201612");
        rect(&mut s, 0, 552, 1280, 168, "201612");
    } else {
        rect(&mut s, 0, 0, 1280, 720, "201612");
    }
    let colors = [
        "5CC8FF", "68ACFF", "808EFF", "9976F1", "AD75DA", "CD78C2", "E784AD", "F0A598",
    ];
    for i in 0..72 {
        let f = (i % 3) as f32 / 3.;
        let v = bands[i / 3] * (1. - f) + bands[(i / 3 + 1).min(23)] * f;
        let h = 3 + (v * 128.) as i32;
        rect(&mut s, 66 + i as i32 * 16, 260 - h, 10, h, colors[i / 9]);
        rect(&mut s, 66 + i as i32 * 16, 267, 10, 2 + h / 3, "473132");
    }
    label(
        &mut s,
        212,
        73,
        25,
        "5CC8FF",
        if paused {
            "RUSTY   /   PAUSE"
        } else {
            "RUSTY   /   MUSIQUE"
        },
    );
    let width = if qr { 730 } else { 1146 };
    let inset = if art { 236 } else { 0 };
    let center = 66 + (width + inset) / 2;
    let name = short(title, ((width - inset) / 25) as usize);
    let size = ((width - inset) * 10 / (name.chars().count().max(1) as i32 * 7)).clamp(32, 72);
    label(&mut s, center, 413, size, "F2F6F7", &name);
    label(
        &mut s,
        center,
        488,
        34,
        "5CC8FF",
        &short(artist, ((width - inset) / 25) as usize),
    );
    rect(&mut s, 66, 585, width, 7, "50403C");
    let end = if let Some(d) = duration.filter(|d| *d > 0.) {
        let w = (width as f64 * (pos / d).clamp(0., 1.)) as i32;
        if w > 0 {
            rect(&mut s, 66, 585, w, 7, "5CC8FF")
        }
        rect(&mut s, 61 + w, 579, 12, 19, "F2F6F7");
        stamp(d)
    } else {
        "—".into()
    };
    label(&mut s, 112, 634, 26, "F2F6F7", &stamp(pos));
    label(&mut s, width + 20, 634, 26, "C4B6AE", &end);
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview() {
        let c = Countdown {
            year: 2027,
            always: true,
        };
        let bands =
            std::array::from_fn(|i| 0.15 + 0.78 * (i as f32 * 2.15 + 1.).sin().abs().powi(3));
        let music = song(
            "Nuit d’hiver",
            "Nova & Lune",
            105.,
            Some(246.),
            false,
            bands,
            false,
            false,
        ) + &c.frame(3762, 0.);
        assert!(music.contains("1:45") && music.contains("4:06"));
        assert!(!song("{bad}", "", 0., None, true, bands, true, false).contains("{bad}"));
        if let Ok(dir) = std::env::var("RUSTYCAST_PREVIEW") {
            for (file, data) in [("musique", music), ("minuit", c.frame(0, 0.42))] {
                std::fs::write(std::path::Path::new(&dir).join(file), data).unwrap();
            }
        }
    }
    #[test]
    fn midnight() {
        let mut c = Countdown {
            year: 2031,
            always: false,
        };
        assert!(c.frame(7201, 0.).is_empty());
        assert!(c.frame(7200, 0.).contains("02:00:00"));
        assert!(c.frame(1, 0.).contains("2031"));
        assert!(c.frame(0, 0.).contains("Bonne année"));
        assert!(c.frame(-30, 0.).is_empty());
        c.always = true;
        assert!(c.frame(90000, 0.).contains("1 j"));
    }
}
