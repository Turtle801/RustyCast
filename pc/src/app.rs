//! La fenêtre : mêmes étapes, mêmes mots et mêmes couleurs que l'appli Android.
use crate::capture::{Monitor, monitors};
use crate::find::{Found, Network};
use crate::net::{Refused, request};
use crate::settings::{Receiver, Settings, dir};
use crate::speaker::Speaker;
use crate::stream::{Quality, Session};
use crate::{server, shell};
use eframe::egui::{self, Align, Color32, CornerRadius, FontFamily, FontId, Layout, Margin, RichText, Sense, Stroke, vec2};
use serde_json::{Value, json};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering::Relaxed};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

const INK: Color32 = Color32::from_rgb(0x12, 0x14, 0x1A);
const PANEL: Color32 = Color32::from_rgb(0x1C, 0x1F, 0x27);
const RAISED: Color32 = Color32::from_rgb(0x2A, 0x2E, 0x39);
const PAPER: Color32 = Color32::from_rgb(0xF7, 0xF6, 0xF2);
const MIST: Color32 = Color32::from_rgb(0xA9, 0xB0, 0xBD);
const AMBER: Color32 = Color32::from_rgb(0xFF, 0xC8, 0x5C);

enum Done {
    CodeAsked(Found),
    Paired(Receiver),
    Started(Box<Session>, Receiver),
    Located(Receiver),
    Failed { message: String, unpaired: bool },
}

pub struct App {
    dir: PathBuf,
    settings: Settings,
    network: Option<Network>,
    phone_code: Option<server::Code>,
    server_error: Option<String>,
    screens: Vec<Monitor>,
    screens_at: Instant,
    pairing: Option<Found>,
    code: String,
    address: String,
    busy: bool,
    session: Option<Session>,
    /// Le son du récepteur doit sortir ici. Jamais retenu d'une fois sur l'autre.
    sound_here: bool,
    /// Sorties de Windows, relues chaque seconde.
    outputs: (Option<Instant>, crate::audio::Outputs),
    speaker: Option<Speaker>,
    sound_delay: Arc<AtomicI32>,
    message: Option<(String, Instant)>,
    autostart: bool,
    quit: bool,
    hide_first: bool,
    tx: mpsc::Sender<Done>,
    rx: mpsc::Receiver<Done>,
    quit_rx: mpsc::Receiver<()>,
    _tray: Option<TrayIcon>,
}

fn device_name() -> String {
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "PC".into())
}

fn style(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut add = |name: &str, file: &str, family: FontFamily| {
        if let Ok(d) = std::fs::read(format!("C:\\Windows\\Fonts\\{file}")) {
            fonts.font_data.insert(name.into(), egui::FontData::from_owned(d).into());
            fonts.families.entry(family).or_default().insert(0, name.into());
        }
    };
    add("segoe", "segoeui.ttf", FontFamily::Proportional);
    add("segoe-gras", "seguisb.ttf", FontFamily::Name("gras".into()));
    let rest = fonts.families[&FontFamily::Proportional].clone();
    fonts.families.entry(FontFamily::Name("gras".into())).or_default().extend(rest);
    ctx.set_fonts(fonts);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(16.0, 10.0);
        s.text_styles.insert(egui::TextStyle::Body, FontId::proportional(15.0));
        s.text_styles.insert(egui::TextStyle::Button, FontId::proportional(15.0));
        let v = &mut s.visuals;
        v.panel_fill = INK;
        v.window_fill = PANEL;
        v.extreme_bg_color = PANEL;
        v.override_text_color = Some(PAPER);
        v.hyperlink_color = AMBER;
        v.selection.bg_fill = AMBER.gamma_multiply(0.35);
        v.selection.stroke = Stroke::new(1.5, AMBER);
        for w in [&mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
            w.corner_radius = CornerRadius::same(12);
            w.weak_bg_fill = RAISED;
            w.bg_fill = RAISED;
        }
        v.widgets.inactive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(0x56, 0x5D, 0x6C));
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x36, 0x3B, 0x48);
    });
}

