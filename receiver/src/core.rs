//! Tâche unique qui possède tout l'état : lecture, file, écran et veille.
use crate::cast::{Params, Session};
use crate::config::Config;
use crate::display::{self, Screen};
use crate::party::{self, PER_GUEST, Party, Wifi};
use crate::player::{Event, Player};
use crate::power::{self, Action, Activity, Power};
use crate::proxy::Proxy;
use crate::resolver::{self, Media};
use crate::sound::{Block, Sound};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{mpsc, oneshot, watch};

const MAX_QUEUE: usize = 100;
const NET: &str = "/sys/class/net";
const DRM: &str = "/sys/class/drm";

#[derive(Debug, Deserialize, Clone, PartialEq)]
#[serde(tag = "cmd", content = "value", rename_all = "snake_case")]
pub enum Command {
    Toggle,
    Pause,
    Resume,
    Next,
    Stop,
    Sleep,
    Wake,
    SeekBy(f64),
    SeekTo(f64),
    Volume(u32),
    Remove(u64),
    /// Déplace un élément de la file à la place `to`, comptée depuis zéro.
    Move { id: u64, to: usize },
    /// Lit tout de suite un élément de la file, et laisse les autres en attente.
    PlayNow(u64),
    Party(bool),
    PartyQr(bool),
    NewYear(Option<crate::scene::Countdown>),
    /// Remet le son sur l'écran, quel que soit l'appareil qui l'a pris.
    SoundHome,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Playback {
    Idle,
    Loading,
    Playing,
    Paused,
    /// L'écran d'un PC est diffusé.
    Casting,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Item {
    pub id: u64,
    pub url: String,
    pub title: Option<String>,
    /// Prénom donné par l'invité, vide s'il n'en a pas mis.
    pub by: Option<String>,
    #[serde(skip)]
    pub from: Option<IpAddr>,
    #[serde(skip)]
    local: Option<Arc<crate::upload::Local>>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct State {
    pub power: &'static str,
    pub playback: Playback,
    pub artist:Option<String>,
    pub cover_id:Option<u64>,
    #[serde(skip)]
    pub cover:Option<Arc<crate::cover::Cover>>,
    pub title: Option<String>,
    pub url: Option<String>,
    pub position: f64,
    pub duration: Option<f64>,
    pub live: bool,
    pub volume: u32,
    pub queue: Vec<Item>,
    pub error: Option<String>,
    /// Appareils qui jouent le son à la place de l'écran.
    pub sound: Vec<String>,
    pub party: Option<party::Shown>,
    /// Nom du Wi-Fi proposé aux invités. Le mot de passe n'est jamais renvoyé.
    pub wifi: Option<String>,
}

pub struct Guest {
    pub code: String,
    pub url: String,
    pub title: Option<String>,
    pub name: String,
    pub from: IpAddr,
}

pub enum Msg {
    /// Un appareil a pris ou rendu le son.
    Listeners,
    Phone(String,oneshot::Sender<Option<crate::phone::Access>>),
    PhoneEnd(u64,bool),
    PhoneTags(u64,crate::phone::Tags),
    PhoneArt(u64,Vec<u8>),
    Cover(u64,Arc<crate::cover::Cover>),
    Local(Arc<crate::upload::Local>,oneshot::Sender<bool>),
    /// Répond avec le nombre de musiques à attendre avant celle-ci.
    Guest(Guest, oneshot::Sender<Result<usize, String>>),
    Wifi(Option<Wifi>),
    Play { url: String, title: Option<String> },
    Queue { url: String, title: Option<String> },
    Command(Command),
    ShowCode(String, Duration),
    HideCode,
    /// Répond avec le port UDP et la clé de la diffusion.
    CastStart(Params, oneshot::Sender<Result<(u16, [u8; 32]), String>>),
    CastStop,
    CastEnded(u64, Option<String>),
    Resolved(u64, Result<Media, String>),
    Mpv(u64, Event),
    Shutdown,
}

pub struct Core {
    cfg: Arc<Config>,
    proxy: Proxy,
    sound: Arc<Sound>,
    away: bool,
    tx: mpsc::UnboundedSender<Msg>,
    out: watch::Sender<State>,
    player: Option<Player>,
    player_gen: u64,
    player_since: Instant,
    retry_at: Option<Instant>,
    screen: Option<Screen>,
    current: Option<Item>,
    media: Option<Media>,
    /// Le fichier est chargé dans mpv : ses événements de fin nous concernent.
    loaded: bool,
    playback: Playback,
    resolve_gen: u64,
    resolving: Option<tokio::task::JoinHandle<()>>,
    position: f64,
    renewed_at: f64,
    renewals: u32,
    duration: Option<f64>,
    volume: u32,
    queue: VecDeque<Item>,
    next_id: u64,
    error: Option<String>,
    code: Option<(String, Instant)>,
    volume_until: Option<Instant>,
    drawn: Option<String>,
    cover:Option<Arc<crate::cover::Cover>>,
    art_task:Option<tokio::task::JoinHandle<()>>,
    art_visible:bool,
    dimensions:(u32,u32),
    power: Power,
    deep: bool,
    ethernet: Option<String>,
    party: Option<Party>,
    wifi: Option<Wifi>,
    address: Option<Ipv4Addr>,
    corner: Option<String>,
    cast: Option<(Session, String)>,
    phone:Option<crate::phone::Session>,
    cast_gen: u64,
    clocks: (Instant, SystemTime),
}

impl Core {
    pub fn start(cfg: Arc<Config>, proxy: Proxy, sound: Arc<Sound>) -> (mpsc::UnboundedSender<Msg>, watch::Receiver<State>, tokio::task::JoinHandle<()>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let now = Instant::now();
        let secs = Duration::from_secs;
        let volume = std::fs::read_to_string(cfg.state_dir.join("volume")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(70).min(100);
        let ethernet = if cfg.ethernet.is_empty() { power::find_ethernet(Path::new(NET)) } else { Some(cfg.ethernet.clone()) };
        let first = State {
            power: "active", artist:None,cover_id:None,cover:None, playback: Playback::Idle, title: None, url: None, position: 0.0,
            duration: None, live: false, volume, queue: vec![], error: None, sound: vec![], party: None, wifi: None,
        };
        let (out, state) = watch::channel(first);
        let core = Core {
            power: Power::new(now, secs(cfg.light_after_secs), secs(cfg.paused_after_secs), secs(cfg.deep_after_secs)),
            wifi: Wifi::load(&cfg.state_dir), party: Party::handoff(&cfg.state_dir), address: party::address(), corner: None,
            cfg, proxy, sound, away: false, tx: tx.clone(), out, player: None, player_gen: 0, player_since: now, retry_at: Some(now),
            screen: None, current: None, media: None, loaded: false, playback: Playback::Idle, resolve_gen: 0,
            resolving: None, position: 0.0, renewed_at: 0.0, renewals: 0, duration: None, volume, queue: VecDeque::new(), next_id: 1,
            error: None, code: None, volume_until: None, drawn: None, cover:None,art_task:None,art_visible:false,dimensions:(1920,1080), deep: false, ethernet, cast: None, phone:None, cast_gen: 0,
            clocks: (now, SystemTime::now()),
        };
        (tx, state, tokio::spawn(core.run(rx)))
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Msg>) {
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut frames=tokio::time::interval(Duration::from_millis(80));
        frames.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut n = 0u64;
        loop {
            tokio::select! {
                _ = frames.tick(), if self.player.is_some() && (self.phone.is_some() || self.sound.music.load(std::sync::atomic::Ordering::Relaxed) || self.party.as_ref().is_some_and(|p|p.new_year.as_ref().is_some_and(|c|(-29..=11).contains(&c.remaining())))) => { self.draw(true); continue; }
                msg = rx.recv() => match msg {
                    None | Some(Msg::Shutdown) => break,
                    Some(m) => self.handle(m).await,
                },
                _ = tick.tick() => { n += 1; self.tick(n).await; }
            }
            self.draw(false);
            self.publish();
        }
        self.end_cast().await;
        if let Some(p) = self.player.take() {
            p.quit().await;
        }
        self.save_volume();
        if self.cfg.video_output == "drm" {
            let _ = display::blank(false);
            display::backlight(true);
        }
    }

    async fn handle(&mut self, msg: Msg) {
        match msg {
            Msg::Play { url, title } => {
                self.end_cast().await;
                self.wake().await;
                let item = self.item(url, title);
                self.begin(item);
            }
            Msg::Queue { url, title } => {
                self.end_cast().await;
                self.wake().await;
                let item = self.item(url, title);
                if self.queue.len() < MAX_QUEUE {
                    self.enqueue(item);
                } else {
                    self.error = Some("La file d'attente est pleine.".into());
                }
            }
            Msg::Phone(name,reply)=>{
                if self.playback!=Playback::Idle || self.current.is_some() || self.cast.is_some() || !self.queue.is_empty() {
                    let _=reply.send(None);
                    return
                }
                self.wake().await;
                let device=crate::player::audio_device(&self.cfg,self.screen.as_ref());
                let device=device.strip_prefix("alsa/").unwrap_or(&device).to_owned();
                let item=self.item("rustycast:phone".into(),Some(name.clone()));
                let id=item.id;
                let (stop,stopped)=oneshot::channel();
                if reply.send(Some(crate::phone::Access{id,device,stopped})).is_ok(){
                    self.error=None;
                    self.current=Some(item);
                    self.phone=Some(crate::phone::Session{id,name,tags:Default::default(),_stop:stop});
                    self.playback=Playback::Casting;
                }
            }
            Msg::PhoneEnd(id,failed)=>{
                if self.phone.as_ref().is_some_and(|p|p.id==id){
                    self.advance();
                    if failed{self.error=Some("La diffusion sonore du téléphone a été interrompue.".into());}
                }
            }
            Msg::PhoneTags(id,tags)=>{
                if let Some(phone)=&mut self.phone && phone.id==id && let Some(item)=&mut self.current{
                    if tags.changed || phone.tags.title!=tags.title || phone.tags.artist!=tags.artist{
                        self.next_id+=1;
                        item.id=self.next_id;
                        self.cover=None;
                        if let Some(t)=self.art_task.take(){t.abort();}
                    }
                    item.title=Some(if tags.title.is_empty(){phone.name.clone()}else{tags.title.chars().take(180).collect()});
                    self.position=tags.position.clamp(0.,604800.);
                    self.duration=tags.duration.filter(|d|*d>0. && *d<=604800.);
                    phone.tags=tags;
                }
            }
            Msg::PhoneArt(id,bytes)=>{
                if self.phone.as_ref().is_some_and(|p|p.id==id) && let Some(item)=&mut self.current{
                    if let Some(t)=self.art_task.take(){t.abort();}
                    self.next_id+=1;
                    item.id=self.next_id;
                    self.cover=None;
                    let (cfg,tx,key)=(self.cfg.clone(),self.tx.clone(),item.id);
                    self.art_task=Some(tokio::spawn(async move{
                        if let Ok(Some(image))=tokio::time::timeout(Duration::from_secs(5),crate::cover::from_phone(&cfg,bytes)).await{
                            let _=tx.send(Msg::Cover(key,Arc::new(image)));
                        }
                    }));
                }
            }
            Msg::Cover(id,image)=>{
                if self.current.as_ref().is_some_and(|c|c.id==id){self.cover=Some(image);}
            }
            Msg::Local(file,reply)=>{
                if self.queue.len()>=MAX_QUEUE || self.cast.is_some(){let _=reply.send(false);return}
                self.wake().await;
                let mut item=self.item("rustycast:local".into(),Some(file.title.clone()));
                item.local=Some(file);
                self.enqueue(item);
                let _=reply.send(true);
            }
            Msg::Listeners => {
                let away = self.sound.away.load(std::sync::atomic::Ordering::Relaxed);
                if away != std::mem::replace(&mut self.away, away) && let Some(p) = &self.player {
                    p.away(away);
                }
            }
            Msg::Guest(g, reply) => {
                let _ = reply.send(self.guest(g));
            }
            Msg::Wifi(w) => self.wifi = w,
            Msg::Command(c) => self.command(c).await,
            Msg::ShowCode(code, ttl) => {
                self.wake().await;
                self.code = Some((code, Instant::now() + ttl));
            }
            Msg::HideCode => self.code = None,
            Msg::CastStart(p, reply) => {
                let r = self.start_cast(p).await;
                if let Err(e) = &r {
                    self.error = Some(e.clone());
                    self.wake().await;
                }
                if reply.send(r).is_err() {
                    self.end_cast().await;
                    self.wake().await;
                }
            }
            Msg::CastStop => {
                self.end_cast().await;
                self.wake().await;
            }
            Msg::CastEnded(g, why) => {
                if g == self.cast_gen && self.cast.is_some() {
                    if let Some(w) = &why {
                        eprintln!("diffusion arrêtée : {w}");
                    }
                    self.end_cast().await;
                    self.error = why;
                    self.wake().await;
                }
            }
            Msg::Resolved(g, result) if g == self.resolve_gen => match result {
                Ok(media) => {
                    if let (Some(c), Some(t)) = (self.current.as_mut(), &media.title) {
                        c.title = Some(t.clone());
                    }
                    self.duration = media.duration;
                    self.media = Some(self.proxy.wrap(media));
                    self.load();
                }
                Err(e) => {
                    self.error = Some(e);
                    self.advance();
                }
            },
            Msg::Mpv(g, e) if g == self.player_gen => self.on_player(e),
            Msg::Resolved(..) | Msg::Mpv(..) | Msg::Shutdown => {}
        }
    }

    async fn command(&mut self, c: Command) {
        if c == Command::Sleep {
            self.light().await;
            return;
        }
        self.wake().await;
        let playing = matches!(self.playback, Playback::Playing | Playback::Paused);
        match c {
            Command::Toggle | Command::Pause | Command::Resume if playing => {
                let pause = match c {
                    Command::Pause => true,
                    Command::Resume => false,
                    _ => self.playback == Playback::Playing,
                };
                if let Some(p) = &self.player {
                    p.pause(pause);
                }
                if pause {
                    self.sound.flush();
                }
            }
            Command::SeekBy(d) if playing => self.seek(self.position + d),
            Command::SeekTo(t) if playing => self.seek(t),
            Command::Volume(v) => {
                self.volume = v.min(100);
                self.volume_until = Some(Instant::now() + Duration::from_secs(2));
                if let Some((s, _)) = &self.cast {
                    s.volume.store(self.volume, std::sync::atomic::Ordering::Relaxed);
                }
                if let Some(p) = &self.player {
                    p.volume(self.volume);
                    p.overlay(2, Some(&display::volume(self.volume)));
                }
            }
            Command::Next => self.advance(),
            Command::Stop if self.phone.is_some()=>self.advance(),
            Command::Stop if self.cast.is_some() => {
                self.end_cast().await;
                self.wake().await;
            }
            Command::Stop if self.party.is_some() => {
                // Les musiques des invités restent en attente : « Suivant » relance la liste.
                self.reset();
                self.error = None;
            }
            Command::Stop => {
                self.queue.clear();
                self.advance();
            }
            Command::Move { id, to } => {
                if let Some(i) = self.queue.iter().position(|q| q.id == id) && let Some(item) = self.queue.remove(i) {
                    self.queue.insert(to.min(self.queue.len()), item);
                }
            }
            Command::PlayNow(id) => {
                if let Some(i) = self.queue.iter().position(|q| q.id == id) && let Some(item) = self.queue.remove(i) {
                    self.end_cast().await;
                    self.wake().await;
                    self.begin(item);
                }
            }
            Command::SoundHome => drop(self.sound.blocks.send(Block::Leave)),
            Command::Party(on) if on != self.party.is_some() => {
                self.party = on.then(Party::new);
                self.address = party::address();
            }
            Command::NewYear(choice) => {
                if let Some(p)=&mut self.party{
                    p.new_year=choice.filter(|v|(1970..=9999).contains(&v.year) && v.remaining()>0);
                    p.active=Instant::now();
                }
            }
            Command::PartyQr(on) => {
                if let Some(p) = &mut self.party {
                    p.show = on;
                    p.active = Instant::now();
                }
            }
            Command::Remove(id) => self.queue.retain(|i| i.id != id),
            _ => {}
        }
    }

    fn seek(&mut self, to: f64) {
        if !to.is_finite() {
            return;
        }
        let to = to.clamp(0.0, self.duration.map_or(f64::MAX, |d| (d - 1.0).max(0.0)));
        self.position = to;
        self.sound.flush();
        if let Some(p) = &self.player {
            p.seek(to);
        }
    }

    fn item(&mut self, url: String, title: Option<String>) -> Item {
        self.next_id += 1;
        Item { id: self.next_id, url, title, by: None, from: None, local:None }
    }

    /// Ajoute à la file, et démarre la lecture si rien ne joue.
    fn enqueue(&mut self, item: Item) {
        self.queue.push_back(item);
        if self.current.is_none() && self.cast.is_none() {
            self.advance();
        }
    }

    fn guest(&mut self, g: Guest) -> Result<usize, String> {
        let Some(p) = self.party.as_mut().filter(|p| p.code == g.code) else { return Err("La fête est terminée.".into()) };
        if self.current.iter().chain(&self.queue).any(|i| i.url == g.url) {
            return Err("Cette musique est déjà dans la liste.".into());
        }
        if self.queue.iter().filter(|i| i.from == Some(g.from)).count() >= PER_GUEST {
            return Err(format!("Tu as déjà {PER_GUEST} musiques en attente. Laisse passer les autres !"));
        }
        if self.queue.len() >= MAX_QUEUE {
            return Err("La liste est pleine. Réessaie plus tard.".into());
        }
        p.active = Instant::now();
        let mut item = self.item(g.url, g.title);
        (item.by, item.from) = (Some(g.name), Some(g.from));
        self.enqueue(item);
        Ok(self.queue.len())
    }

    fn begin(&mut self, item: Item) {
        self.reset();
        self.error = None;
        self.current = Some(item);
        self.resolve(false);
    }

    fn resolve(&mut self, js: bool) {
        let Some(url) = self.current.as_ref().map(|c| c.url.clone()) else { return };
        self.playback = Playback::Loading;
        self.resolve_gen += 1;
        if let Some(file)=self.current.as_ref().and_then(|i|i.local.as_ref()){
            self.media=Some(file.media());
            self.load();
            return
        }
        let (g, cfg, tx) = (self.resolve_gen, self.cfg.clone(), self.tx.clone());
        self.resolving = Some(tokio::spawn(async move {
            let r = resolver::resolve(&cfg, &url, js).await;
            let _ = tx.send(Msg::Resolved(g, r));
        }));
    }

    /// YouTube délivre parfois un lien qu'il refuse ensuite, et tous finissent par expirer.
    /// On en redemande un et on reprend au même endroit, trois fois au plus sans avancer.
    fn renew(&mut self) -> bool {
        if self.current.as_ref().is_some_and(|i|i.local.is_some()){return false}
        let youtube = self.media.as_ref().is_some_and(|m| self.proxy.owns(&m.video.url));
        if !youtube && self.position < 1.0 {
            return false;
        }
        if self.position > self.renewed_at + 5.0 {
            self.renewals = 0;
        }
        if self.renewals >= 3 {
            return false;
        }
        self.renewals += 1;
        self.renewed_at = self.position;
        eprintln!("lien refusé à {:.0} s, renouvellement {}", self.position, self.renewals);
        (self.media, self.loaded) = (None, false);
        // Le mode complet est plus lent mais plus sûr : on le garde pour la suite.
        self.resolve(self.renewals >= 2);
        true
    }

    /// Oublie la lecture en cours, sans toucher à la file.
    fn reset(&mut self) {
        if self.phone.take().is_some(){self.sound.flush();}
        if let Some(t)=self.art_task.take(){t.abort();}
        self.cover=None;
        if let Some(t) = self.resolving.take() {
            t.abort();
        }
        self.resolve_gen += 1;
        if let Some(p) = self.player.as_ref().filter(|_| self.media.is_some()) {
            p.stop();
            self.sound.flush();
        }
        self.sound.music.store(false,std::sync::atomic::Ordering::Relaxed);
        (self.current, self.media, self.loaded) = (None, None, false);
        (self.position, self.duration) = (0.0, None);
        (self.renewals, self.renewed_at) = (0, 0.0);
        self.playback = Playback::Idle;
    }

    /// Passe à l'élément suivant. Garde l'erreur affichée si une vidéo a échoué.
    fn advance(&mut self) {
        let error = self.error.take();
        self.reset();
        if let Some(next) = self.queue.pop_front() {
            self.begin(next);
        }
        self.error = error;
    }

    fn load(&mut self) {
        if let (Some(p), Some(m)) = (&self.player, &self.media) {
            self.sound.music.store(m.artist.is_some(),std::sync::atomic::Ordering::Relaxed);
            p.load(m, self.position);
            if m.artist.is_some() && self.art_task.is_none() && let Some(item)=&self.current {
                let (cfg,tx,id,url)=(self.cfg.clone(),self.tx.clone(),item.id,item.url.clone());
                let local=item.local.as_ref().map(|_|m.video.url.clone());
                self.art_task=Some(tokio::spawn(async move{
                    if let Some(image)=crate::cover::load(&cfg,&url,local.as_deref()).await{
                        let _=tx.send(Msg::Cover(id,Arc::new(image)));
                    }
                }));
            }
        }
    }

    fn on_player(&mut self, e: Event) {
        match e {
            Event::Dimensions(w,h) if w>0 && h>0 =>{
                self.dimensions=(w,h);
                self.art_visible=false;
            }
            Event::Loaded if self.media.is_some() => {
                self.loaded = true;
                self.playback = Playback::Playing;
            }
            Event::Eof if self.loaded => {
                // Une coupure du réseau ressemble à une fin de fichier.
                if self.duration.is_some_and(|d| self.position < d - 15.0) && self.renew() {
                    return;
                }
                self.error = None;
                self.advance();
            }
            Event::Failed(why) if self.media.is_some() => {
                eprintln!("mpv : {why}");
                if self.renew() {
                    return;
                }
                self.error = Some("La vidéo n'a pas pu être lue.".into());
                self.advance();
            }
            Event::Position(p) if self.loaded => self.position = p.max(0.0),
            Event::Duration(d) if self.loaded => self.duration = Some(d),
            Event::Paused(p) if self.loaded => self.playback = if p { Playback::Paused } else { Playback::Playing },
            Event::Exited => {
                eprintln!("mpv s'est arrêté");
                self.player = None;
                self.loaded = false;
                self.retry_at = Some(Instant::now() + Duration::from_secs(1));
                if self.media.is_some() {
                    if self.player_since.elapsed() < Duration::from_secs(10) {
                        self.error = Some("Le lecteur s'est arrêté pendant cette vidéo.".into());
                        self.advance();
                    } else {
                        self.playback = Playback::Loading;
                    }
                }
            }
            _ => {}
        }
    }

    async fn spawn_player(&mut self) {
        self.retry_at = None;
        self.player_gen += 1;
        let (g, tx) = (self.player_gen, self.tx.clone());
        if self.cfg.video_output == "drm" {
            self.screen = display::detect(Path::new(DRM));
            let _ = display::blank(false);
            display::backlight(self.screen.as_ref().is_none_or(Screen::is_internal));
        }
        let on_event = move |e| drop(tx.send(Msg::Mpv(g, e)));
        match Player::spawn(&self.cfg, self.screen.as_ref(), self.volume, on_event).await {
            Ok(p) => {
                if self.away {
                    p.away(true);
                }
                self.art_visible=false;
                self.player = Some(p);
                self.player_since = Instant::now();
                (self.drawn, self.corner) = (None, None);
                self.load();
            }
            Err(e) => {
                eprintln!("{e:#}");
                self.retry_at = Some(Instant::now() + Duration::from_secs(5));
            }
        }
    }

    async fn stop_player(&mut self) {
        self.player_gen += 1;
        self.loaded = false;
        self.retry_at = None;
        if let Some(p) = self.player.take() {
            p.quit().await;
        }
    }

    async fn wake(&mut self) {
        self.power.touch(Instant::now());
        self.deep = false;
        if self.cast.is_some() {
            return;
        }
        if self.power.light || (self.player.is_none() && self.retry_at.is_none()) {
            self.power.light = false;
            self.spawn_player().await;
        }
    }

    /// Remplace la lecture en cours par l'écran du PC. mpv doit d'abord rendre l'écran.
    async fn start_cast(&mut self, p: Params) -> Result<(u16, [u8; 32]), String> {
        self.end_cast().await;
        if self.party.is_none() {
            self.queue.clear();
        }
        self.reset();
        (self.error, self.code) = (None, None);
        self.stop_player().await;
        self.power.light = false;
        self.deep = false;
        self.power.touch(Instant::now());
        let drm = self.cfg.video_output == "drm";
        if drm {
            self.screen = display::detect(Path::new(DRM));
            let _ = display::blank(false);
            display::backlight(self.screen.as_ref().is_none_or(Screen::is_internal));
        }
        self.cast_gen += 1;
        let (g, tx) = (self.cast_gen, self.tx.clone());
        let connector = if drm { Some(self.screen.as_ref().ok_or("Aucun écran n'est branché.")?.connector.clone()) } else { None };
        let hdmi = self.screen.as_ref().is_some_and(Screen::carries_audio);
        let name = if p.device.trim().is_empty() { "un PC".into() } else { p.device.chars().filter(|c| !c.is_control()).take(60).collect() };
        let started = tokio::task::block_in_place(|| {
            Session::start(&self.cfg, &p, connector.as_deref(), hdmi, self.volume, self.sound.clone(), move |why| drop(tx.send(Msg::CastEnded(g, why))))
        });
        let s = started.map_err(|e| {
            eprintln!("diffusion impossible : {e:#}");
            "Le récepteur n'a pas pu ouvrir l'écran.".to_string()
        })?;
        let access = (s.port, s.key);
        self.cast = Some((s, name));
        self.playback = Playback::Casting;
        Ok(access)
    }

    async fn end_cast(&mut self) {
        if let Some(c) = self.cast.take() {
            tokio::task::block_in_place(|| drop(c));
            self.playback = Playback::Idle;
        }
    }

    async fn light(&mut self) {
        self.end_cast().await;
        self.queue.clear();
        self.party = None;
        self.reset();
        self.error = None;
        self.code = None;
        self.stop_player().await;
        self.power.light = true;
        self.save_volume();
        if self.cfg.video_output == "drm" {
            if let Err(e) = display::blank(true) {
                eprintln!("extinction de l'écran impossible : {e}");
            }
            display::backlight(false);
        }
    }

    fn save_volume(&self) {
        let _ = std::fs::write(self.cfg.state_dir.join("volume"), self.volume.to_string());
    }

    async fn suspend(&mut self) {
        self.deep = true;
        self.publish();
        // Laisse le temps au dernier état d'atteindre les téléphones.
        tokio::time::sleep(Duration::from_millis(500)).await;
        // Un refus ne doit pas être retenté deux fois par seconde.
        self.power.touch(Instant::now());
        match tokio::process::Command::new("systemctl").arg("suspend").status().await {
            Ok(s) if s.success() => {}
            other => {
                eprintln!("mise en veille refusée : {other:?}");
                self.deep = false;
            }
        }
    }

    async fn tick(&mut self, n: u64) {
        let now = Instant::now();
        // L'horloge monotone s'arrête pendant la veille : un écart signale un réveil.
        let wall = self.clocks.1.elapsed().unwrap_or_default();
        let slept = wall > self.clocks.0.elapsed() + Duration::from_secs(5);
        self.clocks = (now, SystemTime::now());
        if slept && self.power.light {
            self.wake().await;
        }

        if self.code.as_ref().is_some_and(|(_, t)| now >= *t) {
            self.code = None;
        }
        if self.volume_until.is_some_and(|t| now >= t) {
            self.volume_until = None;
            if let Some(p) = &self.player {
                p.overlay(2, None);
            }
        }
        if self.retry_at.is_some_and(|t| now >= t) {
            self.spawn_player().await;
        }
        if n.is_multiple_of(2) && self.playback == Playback::Playing && let Some(p) = &self.player {
            p.poll_position();
        }
        if n.is_multiple_of(4) && self.cfg.video_output == "drm" && self.player.is_some() {
            let seen = display::detect(Path::new(DRM));
            if seen.as_ref().map(|s| &s.connector) != self.screen.as_ref().map(|s| &s.connector) {
                eprintln!("changement d'écran : {seen:?}");
                if self.media.is_some() {
                    self.playback = Playback::Loading;
                }
                self.stop_player().await;
                self.spawn_player().await;
            }
        }

        if n.is_multiple_of(10) && self.party.is_some() {
            self.address = party::address();
        }
        if let Some(p)=&mut self.party && p.new_year.as_ref().is_some_and(|c|c.remaining()<=-30){p.new_year=None;}
        let activity = match self.playback {
            _ if self.party.as_ref().is_some_and(|p|p.new_year.is_some()) => Activity::Busy,
            Playback::Idle if self.party.as_ref().is_some_and(Party::keeps_awake) => Activity::Busy,
            Playback::Idle if self.code.is_none() => Activity::Idle,
            Playback::Paused => Activity::Paused,
            _ => Activity::Busy,
        };
        let deep_ok = self.cfg.deep_sleep
            && self.ethernet.as_deref().is_some_and(|i| power::wol_ready(Path::new(NET), i));
        match self.power.tick(now, activity, deep_ok) {
            Some(Action::Light) => self.light().await,
            Some(Action::Deep) => self.suspend().await,
            None => {}
        }
    }

    fn draw(&mut self, frame:bool) {
        let Some(p) = &self.player else { return };
        let url = self.guest_url();
        let party = self.party.as_ref().filter(|p| p.show);
        let countdown=self.party.as_ref().and_then(|p|p.new_year.as_ref());
        let left=countdown.map(|c|c.remaining()).unwrap_or(i64::MAX);
        let finale=(-29..=10).contains(&left);
        let art=(self.phone.is_some() || self.loaded && self.media.as_ref().is_some_and(|m|m.artist.is_some())) && self.cover.is_some() && !finale && self.code.is_none();
        if art!=self.art_visible{
            p.art(self.cover.as_ref().filter(|_|art).map(|c|c.raw.as_path()),self.dimensions);
            self.art_visible=art;
        }
        let mut ass = if let Some((code, _)) = &self.code {
            display::pairing(code)
        } else if finale {String::new()}
        else if let Some(phone)=&self.phone{
            let artist=if phone.tags.artist.is_empty(){"En direct du téléphone"}else{&phone.tags.artist};
            let bands=self.sound.spectrum.lock().unwrap().read(self.sound.now());
            crate::scene::song(self.current.as_ref().and_then(|i|i.title.as_deref()).unwrap_or(&phone.name),artist,self.position,self.duration,phone.tags.paused,bands,party.is_some(),art)
        }
        else if self.loaded {
            if let Some(artist)=self.media.as_ref().and_then(|m|m.artist.as_deref()){
                let bands=self.sound.spectrum.lock().unwrap().read(self.sound.now());
                crate::scene::song(self.current.as_ref().and_then(|c|c.title.as_deref()).unwrap_or("Musique"),artist,self.position,self.duration,self.playback==Playback::Paused,bands,party.is_some(),art)
            }else{String::new()}
        } else {
            let line = match (&self.current, &self.error) {
                (Some(c), _) => format!("Chargement : {}", c.title.as_deref().unwrap_or(&c.url)),
                (None, Some(e)) => e.clone(),
                (None, None) if party.is_some() => "Scanne, colle ton lien YouTube, et ta musique passe ici.".into(),
                (None, None) => "Prêt. Partage une vidéo depuis ton téléphone.".into(),
            };
            if party.is_some() { party::home(url.as_deref(), self.wifi.as_ref(), &line) } else { display::home(&self.cfg.name, &line, display::clock()) }
        };
        if self.code.is_none() && let Some(c)=countdown {
            ass.push('\n');
            ass.push_str(&c.frame(left,(self.sound.now()%100_000_000) as f32/1e6));
        }
        if self.drawn.as_ref() != Some(&ass) {
            p.overlay(1, (!ass.is_empty()).then_some(&ass));
            self.drawn = Some(ass);
        }
        // Les QR ne changent pas au rythme de la musique.
        if frame && !finale {return}
        let corner = if !finale && party.is_some() && (self.loaded || self.phone.is_some()) && self.code.is_none() { party::corner(url.as_deref(), self.wifi.as_ref()) } else { String::new() };
        if self.corner.as_deref().unwrap_or_default() != corner {
            p.overlay(3, (!corner.is_empty()).then_some(&corner));
            self.corner = Some(corner);
        }
    }

    fn guest_url(&self) -> Option<String> {
        Some(format!("http://{}:{}/fete/{}", self.address?, self.cfg.port, self.party.as_ref()?.code))
    }

    fn publish(&self) {
        let s = State {
            power: if self.deep { "deep" } else if self.power.light { "light" } else { "active" },
            playback: self.playback,
            cover_id:self.cover.as_ref().and_then(|_|self.current.as_ref().map(|c|c.id)),
            cover:self.cover.clone(),
            artist:self.phone.as_ref().map(|p|p.tags.artist.clone()).filter(|s|!s.is_empty()).or_else(||self.media.as_ref().and_then(|m|m.artist.clone())),
            title: match &self.cast {
                Some((_, name)) => Some(format!("Écran de {name}")),
                None => self.current.as_ref().and_then(|c| c.title.clone()),
            },
            url: self.current.as_ref().map(|c| c.url.clone()),
            position: self.position.floor(),
            duration: self.duration,
            live: self.phone.is_some() || self.media.as_ref().is_some_and(|m| m.live),
            volume: self.volume,
            queue: self.queue.iter().cloned().collect(),
            error: self.error.clone(),
            sound: self.sound.names(),
            party: self.party.as_ref().map(|p| party::Shown { code: p.code.clone(), url: self.guest_url(), qr: p.show,new_year:p.new_year.clone() }),
            wifi: self.wifi.as_ref().map(|w| w.ssid.clone()),
        };
        self.out.send_if_modified(|old| {
            let changed = *old != s;
            if changed {
                *old = s;
            }
            changed
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_match_the_protocol() {
        let p = |s: &str| serde_json::from_str::<Command>(s);
        assert_eq!(p(r#"{"cmd":"toggle"}"#).unwrap(), Command::Toggle);
        assert_eq!(p(r#"{"cmd":"seek_by","value":-10}"#).unwrap(), Command::SeekBy(-10.0));
        assert_eq!(p(r#"{"cmd":"volume","value":55}"#).unwrap(), Command::Volume(55));
        assert!(p(r#"{"cmd":"volume","value":-1}"#).is_err());
        assert!(p(r#"{"cmd":"rm"}"#).is_err());
        assert_eq!(p(r#"{"cmd":"move","value":{"id":3,"to":0}}"#).unwrap(), Command::Move { id: 3, to: 0 });
        assert_eq!(p(r#"{"cmd":"party_qr","value":false}"#).unwrap(), Command::PartyQr(false));
    }
}
