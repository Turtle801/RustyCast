//! Sert la dernière appli Android aux téléphones associés, sur le réseau local seulement.
use crate::net::is_local;
use axum::extract::{ConnectInfo, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use rustycast_common::auth::{Auth, PairError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

pub const PORT: u16 = 8790;

/// Code à montrer dans la fenêtre, avec sa fin de validité.
pub type Code = Arc<Mutex<Option<(String, Instant)>>>;

#[derive(Clone)]
struct App {
    auth: Arc<Mutex<Auth>>,
    code: Code,
    dir: Arc<PathBuf>,
    id: Arc<str>,
    name: Arc<str>,
    changed: Arc<dyn Fn() + Send + Sync>,
}

/// Ce que dépose le script `publier-apk`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Version {
    pub version_code: u32,
    pub version_name: String,
}

impl Version {
    fn file(&self) -> String {
        format!("RustyCast-{}.apk", self.version_code)
    }
}

pub fn published(dir: &Path) -> Option<Version> {
    let v: Version = serde_json::from_slice(&std::fs::read(dir.join("version.json")).ok()?).ok()?;
    dir.join(v.file()).is_file().then_some(v)
}

fn fail(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"error":{"code":code,"message":message}}))).into_response()
}

fn router(app: App) -> Router {
    Router::new()
        .route("/api/apk", get(apk))
        .route("/api/apk/file", get(file))
        .route_layer(middleware::from_fn_with_state(app.clone(), require_token))
        .route("/api/info", get(info))
        .route("/api/pair/start", post(pair_start))
        .route("/api/pair/finish", post(pair_finish))
        .layer(middleware::from_fn(home_only))
        .with_state(app)
}

async fn home_only(ConnectInfo(from): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    // Une page web ouverte sur un appareil de la maison ne doit pas pouvoir faire afficher de code.
    if !is_local(from.ip()) || req.headers().contains_key(header::ORIGIN) {
        return fail(StatusCode::FORBIDDEN, "not_local", "Réservé au réseau local.");
    }
    next.run(req).await
}

async fn require_token(State(app): State<App>, req: Request, next: Next) -> Response {
    let token = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer "));
    if !token.is_some_and(|t| app.auth.lock().unwrap().check(t)) {
        return fail(StatusCode::UNAUTHORIZED, "unauthorized", "Ce téléphone n'est pas associé à ce PC.");
    }
    next.run(req).await
}

async fn info(State(app): State<App>) -> Response {
    Json(json!({"name":&*app.name,"id":&*app.id,"version":env!("CARGO_PKG_VERSION")})).into_response()
}

fn pair_error(e: PairError) -> Response {
    match e {
        PairError::Invalid => fail(StatusCode::FORBIDDEN, "invalid_code", "Ce n'est pas le bon code."),
        PairError::NoCode => fail(StatusCode::GONE, "no_code", "Le code a expiré. Demande-en un nouveau."),
        PairError::Locked => fail(StatusCode::TOO_MANY_REQUESTS, "locked", "Trop d'essais. Attends une minute."),
    }
}