fn title(ui: &mut egui::Ui, text: &str) {
    ui.label(RichText::new(text).font(FontId::new(26.0, FontFamily::Name("gras".into()))));
}
fn note(ui: &mut egui::Ui, text: impl Into<String>) {
    ui.label(RichText::new(text).size(14.0).color(MIST));
}
fn big_button(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    let b = egui::Button::new(RichText::new(text).font(FontId::new(17.0, FontFamily::Name("gras".into()))).color(INK))
        .fill(AMBER).corner_radius(16).min_size(vec2(ui.available_width(), 54.0));
    ui.vertical_centered_justified(|ui| ui.add_enabled(enabled, b).clicked()).inner
}
/// Ligne pleine largeur, cliquable, avec un contour quand elle est choisie.
fn choice(ui: &mut egui::Ui, text: &str, detail: &str, chosen: bool, enabled: bool) -> bool {
    let r = ui.add_enabled_ui(enabled, |ui| {
        let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), 58.0), Sense::click());
        let fill = if r.hovered() { RAISED } else { PANEL };
        let line = if chosen { Stroke::new(2.0, AMBER) } else if r.has_focus() { Stroke::new(2.0, PAPER) } else { Stroke::NONE };
        ui.painter().rect(rect, CornerRadius::same(14), fill, line, egui::StrokeKind::Inside);
        let p = ui.painter();
        p.text(rect.left_center() + vec2(18.0, -10.0), egui::Align2::LEFT_CENTER, text, FontId::proportional(16.0), PAPER);
        p.text(rect.left_center() + vec2(18.0, 11.0), egui::Align2::LEFT_CENTER, detail, FontId::proportional(13.0), MIST);
        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, chosen, format!("{text}, {detail}")));
        r
    });
    r.inner.clicked()
}

