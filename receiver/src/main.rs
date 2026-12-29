mod phone;
mod cover;
mod scene;
mod spectrum;
mod upload;
mod api;
mod avc;
mod cast;
mod config;
mod core;
mod display;
mod kms;
mod party;
mod player;
mod power;
mod proxy;
mod resolver;
mod sound;

use std::sync::{Arc, Mutex};
use tokio::signal::unix::{SignalKind, signal};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).unwrap_or_else(|| "/etc/rustycast.toml".into());
    let cfg = Arc::new(config::Config::load(path.as_ref())?);
    std::fs::create_dir_all(&cfg.state_dir)?;
    std::fs::create_dir_all(&cfg.runtime_dir)?;
    let auth = Arc::new(Mutex::new(rustycast_common::auth::Auth::load(cfg.state_dir.join("devices.json"))?));
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", cfg.port)).await?;
    let proxy = proxy::Proxy::start(cfg.curl.clone()).await?;
    let (sound, mut listeners) = sound::Sound::new();
    if let Err(e) = sound::tap(sound.clone(), &cfg.runtime_dir) {
        eprintln!("son déporté indisponible : {e}");
    }
    let (core, state, task) = core::Core::start(cfg.clone(), proxy, sound.clone());
    let tell = core.clone();
    tokio::spawn(async move { while listeners.recv().await.is_some() && tell.send(core::Msg::Listeners).is_ok() {} });
    eprintln!("RustyCast écoute sur le port {}", cfg.port);
    let app = api::router(api::App { cfg, auth, core: core.clone(), state, sound });

    // Le son part par petits blocs : attendre pour les regrouper le mettrait en retard.
    let listener = axum::serve::ListenerExt::tap_io(listener, |s| drop(s.set_nodelay(true)));
    let (mut term, mut int) = (signal(SignalKind::terminate())?, signal(SignalKind::interrupt())?);
    tokio::select! {
        r = async { axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await } => r?,
        _ = term.recv() => {}
        _ = int.recv() => {}
    }
    let _ = core.send(core::Msg::Shutdown);
    let _ = task.await;
    Ok(())
}