async fn pair_start(State(app): State<App>) -> Response {
    let started = app.auth.lock().unwrap().start(Instant::now());
    match started {
        Ok((code, ttl)) => {
            *app.code.lock().unwrap() = Some((code, Instant::now() + ttl));
            (app.changed)();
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
    if matches!(result, Ok(Ok(_) | Err(PairError::Locked))) {
        *app.code.lock().unwrap() = None;
        (app.changed)();
    }
    match result {
        Ok(Ok(token)) => Json(json!({"token":token})).into_response(),
        Ok(Err(e)) => pair_error(e),
        Err(e) => {
            eprintln!("association : {e:#}");
            fail(StatusCode::INTERNAL_SERVER_ERROR, "storage", "Impossible d'enregistrer le téléphone.")
        }
    }
}

fn load(dir: &Path) -> Option<(Version, Vec<u8>)> {
    let v = published(dir)?;
    let data = std::fs::read(dir.join(v.file())).ok()?;
    Some((v, data))
}

async fn apk(State(app): State<App>) -> Response {
    let Some((v, data)) = load(&app.dir) else {
        return fail(StatusCode::NOT_FOUND, "no_apk", "Aucune version n'est publiée sur ce PC.");
    };
    let sha256: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
    Json(json!({"version_code":v.version_code,"version_name":v.version_name,"size":data.len(),"sha256":sha256})).into_response()
}

async fn file(State(app): State<App>) -> Response {
    match load(&app.dir) {
        Some((_, data)) => ([(header::CONTENT_TYPE, "application/vnd.android.package-archive")], data).into_response(),
        None => fail(StatusCode::NOT_FOUND, "no_apk", "Aucune version n'est publiée sur ce PC."),
    }
}

/// Démarre le serveur dans son fil. `changed` est appelé quand le code à afficher change.
pub fn start(dir: &Path, id: &str, name: &str, port: u16, changed: impl Fn() + Send + Sync + 'static) -> anyhow::Result<(Code, u16)> {
    let code = Code::default();
    let app = App {
        auth: Arc::new(Mutex::new(Auth::load(dir.join("telephones.json"))?)),
        code: code.clone(), dir: Arc::new(dir.join("apk")), id: id.into(), name: name.into(), changed: Arc::new(changed),
    };
    let listener = std::net::TcpListener::bind(("0.0.0.0", port))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    std::thread::Builder::new().name("serveur".into()).spawn(move || {
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("déjà ouvert");
            let _ = axum::serve(listener, router(app).into_make_service_with_connect_info::<SocketAddr>()).await;
        });
    })?;
    Ok((code, port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{Refused, request};
    use std::net::{Ipv4Addr, SocketAddrV4};

    #[test]
    fn only_paired_phones_get_the_app() {
        let d = std::env::temp_dir().join(format!("rustycast-srv-{}", std::process::id()));
        std::fs::create_dir_all(d.join("apk")).unwrap();
        let (code, port) = start(&d, "abc", "Bureau", 0, || {}).unwrap();
        let to = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
        let status = |r: anyhow::Result<serde_json::Value>| r.unwrap_err().downcast::<Refused>().unwrap().status;
        assert_eq!(request(to, "GET", "/api/info", None, None).unwrap()["id"], "abc");
        for p in ["/api/apk", "/api/apk/file"] {
            assert_eq!(status(request(to, "GET", p, None, None)), 401);
            assert_eq!(status(request(to, "GET", p, Some("faux"), None)), 401);
        }
        request(to, "POST", "/api/pair/start", None, None).unwrap();
        let shown = code.lock().unwrap().clone().unwrap().0;
        let wrong = if shown == "000000" { "000001" } else { "000000" };
        assert_eq!(status(request(to, "POST", "/api/pair/finish", None, Some(&json!({"code":wrong})))), 403);
        let token = request(to, "POST", "/api/pair/finish", None, Some(&json!({"code":shown,"device":"Tel"}))).unwrap()["token"].as_str().unwrap().to_owned();
        assert!(code.lock().unwrap().is_none());
        assert_eq!(status(request(to, "GET", "/api/apk", Some(&token), None)), 404);
        std::fs::write(d.join("apk/version.json"), r#"{"version_code":7,"version_name":"0.7"}"#).unwrap();
        assert_eq!(published(&d.join("apk")), None);
        std::fs::write(d.join("apk/RustyCast-7.apk"), b"abc").unwrap();
        let v = request(to, "GET", "/api/apk", Some(&token), None).unwrap();
        assert_eq!((v["version_code"].as_u64(), v["size"].as_u64()), (Some(7), Some(3)));
        assert_eq!(v["sha256"], "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        std::fs::remove_dir_all(d).unwrap();
    }
}
