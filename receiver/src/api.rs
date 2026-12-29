use rustycast_common::auth::{Auth, PairError};
use crate::cast::Params;
use crate::config::Config;
use crate::core::{Command, Guest, Msg, Playback, State as CastState};
use crate::party::{self, Wifi};
use crate::sound::{Block, Sound};
use crate::{power, resolver};
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as UrlPath, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};

#[derive(Clone)]
pub struct App {
    pub cfg: Arc<Config>,
    pub auth: Arc<Mutex<Auth>>,
    pub core: mpsc::UnboundedSender<Msg>,
    pub state: watch::Receiver<CastState>,
    pub sound: Arc<Sound>,
}

pub(crate) fn fail(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"error":{"code":code,"message":message}}))).into_response()
}

pub fn router(app: App) -> Router {
    let private = Router::new()
        .route("/api/cover/{id}", get(cover))
        .route("/api/phone",get(crate::phone::open))
        .route("/api/media", post(crate::upload::receive))
        .route("/api/play", post(play))
        .route("/api/queue", post(queue))
        .route("/api/command", post(command))
        .route("/api/cast/start", post(cast_start))
        .route("/api/cast/stop", post(cast_stop))
        .route("/api/wifi", get(wifi_name).post(wifi_set))
        .route("/api/ws", get(ws))
        .route("/api/sound", get(sound))
        .route_layer(middleware::from_fn_with_state(app.clone(), require_token));
    Router::new()
        .route("/api/info", get(info))
        .route("/api/pair/start", post(pair_start))
        .route("/api/pair/finish", post(pair_finish))
        .route("/fete/{code}", get(guest_page))
        .route("/api/fete/{code}", get(guest_list).post(guest_add))
        .merge(private)
        .layer(DefaultBodyLimit::max(16 * 1024))
        .with_state(app)
}

async fn require_token(State(app): State<App>, req: Request, next: Next) -> Response {
    let ok = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| app.auth.lock().unwrap().check(t));
    if ok { next.run(req).await } else { fail(StatusCode::UNAUTHORIZED, "unauthorized", "Cet appareil n'est pas associé.") }
}

