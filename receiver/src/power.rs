//! Décide quand éteindre l'écran puis endormir la machine. Logique pure, horloge fournie.
use std::path::Path;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activity {
    Idle,
    Busy,
    Paused,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Light,
    Deep,
}

pub struct Power {
    pub light: bool,
    last: Instant,
    light_after: Duration,
    paused_after: Duration,
    deep_after: Duration,
}

impl Power {
    pub fn new(now: Instant, light_after: Duration, paused_after: Duration, deep_after: Duration) -> Self {
        Self { light: false, last: now, light_after, paused_after, deep_after }
    }

    pub fn touch(&mut self, now: Instant) {
        self.last = now;
    }

    pub fn tick(&mut self, now: Instant, activity: Activity, deep_allowed: bool) -> Option<Action> {
        if activity == Activity::Busy {
            self.last = now;
            return None;
        }
        let idle = now.saturating_duration_since(self.last);
        if !self.light {
            let limit = if activity == Activity::Paused { self.paused_after } else { self.light_after };
            return (idle >= limit).then_some(Action::Light);
        }
        (deep_allowed && idle >= self.deep_after).then_some(Action::Deep)
    }
}

fn read(path: std::path::PathBuf) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

/// Première interface filaire physique.
pub fn find_ethernet(net: &Path) -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir(net)
        .ok()?
        .flatten()
        .filter(|e| e.path().join("device").exists() && !e.path().join("wireless").exists())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names.sort();
    names.into_iter().next()
}

pub fn mac(net: &Path, iface: &str) -> Option<String> {
    read(net.join(iface).join("address"))
}

/// Vrai seulement si un paquet magique peut réellement arriver : câble branché et réveil armé.
pub fn wol_ready(net: &Path, iface: &str) -> bool {
    let dir = net.join(iface);
    read(dir.join("carrier")).as_deref() == Some("1")
        && read(dir.join("device/power/wakeup")).as_deref() == Some("enabled")
}

#[cfg(test)]
mod tests {
    use super::*;
    const M: Duration = Duration::from_secs(60);

    fn power(now: Instant) -> Power {
        Power::new(now, 10 * M, 30 * M, 30 * M)
    }

    #[test]
    fn idle_goes_light_then_deep() {
        let t = Instant::now();
        let mut p = power(t);
        assert_eq!(p.tick(t + 9 * M, Activity::Idle, true), None);
        assert_eq!(p.tick(t + 10 * M, Activity::Idle, true), Some(Action::Light));
        p.light = true;
        assert_eq!(p.tick(t + 29 * M, Activity::Idle, true), None);
        assert_eq!(p.tick(t + 30 * M, Activity::Idle, true), Some(Action::Deep));
    }

    #[test]
    fn never_deep_without_wake_on_lan() {
        let t = Instant::now();
        let mut p = power(t);
        p.light = true;
        assert_eq!(p.tick(t + 600 * M, Activity::Idle, false), None);
    }

    #[test]
    fn playback_keeps_awake_and_restarts_the_delay() {
        let t = Instant::now();
        let mut p = power(t);
        assert_eq!(p.tick(t + 100 * M, Activity::Busy, true), None);
        assert_eq!(p.tick(t + 109 * M, Activity::Idle, true), None);
        assert_eq!(p.tick(t + 110 * M, Activity::Idle, true), Some(Action::Light));
    }

    #[test]
    fn pause_waits_longer() {
        let t = Instant::now();
        let mut p = power(t);
        assert_eq!(p.tick(t + 29 * M, Activity::Paused, true), None);
        assert_eq!(p.tick(t + 30 * M, Activity::Paused, true), Some(Action::Light));
    }

    #[test]
    fn wol_needs_cable_and_wakeup() {
        let d = std::env::temp_dir().join(format!("rustycast-net-{}", std::process::id()));
        let power = d.join("eth0/device/power");
        std::fs::create_dir_all(&power).unwrap();
        std::fs::create_dir_all(d.join("awl0/device")).unwrap();
        std::fs::create_dir_all(d.join("awl0/wireless")).unwrap();
        std::fs::write(d.join("eth0/carrier"), "0\n").unwrap();
        std::fs::write(power.join("wakeup"), "enabled\n").unwrap();
        assert_eq!(find_ethernet(&d).as_deref(), Some("eth0"));
        assert!(!wol_ready(&d, "eth0"));
        std::fs::write(d.join("eth0/carrier"), "1\n").unwrap();
        assert!(wol_ready(&d, "eth0"));
        std::fs::write(power.join("wakeup"), "disabled\n").unwrap();
        assert!(!wol_ready(&d, "eth0"));
        std::fs::remove_dir_all(d).unwrap();
    }
}