/// La box a pu lui donner une autre adresse : on suit sa MAC, avant d'envoyer le moindre jeton.
fn locate(r: &mut Receiver, seen: &[Found]) {
    if r.mac.is_none() || seen.iter().any(|f| f.host == r.host) {
        return;
    }
    let same = |f: &&Found| request(SocketAddrV4::new(f.host, f.port), "GET", "/api/info", None, None).is_ok_and(|i| i["mac"].as_str() == r.mac.as_deref());
    if let Some(f) = seen.iter().find(same) {
        (r.host, r.port) = (f.host, f.port);
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext, hidden: bool) -> Self {
        style(&cc.egui_ctx);
        let dir = dir();
        let settings = Settings::load(&dir);
        let ctx = cc.egui_ctx.clone();
        let network = if cfg!(feature="apercu"){None}else{Network::start(move || ctx.request_repaint()).inspect_err(|e| eprintln!("recherche réseau : {e:#}")).ok()};
        let ctx = cc.egui_ctx.clone();
        let served = server::start(&dir, &settings.id, &device_name(), if cfg!(feature="apercu"){0}else{server::PORT}, move || {
            // Le code doit se voir même si la fenêtre était rangée près de l'horloge.
            shell::show();
            ctx.request_repaint();
        });
        let (phone_code, server_error) = match served {
            Ok((code, port)) => {
                let announced = network.as_ref().map(|n| n.announce(&settings.id, port));
                if let Some(Err(e)) = announced {
                    eprintln!("annonce réseau : {e:#}");
                }
                (Some(code), None)
            }
            Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(|io|io.kind()==std::io::ErrorKind::AddrInUse) =>
                (None, Some("Mises à jour Android indisponibles. Le port 8790 est occupé. Quitte l’ancien client après ta diffusion puis relance RustyCast.".into())),
            Err(e) => (None, Some(format!("Mises à jour du téléphone indisponibles : {e}"))),
        };
        let (tx, rx) = mpsc::channel();
        let (quit_tx, quit_rx) = mpsc::channel();
        let tray = tray(&cc.egui_ctx, quit_tx).inspect_err(|e| eprintln!("zone de notification : {e:#}")).ok();
        let sound_delay = Arc::new(AtomicI32::new(settings.sound_delay));
        Self {
            sound_here: false, outputs: Default::default(), speaker: None, sound_delay,
            dir, settings, network, phone_code, server_error, screens: monitors(), screens_at: Instant::now(), pairing: None, code: String::new(),
            address: String::new(), busy: false, session: None, message: None, autostart: shell::starts_with_windows(), quit: false,
            hide_first: hidden, tx, rx, quit_rx, _tray: tray,
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.message = Some((text.into(), Instant::now()));
    }

    /// Travail réseau hors de la fenêtre, pour qu'elle ne se fige jamais.
    fn work(&mut self, ctx: &egui::Context, job: impl FnOnce() -> anyhow::Result<Done> + Send + 'static) {
        self.busy = true;
        self.message = None;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let done = job().unwrap_or_else(|e| Done::Failed { unpaired: e.downcast_ref::<Refused>().is_some_and(|r| r.status == 401), message: format!("{e:#}") });
            let _ = tx.send(done);
            ctx.request_repaint();
        });
    }

    fn ask_code(&mut self, ctx: &egui::Context, to: Found) {
        self.work(ctx, move || {
            let at = SocketAddrV4::new(to.host, to.port);
            let info = request(at, "GET", "/api/info", None, None)?;
            request(at, "POST", "/api/pair/start", None, None)?;
            Ok(Done::CodeAsked(Found { name: info["name"].as_str().map_or(to.name, String::from), ..to }))
        });
    }

    fn send_code(&mut self, ctx: &egui::Context) {
        let Some(to) = self.pairing.clone() else { return };
        let code = std::mem::take(&mut self.code);
        self.work(ctx, move || {
            let r = request(SocketAddrV4::new(to.host, to.port), "POST", "/api/pair/finish", None, Some(&json!({"code":code,"device":device_name()})))?;
            let Value::String(token) = &r["token"] else { anyhow::bail!("Réponse illisible du récepteur.") };
            let mac = request(SocketAddrV4::new(to.host, to.port), "GET", "/api/info", None, None)?["mac"].as_str().map(String::from);
            Ok(Done::Paired(Receiver { name: to.name, host: to.host, port: to.port, token: token.clone(), mac }))
        });
    }

    fn start(&mut self, ctx: &egui::Context) {
        let (Some(mut r), Some(m)) = (self.settings.receiver.clone(), self.chosen_screen()) else { return };
        let seen = self.network.as_ref().map(Network::receivers).unwrap_or_default();
        let format = self.settings.quality.format();
        // Avec la sortie réservée au projecteur, c'est Windows qui décide où va le son.
        let with_sound = !self.sound_here || self.outputs.1.cast.is_some();
        // Sinon la diffusion capterait le son que ce PC reçoit.
        self.speaker = None;
        self.work(ctx, move || {
            locate(&mut r, &seen);
            let s = Session::start(SocketAddrV4::new(r.host, r.port), &r.token, &device_name(), &m, with_sound, format)?;
            Ok(Done::Started(Box::new(s), r))
        });
    }

    fn chosen_screen(&self) -> Option<Monitor> {
        self.screens.iter().find(|s| s.id == self.settings.screen).or_else(|| self.screens.iter().find(|s| s.main)).or(self.screens.first()).cloned()
    }

    fn receive(&mut self) {
        while let Ok(d) = self.rx.try_recv() {
            self.busy = false;
            match d {
                Done::CodeAsked(f) => self.pairing = Some(f),
                Done::Paired(r) => {
                    self.pairing = None;
                    self.settings.receiver = Some(r);
                    self.settings.save(&self.dir);
                }
                Done::Located(r) => {
                    self.speaker = Some(Speaker::start(SocketAddrV4::new(r.host, r.port), r.token.clone(), device_name(), self.sound_delay.clone()));
                }
                Done::Started(s, r) => {
                    self.session = Some(*s);
                    if self.settings.receiver.as_ref() != Some(&r) {
                        self.settings.receiver = Some(r);
                        self.settings.save(&self.dir);
                    }
                }
                Done::Failed { message, unpaired } => {
                    if unpaired {
                        self.settings.receiver = None;
                        self.settings.save(&self.dir);
                        self.say("Ce PC n'est plus associé au récepteur. Associe-le de nouveau.");
                    } else {
                        self.say(message);
                    }
                }
            }
        }
        if let Some(why) = self.speaker.as_ref().and_then(Speaker::ended) {
            (self.speaker, self.sound_here) = (None, false);
            self.say(why);
        }
        if let Some(why) = self.session.as_ref().and_then(Session::ended) {
            self.session = None;
            self.say(why.unwrap_or_else(|| "Diffusion terminée.".into()));
        }
    }

    // --- Écrans ---

    fn find_screen(&mut self, ui: &mut egui::Ui) {
        title(ui, "Choisis ton récepteur");
        note(ui, "Ce PC doit être sur le même réseau que lui.");
        ui.add_space(12.0);
        let found = self.network.as_ref().map(Network::receivers).unwrap_or_default();
        for f in &found {
            if choice(ui, &f.name, &f.host.to_string(), false, !self.busy) {
                self.ask_code(ui.ctx(), f.clone());
            }
        }
        if found.is_empty() {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(18.0).color(AMBER));
                note(ui, "Recherche en cours…");
            });
        }
        ui.add_space(20.0);
        note(ui, "Ou saisis son adresse IP");
        ui.add(egui::TextEdit::singleline(&mut self.address).desired_width(f32::INFINITY).margin(Margin::same(12)));
        let to = self.address.trim().parse::<Ipv4Addr>().ok().filter(|a| crate::net::is_local((*a).into()));
        ui.add_space(4.0);
        if big_button(ui, "Se connecter", to.is_some() && !self.busy) && let Some(host) = to {
            self.ask_code(ui.ctx(), Found { name: host.to_string(), host, port: 8787 });
        }
    }

    fn code_screen(&mut self, ui: &mut egui::Ui, name: &str) {
        title(ui, "Saisis le code affiché");
        note(ui, format!("Il apparaît sur l'écran relié à {name}, pendant 2 minutes."));
        ui.add_space(12.0);
        let edit = egui::TextEdit::singleline(&mut self.code).desired_width(f32::INFINITY).font(FontId::proportional(32.0)).align(egui::Align2::CENTER_CENTER).margin(Margin::same(14));
        let r = ui.add_enabled(!self.busy, edit);
        if self.code.is_empty() {
            r.request_focus();
        }
        self.code.retain(|c| c.is_ascii_digit());
        self.code.truncate(6);
        ui.add_space(8.0);
        let ready = self.code.len() == 6 && !self.busy;
        if big_button(ui, "Associer", ready) || (r.changed() && ready) {
            self.send_code(ui.ctx());
        }
        if ui.add(egui::Button::new("Annuler").fill(INK).min_size(vec2(ui.available_width(), 44.0))).clicked() {
            self.pairing = None;
            self.code.clear();
        }
    }

    fn cast_screen(&mut self, ui: &mut egui::Ui, name: &str) {
        ui.horizontal(|ui| {
            title(ui, name);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.menu_button("Options", |ui| {
                    if ui.button("Oublier ce récepteur").clicked() {
                        (self.speaker, self.sound_here) = (None, false);
                        self.session = None;
                        self.settings.receiver = None;
                        self.settings.save(&self.dir);
                        ui.close();
                    }
                });
            });
        });
        let live = self.session.is_some();
        note(ui, if live { "Diffusion en cours" } else if self.speaker.is_some() { "Le son du récepteur sort sur ce PC" } else { "Associé" });
        ui.add_space(12.0);

        note(ui, "Écran à diffuser");
        let current = self.chosen_screen().map(|s| s.id);
        let mut picked = None;
        for (i, s) in self.screens.iter().enumerate() {
            if choice(ui, &format!("Écran {}", i + 1), &s.label, current.as_ref() == Some(&s.id), !live && !self.busy) {
                picked = Some(s.id.clone());
            }
        }
        ui.add_space(8.0);
        let ((_,height),fps,_)=self.settings.quality.format();
        let (mut hd,mut fast)=(height==1080,fps==60);
        ui.add_enabled_ui(!live && !self.busy,|ui|{
            ui.spacing_mut().interact_size.y=36.;
            ui.columns(2, |cols| {
                let ui=&mut cols[0];
                note(ui,"Résolution");
                egui::ComboBox::from_id_salt("resolution").width(ui.available_width())
                    .selected_text(if hd{"1080p"}else{"720p"}).show_ui(ui,|ui|{
                    for (full,label) in [(true,"1080p"),(false,"720p")]{
                        ui.selectable_value(&mut hd,full,label).on_hover_text(Quality::select(full,fast).tip());
                    }
                }).response.on_hover_text("1080p pour les détails, 720p pour alléger la connexion.");
                let ui=&mut cols[1];
                note(ui,"Fréquence");
                egui::ComboBox::from_id_salt("fps").width(ui.available_width())
                    .selected_text(if fast{"60 i/s"}else{"30 i/s"}).show_ui(ui,|ui|{
                    for (smooth,label) in [(true,"60 i/s"),(false,"30 i/s")]{
                        ui.selectable_value(&mut fast,smooth,label).on_hover_text(Quality::select(hd,smooth).tip());
                    }
                }).response.on_hover_text("60 i/s pour les mouvements, 30 i/s pour la stabilité.");
            });
        });
        let quality=Quality::select(hd,fast);
        ui.add_space(6.);
        note(ui,quality.tip());
        if picked.is_some() || quality != self.settings.quality {
            self.settings.quality = quality;
            if let Some(p) = picked {
                self.settings.screen = p;
            }
            self.settings.save(&self.dir);
        }
        ui.add_space(12.0);
        if big_button(ui, if self.busy { "Connexion…" } else if live { "Arrêter la diffusion" } else { "Diffuser cet écran" }, !self.busy) {
            if live {
                self.session = None;
            } else {
                self.start(ui.ctx());
            }
        }
        if self.outputs.0.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) {
            self.outputs = (Some(Instant::now()), crate::audio::outputs().unwrap_or_default());
        }
        if self.outputs.1.cast.is_some() {
            self.windows_output(ui, live);
        } else {
            note(ui, "Son du PC copié depuis la sortie par défaut.");
            if ui.button("Configurer RustyCast Output Audio").clicked() {
                let _ = std::process::Command::new("explorer.exe").arg("ms-settings:sound").spawn();
            }
            note(ui, "Avec VB-CABLE, renomme « CABLE Input » en « RustyCast Output Audio ».");
            if ui.link("Obtenir VB-CABLE sur le site officiel").clicked() {
                let _ = std::process::Command::new("explorer.exe").arg("https://vb-audio.com/Cable/").spawn();
            }
        }
        if !live || self.outputs.1.cast.is_none() {
            self.sound_choice(ui, live);
        }
        if let Some(s) = &self.session {
            let s = s.stats();
            let lag = s.latency_ms.map_or("mesure en cours".into(), |l| format!("{l:.0} ms de retard"));
            note(ui, format!("{lag}   ·   {:.0} i/s   ·   {:.1} Mbit/s", s.fps, s.mbps));
            ui.ctx().request_repaint_after(Duration::from_millis(500));
        }
    }

    /// Le son du PC pendant la diffusion : il va là où Windows l'envoie.
    fn windows_output(&mut self, ui: &mut egui::Ui, live: bool) {
        let o = &self.outputs.1;
        ui.add_space(8.0);
        note(ui, crate::audio::OUTPUT);
        ui.label(if o.to_cast { "Sur le projecteur".into() } else { format!("Sur ce PC : {}", o.current) });
        if o.to_cast && !live {
            note(ui, "Aucun son tant que la diffusion n'est pas lancée.");
        } else if !o.to_cast {
            note(ui, format!("Pour l'envoyer au projecteur, choisis « {} » dans Windows.", o.cast.as_deref().unwrap_or_default()));
        }
        if o.cast.as_deref().is_some_and(|s|s.starts_with("CABLE Input")){
            if ui.button("Copier le nom « RustyCast Output Audio »").on_hover_text("Renomme CABLE Input dans les réglages Son de Windows.").clicked(){
                ui.ctx().copy_text(crate::audio::OUTPUT.to_owned());
            }
        }
        if ui.button("Choisir la sortie dans Windows").clicked() {
            let _ = std::process::Command::new("explorer.exe").arg("ms-settings:sound").spawn();
        }
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    fn sound_choice(&mut self, ui: &mut egui::Ui, live: bool) {
        ui.add_space(8.0);
        note(ui, if self.outputs.1.cast.is_some() { "Son des vidéos lancées depuis le téléphone" } else { "Son" });
        let before = self.sound_here;
        let free = !live && !self.busy;
        if choice(ui, "Sur le projecteur", "Avec l'image", !before, free) {
            self.sound_here = false;
        }
        if choice(ui, "Sur ce PC", "Pour une enceinte Bluetooth reliée à ce PC", before, free) {
            self.sound_here = true;
        }
        if !self.sound_here {
            self.speaker = None;
        } else {
            if self.speaker.is_none() && free && let Some(mut r) = self.settings.receiver.clone() {
                let seen = self.network.as_ref().map(Network::receivers).unwrap_or_default();
                self.work(ui.ctx(), move || {
                    locate(&mut r, &seen);
                    Ok(Done::Located(r))
                });
            }
            if self.outputs.1.to_cast {
                note(ui, "Windows envoie le son au projecteur : choisis une autre sortie pour l'entendre ici.");
            }
            if !live {
                let mut ms = self.settings.sound_delay;
                note(ui, "Son en retard sur l'image ? Glisse vers la gauche.");
                ui.spacing_mut().slider_width = (ui.available_width() - 90.0).max(120.0);
                let r = ui.add(egui::Slider::new(&mut ms, -500..=500).step_by(10.0).suffix(" ms"));
                self.sound_delay.store(ms, Relaxed);
                self.settings.sound_delay = ms;
                if r.drag_stopped() || r.lost_focus() {
                    self.settings.save(&self.dir);
                }
            }
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
    }

    fn footer(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.add_space(4.0);
        let code = self.phone_code.as_ref().and_then(|c| c.lock().unwrap().clone()).filter(|c| c.1 > Instant::now());
        if let Some((code, until)) = code {
            note(ui, "Saisis ce code sur ton téléphone");
            ui.label(RichText::new(format!("{} {}", &code[..3], &code[3..])).font(FontId::new(36.0, FontFamily::Name("gras".into()))).color(AMBER));
            ui.ctx().request_repaint_after(until - Instant::now());
        } else {
            note(ui, match (&self.server_error, server::published(&self.dir.join("apk"))) {
                (Some(e), _) => e.clone(),
                (_, Some(v)) => format!("Appli Android {} prête pour ton téléphone", v.version_name),
                _ => "Aucune mise à jour de l'appli Android publiée".into(),
            });
        }
        let mut on = self.autostart;
        if ui.checkbox(&mut on, "Lancer avec Windows").changed() {
            match shell::set_start_with_windows(on) {
                Ok(()) => self.autostart = on,
                Err(e) => self.say(format!("Réglage refusé par Windows : {e}")),
            }
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.receive();
        if self.quit_rx.try_recv().is_ok() {
            self.quit = true;
            self.session = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.quit && self._tray.is_some() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            shell::hide();
        }
        if std::mem::take(&mut self.hide_first) {
            shell::hide();
        }
        if self.session.is_none() && self.screens_at.elapsed() > Duration::from_secs(2) {
            self.screens_at = Instant::now();
            self.screens = monitors();
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        egui::CentralPanel::default().frame(egui::Frame::new().fill(INK).inner_margin(Margin::same(24))).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                if let Some(r) = self.settings.receiver.clone() {
                    self.cast_screen(ui, &r.name);
                } else if let Some(p) = self.pairing.clone() {
                    self.code_screen(ui, &p.name);
                } else {
                    self.find_screen(ui);
                }
                if let Some((m, at)) = &self.message && at.elapsed() < Duration::from_secs(12) {
                    ui.add_space(4.0);
                    ui.label(RichText::new(m).color(AMBER));
                    ui.ctx().request_repaint_after(Duration::from_secs(1));
                }
                ui.add_space(16.0);
                self.footer(ui);
            });
        });
    }
}

