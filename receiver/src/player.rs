//! Un processus mpv et sa socket de contrôle JSON.
use crate::{config::Config, display::Screen, resolver::Media, sound};
use serde_json::{Value, json};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

#[derive(Debug, PartialEq)]
pub enum Event {
    Loaded,
    Dimensions(u32,u32),
    Eof,
    Failed(String),
    Position(f64),
    Duration(f64),
    Paused(bool),
    Exited,
}

pub struct Player {
    child: Option<Child>,
    tx: mpsc::UnboundedSender<Value>,
    modes: Option<Modes>,
    device: String,
    music: std::cell::Cell<bool>,
    away: std::cell::Cell<bool>,
}

/// Agrandir du 720p en 1080p soixante fois par seconde dépasse ce GPU : un quart des images
/// saute. Pour ces vidéos, c'est donc l'écran qui passe en 720p.
struct Modes {
    normal: String,
    fast: String,
    current: std::cell::RefCell<String>,
}

impl Modes {
    fn new(cfg: &Config, screen: Option<&Screen>) -> Option<Self> {
        let s = screen.filter(|_| cfg.video_output == "drm")?;
        let (normal, fast) = (s.mode(cfg.max_height)?.to_string(), s.mode(720)?.to_string());
        (normal != fast).then(|| Self { current: normal.clone().into(), normal, fast })
    }
    /// Définition à appliquer pour cette cadence, si elle change.
    fn switch(&self, fps: Option<f64>) -> Option<&str> {
        let want = if fps.is_some_and(|f| f > 31.0) { &self.fast } else { &self.normal };
        (*want != self.current.replace(want.clone())).then_some(want)
    }
}

const REQ_POSITION: u64 = 1;

pub fn args(cfg: &Config, screen: Option<&Screen>, socket: &Path, volume: u32) -> Vec<String> {
    let mut a: Vec<String> = [
        "--no-config", "--idle=yes", "--force-window=yes", "--no-terminal", "--ytdl=no", "--osc=no",
        "--osd-level=0", "--input-default-bindings=no", "--hwdec=no", "--profile=fast",
        "--framedrop=decoder+vo", "--cache=yes", "--demuxer-max-bytes=48MiB",
        "--demuxer-max-back-bytes=16MiB", "--network-timeout=20", "--sub-auto=no", "--volume-max=100",
    ]
    .map(String::from)
    .to_vec();
    a.push(format!("--input-ipc-server={}", socket.display()));
    a.push(format!("--volume={volume}"));
    if cfg.video_output == "drm" {
        a.push("--vo=gpu,drm".into());
        a.push("--gpu-context=drm".into());
        if let Some(s) = screen {
            a.push(format!("--drm-connector={}", s.connector));
            if let Some(m) = s.mode(cfg.max_height) {
                a.push(format!("--drm-mode={m}"));
            }
        }
    } else {
        a.push(format!("--vo={}", cfg.video_output));
    }
    a.push(format!("--audio-device={}", audio_device(cfg, screen)));
    a
}

pub(crate) fn audio_device(cfg: &Config, screen: Option<&Screen>) -> String {
    match screen {
        _ if !cfg.audio_device.is_empty() => cfg.audio_device.clone(),
        Some(s) if s.carries_audio() => "alsa/hdmi:CARD=Intel,DEV=0".into(),
        _ => "alsa/plughw:CARD=Intel,DEV=0".into(),
    }
}