async fn cover(State(app):State<App>,UrlPath(id):UrlPath<u64>)->Response{
    let state=app.state.borrow();
    if state.cover_id==Some(id) && let Some(image)=&state.cover{
        return ([(header::CONTENT_TYPE,"image/jpeg"),(header::CACHE_CONTROL,"private, no-store")],image.jpeg.clone()).into_response()
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn info(State(app): State<App>) -> Response {
    let net = Path::new("/sys/class/net");
    let eth = if app.cfg.ethernet.is_empty() { power::find_ethernet(net) } else { Some(app.cfg.ethernet.clone()) };
    Json(json!({
        "name": app.cfg.name,
        "version": env!("CARGO_PKG_VERSION"),
        "mac": eth.as_deref().and_then(|i| power::mac(net, i)),
        "wol_ready": eth.as_deref().is_some_and(|i| power::wol_ready(net, i)),
    }))
    .into_response()
}

fn pair_error(e: PairError) -> Response {
    match e {
        PairError::Invalid => fail(StatusCode::FORBIDDEN, "invalid_code", "Ce n'est pas le bon code."),
        PairError::NoCode => fail(StatusCode::GONE, "no_code", "Le code a expiré. Demande-en un nouveau."),
        PairError::Locked => fail(StatusCode::TOO_MANY_REQUESTS, "locked", "Trop d'essais. Attends une minute."),
    }
}

async fn pair_start(State(app): State<App>) -> Response {
    // Sans jeton, on ne doit pas pouvoir interrompre une diffusion pour afficher un code.
    if app.state.borrow().playback == Playback::Casting {
        return fail(StatusCode::CONFLICT, "casting", "Une diffusion est en cours. Arrête-la avant d'associer un appareil.");
    }
    let started = app.auth.lock().unwrap().start(Instant::now());
    match started {
        Ok((code, ttl)) => {
            let _ = app.core.send(Msg::ShowCode(code, ttl));
            StatusCode::NO_CONTENT.into_response()
        }
        Err(e) => pair_error(e),
    }
}

#[derive(Deserialize)]
struct Finish {
    code: String,
    #[serde(default)]
    device: String,
}

async fn pair_finish(State(app): State<App>, Json(b): Json<Finish>) -> Response {
    let result = app.auth.lock().unwrap().finish(&b.code, &b.device, Instant::now());
    match result {
        Ok(Ok(token)) => {
            let _ = app.core.send(Msg::HideCode);
            Json(json!({"token":token})).into_response()
        }
        Ok(Err(e)) => {
            if e == PairError::Locked {
                let _ = app.core.send(Msg::HideCode);
            }
            pair_error(e)
        }
        Err(e) => {
            eprintln!("association : {e:#}");
            fail(StatusCode::INTERNAL_SERVER_ERROR, "storage", "Impossible d'enregistrer l'appareil.")
        }
    }
}

#[derive(Deserialize)]
struct Link {
    url: String,
    title: Option<String>,
}

fn send_link(app: &App, link: Link, make: fn(String, Option<String>) -> Msg) -> Response {
    if !resolver::valid_url(&link.url) {
        return fail(StatusCode::BAD_REQUEST, "bad_url", "Ce lien n'est pas une adresse web valide.");
    }
    let title = link.title.map(|t| t.chars().take(200).collect());
    let _ = app.core.send(make(link.url, title));
    StatusCode::ACCEPTED.into_response()
}

async fn play(State(app): State<App>, Json(l): Json<Link>) -> Response {
    send_link(&app, l, |url, title| Msg::Play { url, title })
}

async fn queue(State(app): State<App>, Json(l): Json<Link>) -> Response {
    send_link(&app, l, |url, title| Msg::Queue { url, title })
}

async fn command(State(app): State<App>, Json(c): Json<Command>) -> Response {
    let _ = app.core.send(Msg::Command(c));
    StatusCode::ACCEPTED.into_response()
}

async fn cast_start(State(app): State<App>, Json(p): Json<Params>) -> Response {
    if !p.valid() {
        return fail(StatusCode::BAD_REQUEST, "bad_format", "Le récepteur ne sait pas afficher ce format.");
    }
    let (tx, rx) = oneshot::channel();
    let _ = app.core.send(Msg::CastStart(p, tx));
    match rx.await {
        Ok(Ok((port, key))) => {
            let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
            Json(json!({"port":port,"key":key})).into_response()
        }
        Ok(Err(e)) => fail(StatusCode::SERVICE_UNAVAILABLE, "no_screen", &e),
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "stopping", "Le récepteur s'arrête."),
    }
}

async fn cast_stop(State(app): State<App>) -> Response {
    let _ = app.core.send(Msg::CastStop);
    StatusCode::ACCEPTED.into_response()
}

/// Propose le Wi-Fi sur lequel est la machine, si aucun n'est encore enregistré.
async fn wifi_name(State(app): State<App>) -> Response {
    let saved = app.state.borrow().wifi.clone();
    let ssid = match &saved {
        Some(s) => s.clone(),
        None => {
            let out = tokio::process::Command::new("nmcli").args(["-t", "-e", "no", "-f", "active,ssid", "dev", "wifi", "list", "--rescan", "no"]).kill_on_drop(true).output();
            let out = tokio::time::timeout(Duration::from_secs(4), out).await.ok().and_then(Result::ok).map(|o| o.stdout).unwrap_or_default();
            // La réponse suit la langue du système.
            String::from_utf8_lossy(&out).lines().find_map(|l| l.strip_prefix("yes:").or_else(|| l.strip_prefix("oui:"))).unwrap_or_default().to_owned()
        }
    };
    Json(json!({"ssid":ssid,"saved":saved.is_some()})).into_response()
}

/// Un nom vide retire le Wi-Fi enregistré.
async fn wifi_set(State(app): State<App>, Json(w): Json<Wifi>) -> Response {
    let dir = &app.cfg.state_dir;
    let done = if w.ssid.is_empty() {
        let _ = app.core.send(Msg::Wifi(None));
        std::fs::remove_file(dir.join("wifi.json")).or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
    } else if w.valid() {
        w.save(dir).inspect(|()| drop(app.core.send(Msg::Wifi(Some(w)))))
    } else {
        return fail(StatusCode::BAD_REQUEST, "bad_wifi", "Vérifie le nom et le mot de passe : il fait au moins 8 caractères.");
    };
    match done {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => {
            eprintln!("Wi-Fi des invités : {e}");
            fail(StatusCode::INTERNAL_SERVER_ERROR, "storage", "Impossible d'enregistrer le Wi-Fi.")
        }
    }
}

// --- Invités : sans jeton, mais avec le code du QR, valable le temps de la fête ---

fn party_over(app: &App, code: &str) -> Option<Response> {
    let ok = app.state.borrow().party.as_ref().is_some_and(|p| p.code == code);
    (!ok).then(|| fail(StatusCode::NOT_FOUND, "no_party", "La fête est terminée, ou ce QR code n'est plus valable."))
}

/// La page s'affiche toujours : elle dit elle-même si la fête est finie.
async fn guest_page() -> Response {
    let headers = [
        (header::CONTENT_TYPE, "text/html; charset=utf-8"),
        (header::CACHE_CONTROL, "no-store"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::CONTENT_SECURITY_POLICY, "default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; form-action 'none'; base-uri 'none'; frame-ancestors 'none'"),
    ];
    (headers, include_str!("invite.html")).into_response()
}

async fn guest_list(State(app): State<App>, UrlPath(code): UrlPath<String>) -> Response {
    if let Some(r) = party_over(&app, &code) {
        return r;
    }
    let s = app.state.borrow();
    let queue: Vec<_> = s.queue.iter().map(|i| json!({"title":i.title.as_deref().unwrap_or(&i.url),"by":i.by})).collect();
    Json(json!({"current":s.title.as_ref().or(s.url.as_ref()),"queue":queue})).into_response()
}

#[derive(Deserialize)]
struct GuestLink {
    url: String,
    #[serde(default)]
    name: String,
}

async fn guest_add(State(app): State<App>, UrlPath(code): UrlPath<String>, ConnectInfo(from): ConnectInfo<SocketAddr>, Json(l): Json<GuestLink>) -> Response {
    if let Some(r) = party_over(&app, &code) {
        return r;
    }
    let Some(id) = party::video_id(&l.url) else {
        return fail(StatusCode::BAD_REQUEST, "bad_url", "Ce n'est pas un lien vers une vidéo YouTube.");
    };
    let url = format!("https://www.youtube.com/watch?v={id}");
    let title = match resolver::youtube_title(&app.cfg, &url).await {
        Ok(t) => t,
        Err(()) => return fail(StatusCode::NOT_FOUND, "no_video", "YouTube ne trouve pas cette vidéo, ou elle est privée."),
    };
    let name = l.name.chars().filter(|c| !c.is_control()).take(30).collect::<String>().trim().to_owned();
    let (tx, rx) = oneshot::channel();
    let _ = app.core.send(Msg::Guest(Guest { code, url: url.clone(), title: title.clone(), name, from: from.ip() }, tx));
    match rx.await {
        Ok(Ok(waiting)) => Json(json!({"title":title.unwrap_or(url),"waiting":waiting})).into_response(),
        Ok(Err(e)) => fail(StatusCode::CONFLICT, "refused", &e),
        Err(_) => fail(StatusCode::SERVICE_UNAVAILABLE, "stopping", "Le récepteur s'arrête."),
    }
}

async fn ws(State(app): State<App>, up: WebSocketUpgrade) -> Response {
    up.max_message_size(4096).on_upgrade(move |s| stream(s, app.state))
}

async fn sound(State(app): State<App>, up: WebSocketUpgrade) -> Response {
    up.max_message_size(1024).on_upgrade(move |s| listen(s, app.sound))
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum FromListener {
    Device(String),
    /// Heure de l'appareil, renvoyée avec la nôtre pour accorder les horloges.
    Time(u64),
}

/// Le premier message donne le nom de l'appareil ; le son n'est pris qu'à ce moment-là.
async fn listen(mut socket: WebSocket, sound: Arc<Sound>) {
    let hello = tokio::time::timeout(Duration::from_secs(5), socket.recv()).await;
    let Ok(Some(Ok(Message::Text(t)))) = hello else { return };
    let Ok(FromListener::Device(name)) = serde_json::from_str(&t) else { return };
    let mut blocks = sound.blocks.subscribe();
    let _here = sound.join(name.chars().filter(|c| !c.is_control()).take(60).collect());
    let mut heard = Instant::now();
    let mut check = tokio::time::interval(Duration::from_secs(2));
    loop {
        let out = tokio::select! {
            b = blocks.recv() => match b {
                Ok(Block::Sound(d)) => Message::Binary(axum::body::Bytes::from_owner(d)),
                Ok(Block::Flush) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Message::Text(r#"{"flush":true}"#.into()),
                Ok(Block::Leave) => {
                    let _ = tokio::time::timeout(Duration::from_secs(2), socket.send(Message::Text(r#"{"leave":true}"#.into()))).await;
                    return;
                }
                Err(_) => return,
            },
            // L'appareil règle son horloge chaque seconde : son silence veut dire qu'il est parti.
            _ = check.tick() => if heard.elapsed() > Duration::from_secs(6) { return } else { continue },
            m = socket.recv() => match m {
                Some(Ok(Message::Text(t))) => match serde_json::from_str(&t) {
                    Ok(FromListener::Time(t)) => {
                        heard = Instant::now();
                        Message::Text(json!({"time":t,"now":sound.now()}).to_string().into())
                    }
                    _ => continue,
                },
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => continue,
            },
        };
        if !matches!(tokio::time::timeout(Duration::from_secs(3), socket.send(out)).await, Ok(Ok(()))) {
            return;
        }
    }
}

async fn stream(mut socket: WebSocket, mut state: watch::Receiver<CastState>) {
    let mut ping = tokio::time::interval(Duration::from_secs(15));
    state.mark_changed();
    loop {
        let out = tokio::select! {
            changed = state.changed() => {
                if changed.is_err() { return; }
                let text = serde_json::to_string(&*state.borrow_and_update()).expect("état sérialisable");
                Message::Text(text.into())
            }
            _ = ping.tick() => Message::Ping(Default::default()),
            msg = socket.recv() => match msg {
                Some(Ok(Message::Close(_)) | Err(_)) | None => return,
                Some(Ok(_)) => continue,
            },
        };
        // Un téléphone parti hors de portée ne doit pas bloquer indéfiniment la tâche.
        if !matches!(tokio::time::timeout(Duration::from_secs(10), socket.send(out)).await, Ok(Ok(()))) {
            return;
        }
    }
}