fn tray(ctx: &egui::Context, quit: mpsc::Sender<()>) -> anyhow::Result<TrayIcon> {
    let icon = tray_icon::Icon::from_rgba(include_bytes!("../assets/icone-32.rgba").to_vec(), 32, 32)?;
    let menu = Menu::new();
    let (open, leave) = (MenuItem::new("Ouvrir RustyCast", true, None), MenuItem::new("Quitter", true, None));
    menu.append_items(&[&open, &leave])?;
    let (c, leave) = (ctx.clone(), leave.id().clone());
    MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
        // Une fenêtre cachée ne se redessine pas : elle doit réapparaître pour traiter la fermeture.
        shell::show();
        if e.id == leave {
            let _ = quit.send(());
        }
        c.request_repaint();
    })));
    let c = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |e| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
            shell::show();
            c.request_repaint();
        }
    }));
    Ok(TrayIconBuilder::new().with_icon(icon).with_tooltip("RustyCast").with_menu(Box::new(menu)).with_menu_on_left_click(false).build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_receiver_by_its_mac() {
        use std::io::{Read, Write};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming() {
                let mut s = s.unwrap();
                let _ = s.read(&mut [0; 1024]);
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\n{\"mac\":\"aa\"}");
            }
        });
        let seen = [Found { name: "n".into(), host: Ipv4Addr::LOCALHOST, port }];
        let old = |mac: Option<&str>| Receiver { name: "n".into(), host: [192, 168, 1, 7].into(), port: 1, token: "t".into(), mac: mac.map(String::from) };
        for (mac, moved) in [(Some("aa"), true), (Some("bb"), false), (None, false)] {
            let mut r = old(mac);
            locate(&mut r, &seen);
            assert_eq!(r.port == port, moved, "{mac:?}");
        }
    }
}