impl Player {
    pub async fn spawn(
        cfg: &Config, screen: Option<&Screen>, volume: u32, on_event: impl Fn(Event) + Send + 'static,
    ) -> anyhow::Result<Self> {
        let socket = cfg.runtime_dir.join("mpv.sock");
        let _ = std::fs::remove_file(&socket);
        let device = audio_device(cfg, screen);
        if let Some(d) = device.strip_prefix("alsa/") {
            sound::write_config(&cfg.runtime_dir, d)?;
        }
        let mut child = Command::new(&cfg.mpv)
            .env("ALSA_CONFIG_PATH", sound::config_path(&cfg.runtime_dir))
            .args(args(cfg, screen, &socket, volume))
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        for _ in 0..100 {
            if let Ok(stream) = UnixStream::connect(&socket).await {
                let mut p = Self::attach(stream, on_event);
                p.send(json!({"command":["observe_property",4,"osd-dimensions"]}));
                p.child = Some(child);
                p.device = device;
                p.modes = Modes::new(cfg, screen);
                return Ok(p);
            }
            if let Some(status) = child.try_wait()? {
                anyhow::bail!("mpv s'est arrêté au démarrage ({status})");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        anyhow::bail!("mpv ne répond pas")
    }

    fn attach(stream: UnixStream, on_event: impl Fn(Event) + Send + 'static) -> Self {
        let (r, mut w) = stream.into_split();
        let (tx, mut rx) = mpsc::unbounded_channel::<Value>();
        tokio::spawn(async move {
            while let Some(v) = rx.recv().await {
                if w.write_all(format!("{v}\n").as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        tokio::spawn(async move {
            let mut lines = BufReader::new(r).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(e) = serde_json::from_str(&line).ok().as_ref().and_then(parse) {
                    on_event(e);
                }
            }
            on_event(Event::Exited);
        });
        let p = Self { child: None, tx, modes: None, device: String::new(), music:false.into(), away: false.into() };
        p.send(json!({"command":["observe_property", 2, "duration"]}));
        p.send(json!({"command":["observe_property", 3, "pause"]}));
        p
    }

    fn send(&self, v: Value) {
        let _ = self.tx.send(v);
    }

    pub fn load(&self, m: &Media, start: f64) {
        let mut o = serde_json::Map::new();
        if let Some(ua) = &m.user_agent {
            o.insert("user-agent".into(), json!(ua));
        }
        if let Some(r) = &m.referrer {
            o.insert("referrer".into(), json!(r));
        }
        if start > 0.0 && !m.live {
            o.insert("start".into(), json!(format!("{start:.1}")));
        }
        if self.music.replace(m.artist.is_some()) != m.artist.is_some() && !self.away.get() { self.away(false); }
        if m.artist.is_some() { o.insert("vid".into(),json!("no")); }
        if m.video.url.starts_with('/') {
            o.insert("load-unsafe-playlists".into(),json!("no"));
            o.insert("audio-file-auto".into(),json!("no"));
        }
        if m.photo {o.insert("image-display-duration".into(),json!("15"));}
        self.pause(false);
        self.cut_early_sound(!self.away.get());
        if let Some(mode) = self.modes.as_ref().and_then(|x| x.switch(m.fps)) {
            // mpv ne relit la définition qu'en rouvrant sa sortie.
            for (k, v) in [("vo", "null"), ("drm-mode", mode), ("vo", "gpu,drm")] {
                self.send(json!({"command":["set_property",k,v]}));
            }
        }
        self.send(json!({"command":{"name":"loadfile","url":m.mpv_url(),"flags":"replace","options":o}}));
    }
    pub fn stop(&self) {
        self.send(json!({"command":["stop"]}));
    }
    pub fn pause(&self, on: bool) {
        self.send(json!({"command":["set_property","pause",on]}));
    }
    pub fn seek(&self, to: f64) {
        self.cut_early_sound(true);
        self.send(json!({"command":["seek",to,"absolute"]}));
    }
    /// Son déporté : il part avant l'image. Au début d'une vidéo on le garde en entier et l'image
    /// se cale peu à peu ; après un saut, mieux vaut en couper un bout et être à l'heure tout de suite.
    fn cut_early_sound(&self, yes: bool) {
        self.send(json!({"command":["set_property","initial-audio-sync",yes]}));
    }
    pub fn volume(&self, v: u32) {
        self.send(json!({"command":["set_property","volume",v]}));
    }
    /// Son sur l'écran, ou recopié en avance pour un téléphone ou un PC.
    pub fn away(&self, on: bool) {
        if !self.device.starts_with("alsa/") {
            return;
        }
        self.away.set(on);
        let (device, delay) = if on { ("alsa/rustycast_away", -sound::LEAD.as_secs_f64()) } else if self.music.get() {("alsa/rustycast_music",0.0)} else { (self.device.as_str(), 0.0) };
        self.send(json!({"command":["set_property","audio-delay",delay]}));
        self.send(json!({"command":["set_property","audio-device",device]}));
    }
    pub fn poll_position(&self) {
        self.send(json!({"command":["get_property","time-pos"],"request_id":REQ_POSITION}));
    }
    pub fn art(&self,file:Option<&Path>,(w,h):(u32,u32)){
        if let Some(path)=file{
            let size=204*h/720;
            self.send(json!({"command":["overlay-add",7,66*w/1280,348*h/720,path,0,"bgra",384,384,1536,size,size]}));
        }else{self.send(json!({"command":["overlay-remove",7]}));}
    }
    pub fn overlay(&self, id: u32, ass: Option<&str>) {
        self.send(json!({"command":{"name":"osd-overlay","id":id,
            "format": if ass.is_some() {"ass-events"} else {"none"},
            "data": ass.unwrap_or(""),"res_x":1280,"res_y":720,"z":id}}));
    }

    /// Arrête mpv et attend qu'il ait rendu l'écran.
    pub async fn quit(mut self) {
        self.send(json!({"command":["quit"]}));
        if let Some(mut c) = self.child.take()
            && tokio::time::timeout(Duration::from_secs(3), c.wait()).await.is_err()
        {
            let _ = c.kill().await;
        }
    }
}

fn parse(v: &Value) -> Option<Event> {
    if v["request_id"] == json!(REQ_POSITION) && v.get("event").is_none() {
        return v["data"].as_f64().map(Event::Position);
    }
    match v["event"].as_str()? {
        "file-loaded" => Some(Event::Loaded),
        "end-file" => match v["reason"].as_str()? {
            "eof" => Some(Event::Eof),
            "error" => Some(Event::Failed(v["file_error"].as_str().unwrap_or("erreur inconnue").into())),
            _ => None,
        },
        "property-change" => match v["name"].as_str()? {
            "osd-dimensions" => Some(Event::Dimensions(v["data"]["w"].as_u64()? as u32,v["data"]["h"].as_u64()? as u32)),
            "duration" => v["data"].as_f64().map(Event::Duration),
            "pause" => v["data"].as_bool().map(Event::Paused),
            _ => None,
        },
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_drives_video_and_audio() {
        let cfg = Config::default();
        let tv = Screen { connector: "HDMI-A-1".into(), modes: vec!["1920x1080".into(), "1280x720".into()] };
        let a = args(&cfg, Some(&tv), Path::new("/s"), 40);
        for x in ["--drm-connector=HDMI-A-1", "--drm-mode=1920x1080", "--audio-device=alsa/hdmi:CARD=Intel,DEV=0", "--volume=40"] {
            assert!(a.iter().any(|y| y == x), "{x}");
        }
        let vga = Screen { connector: "VGA-1".into(), modes: vec!["1024x768".into()] };
        let a = args(&cfg, Some(&vga), Path::new("/s"), 40);
        assert!(a.iter().any(|y| y.contains("plughw")) && !a.iter().any(|y| y.contains("drm-mode")));
    }

    #[test]
    fn fast_videos_get_a_720p_screen() {
        let cfg = Config::default();
        let mut tv = Screen { connector: "HDMI-A-1".into(), modes: vec!["1920x1080".into(), "1280x720".into()] };
        let m = Modes::new(&cfg, Some(&tv)).unwrap();
        assert_eq!(m.switch(Some(30.0)), None);
        assert_eq!(m.switch(Some(59.94)), Some("1280x720"));
        assert_eq!(m.switch(Some(60.0)), None);
        assert_eq!(m.switch(None), Some("1920x1080"));
        tv.modes.pop();
        assert!(Modes::new(&cfg, Some(&tv)).is_none());
        assert!(Modes::new(&Config { video_output: "null".into(), ..Config::default() }, Some(&tv)).is_none());
    }

    #[tokio::test]
    async fn talks_to_a_fake_mpv() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let p = Player::attach(ours, move |e| drop(tx.send(e)));
        let (r, mut w) = theirs.into_split();
        let mut lines = BufReader::new(r).lines();
        p.load(
            &Media { artist:None, photo:false, title: None, duration: None, live: false, video: crate::resolver::Track { url: "https://v/x".into(), size: None }, audio: None, user_agent: Some("A, B".into()), referrer: None, fps: None, available_at: None },
            12.0,
        );
        let mut last = Value::Null;
        for _ in 0..5 {
            last = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        }
        assert_eq!(last["command"]["url"], "https://v/x");
        assert_eq!(last["command"]["options"], json!({"user-agent":"A, B","start":"12.0"}));
        w.write_all(
            b"{\"event\":\"file-loaded\"}\n{\"data\":3.5,\"request_id\":1,\"error\":\"success\"}\n\
              {\"event\":\"end-file\",\"reason\":\"stop\"}\nillisible\n{\"event\":\"end-file\",\"reason\":\"error\",\"file_error\":\"x\"}\n\
              {\"event\":\"end-file\",\"reason\":\"eof\"}\n",
        )
        .await
        .unwrap();
        drop(w);
        drop(lines);
        for want in [Event::Loaded, Event::Position(3.5), Event::Failed("x".into()), Event::Eof, Event::Exited] {
            assert_eq!(rx.recv().await.unwrap(), want);
        }
    }
}
