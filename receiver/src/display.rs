//! Choix de l'écran, extinction et textes affichés par-dessus mpv.
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Screen {
    /// Nom DRM, par exemple "HDMI-A-1".
    pub connector: String,
    /// Définitions acceptées, par exemple "1920x1080".
    pub modes: Vec<String>,
}

fn rank(connector: &str) -> u8 {
    match connector {
        c if c.starts_with("HDMI") => 0,
        c if c.starts_with("DP") => 1,
        c if c.starts_with("DVI") => 2,
        c if c.starts_with("VGA") => 3,
        c if c.starts_with("LVDS") || c.starts_with("eDP") => 5,
        _ => 4,
    }
}

impl Screen {
    /// Définition à imposer : celle des vidéos, si l'écran l'accepte. Sinon la sienne.
    pub fn mode(&self, max_height: u32) -> Option<&str> {
        let want = if max_height > 720 { "1920x1080" } else { "1280x720" };
        self.modes.iter().map(String::as_str).find(|m| *m == want)
    }
    pub fn is_internal(&self) -> bool {
        rank(&self.connector) == 5
    }
    pub fn carries_audio(&self) -> bool {
        rank(&self.connector) <= 1
    }
}

/// Écran externe branché en priorité, sinon la dalle du portable.
pub fn detect(drm: &Path) -> Option<Screen> {
    let mut found: Vec<Screen> = std::fs::read_dir(drm)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let connector = name.strip_prefix("card")?.split_once('-')?.1.to_string();
            let status = std::fs::read_to_string(e.path().join("status")).ok()?;
            if status.trim() != "connected" {
                return None;
            }
            let modes = std::fs::read_to_string(e.path().join("modes")).unwrap_or_default();
            Some(Screen { connector, modes: modes.lines().map(|m| m.trim().to_string()).collect() })
        })
        .collect();
    found.sort_by(|a, b| (rank(&a.connector), &a.connector).cmp(&(rank(&b.connector), &b.connector)));
    found.into_iter().next()
}

/// Éteint ou rallume toutes les sorties. À appeler quand mpv n'utilise pas l'écran.
pub fn blank(off: bool) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    const FBIOBLANK: libc::c_ulong = 0x4611;
    let fb = std::fs::File::options().read(true).write(true).open("/dev/fb0")?;
    let level: libc::c_ulong = if off { 4 } else { 0 };
    // SAFETY: FBIOBLANK prend un entier par valeur et `fb` reste ouvert pendant l'appel.
    let r = unsafe { libc::ioctl(fb.as_raw_fd(), FBIOBLANK as _, level) };
    if r < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) }
}

pub fn backlight(on: bool) {
    for e in std::fs::read_dir("/sys/class/backlight").into_iter().flatten().flatten() {
        let _ = std::fs::write(e.path().join("bl_power"), if on { "0" } else { "4" });
    }
}

/// Heure locale (heures, minutes).
pub fn clock() -> (i32, i32) {
    // SAFETY: `t` et `tm` sont valides, localtime_r n'en garde aucune référence.
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        (tm.tm_hour, tm.tm_min)
    }
}

/// Neutralise la syntaxe ASS dans un texte venu d'Internet.
pub fn escape(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '{' => '(',
            '}' => ')',
            '\\' => '/',
            c => c,
        })
        .collect();
    if clean.chars().count() > 90 {
        clean.chars().take(89).chain(['…']).collect()
    } else {
        clean
    }
}

/// Écran d'accueil et de chargement, sur une grille de 1280x720.
pub fn home(name: &str, line: &str, (h, m): (i32, i32)) -> String {
    format!(
        "{{\\an7\\pos(72,60)\\fs34\\bord0\\shad0\\c&HB8C4C8&}}{}\n\
         {{\\an1\\pos(66,560)\\fs190\\bord0\\shad0\\c&HF2F6F7&}}{h:02}:{m:02}\n\
         {{\\an1\\pos(72,640)\\fs34\\bord0\\shad0\\c&H5CC8FF&}}{}",
        escape(name),
        escape(line)
    )
}

pub fn pairing(code: &str) -> String {
    let spaced = format!("{} {}", &code[..3], &code[3..]);
    format!(
        "{{\\an5\\pos(640,360)\\p1\\bord0\\shad0\\c&H1A1412&}}m 0 0 l 720 0 720 340 0 340{{\\p0}}\n\
         {{\\an5\\pos(640,270)\\fs34\\bord0\\shad0\\c&HB8C4C8&}}Code à saisir sur l'appareil\n\
         {{\\an5\\pos(640,390)\\fs130\\bord0\\shad0\\c&H5CC8FF&}}{spaced}"
    )
}

pub fn volume(v: u32) -> String {
    format!("{{\\an9\\pos(1220,50)\\fs40\\bord2\\shad0\\c&HF2F6F7&}}Volume {v}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn external_screen_wins_and_falls_back() {
        let d = std::env::temp_dir().join(format!("rustycast-drm-{}", std::process::id()));
        let set = |c: &str, status: &str, modes: &str| {
            std::fs::create_dir_all(d.join(c)).unwrap();
            std::fs::write(d.join(c).join("status"), status).unwrap();
            std::fs::write(d.join(c).join("modes"), modes).unwrap();
        };
        set("card0", "", "");
        set("card0-LVDS-1", "connected\n", "1280x800\n");
        set("card0-VGA-1", "connected\n", "1920x1080\n");
        set("card0-HDMI-A-1", "connected\n", "1920x1080\n1280x720\n");
        let s = detect(&d).unwrap();
        assert_eq!((s.connector.as_str(), s.mode(1080), s.carries_audio()), ("HDMI-A-1", Some("1920x1080"), true));
        set("card0-HDMI-A-1", "disconnected\n", "");
        let s = detect(&d).unwrap();
        assert_eq!((s.connector.as_str(), s.mode(720), s.carries_audio()), ("VGA-1", None, false));
        set("card0-VGA-1", "disconnected\n", "");
        assert!(detect(&d).unwrap().is_internal());
        assert_eq!(detect(&d).unwrap().mode(1080), None);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn titles_cannot_inject_ass() {
        assert_eq!(escape("a{\\fs500}b\n"), "a(/fs500)b");
        assert_eq!(escape(&"é".repeat(200)).chars().count(), 90);
    }
}
