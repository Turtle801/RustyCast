//! Son d'une application Android. Chaque message transporte 10 ms de PCM.
use crate::{api::App, core::Msg};
use axum::{
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    response::Response,
};
use std::{process::Stdio, sync::atomic::Ordering::Relaxed, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, sync::oneshot, time::timeout};

#[derive(serde::Deserialize, Default)]
pub struct Tags {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub position: f64,
    pub duration: Option<f64>,
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub paused: bool,
}
pub struct Session {
    pub tags: Tags,
    pub id: u64,
    pub name: String,

    pub _stop: oneshot::Sender<()>,
}
pub struct Access {
    pub id: u64,
    pub device: String,
    pub stopped: oneshot::Receiver<()>,
}
pub async fn open(State(app): State<App>, up: WebSocketUpgrade) -> Response {
    up.max_message_size(131073)
        .on_upgrade(move |s| receive(s, app))
}
async fn receive(mut socket: WebSocket, app: App) {
    let Ok(Some(Ok(Message::Text(t)))) = timeout(Duration::from_secs(5), socket.recv()).await
    else {
        return;
    };
    let name: String = t.chars().filter(|c| !c.is_control()).take(60).collect();
    if name.trim().is_empty() {
        return;
    }
    let (reply, rx) = oneshot::channel();
    if app.core.send(Msg::Phone(name, reply)).is_err() {
        return;
    }
    let Ok(Some(mut access)) = rx.await else {
        let _ = socket.send(Message::Text("busy".into())).await;
        return;
    };
    let failed = tokio::select! {
        biased;
        _=&mut access.stopped=>false,
        result=pump(&mut socket,&app,&access.device,access.id)=>result.is_err(),
    };
    let _ = app.core.send(Msg::PhoneEnd(access.id, failed));
    let _ = socket
        .send(Message::Text(if failed { "error" } else { "end" }.into()))
        .await;
}

async fn pump(socket: &mut WebSocket, app: &App, device: &str, id: u64) -> Result<(), ()> {
    socket
        .send(Message::Text("ready".into()))
        .await
        .map_err(|_| ())?;
    let mut output = None;
    let mut last_art = None;
    let mut last_tags = None;
    let mut deadline = tokio::time::Instant::now() + Duration::from_secs(6);
    loop {
        let next = tokio::time::timeout_at(deadline, socket.recv())
            .await
            .map_err(|_| ())?;
        let data = match next {
            Some(Ok(Message::Binary(data))) if data.len() == 1921 && data[0] == 0 => {
                data.slice(1..)
            }
            Some(Ok(Message::Text(text))) if text.len() <= 4096 => {
                if last_tags
                    .is_none_or(|t: std::time::Instant| t.elapsed() >= Duration::from_millis(250))
                {
                    let tags = serde_json::from_str::<Tags>(&text).map_err(|_| ())?;
                    last_tags = Some(std::time::Instant::now());
                    let _ = app.core.send(Msg::PhoneTags(id, tags));
                }
                continue;
            }
            Some(Ok(Message::Binary(data))) if data.first() == Some(&1) => {
                if last_art
                    .is_none_or(|t: std::time::Instant| t.elapsed() >= Duration::from_millis(500))
                {
                    last_art = Some(std::time::Instant::now());
                    let _ = app.core.send(Msg::PhoneArt(id, data[1..].to_vec()));
                }
                continue;
            }
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return Ok(()),
            _ => return Err(()),
        };
        deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        app.sound
            .spectrum
            .lock()
            .unwrap()
            .push(&data, app.sound.now());
        let mut pcm = data.to_vec();
        crate::cast::amplify(&mut pcm, app.state.borrow().volume);
        if app.sound.away.load(Relaxed) {
            output = None;
            app.sound.send(0, &pcm);
        } else {
            if output.is_none() {
                let mut child = Command::new("aplay")
                    .args([
                        "-q",
                        "-D",
                        device,
                        "-t",
                        "raw",
                        "-f",
                        "S16_LE",
                        "-r",
                        "48000",
                        "-c",
                        "2",
                        "--period-time=10000",
                        "--buffer-time=40000",
                    ])
                    .stdin(Stdio::piped())
                    .kill_on_drop(true)
                    .spawn()
                    .map_err(|_| ())?;
                let pipe = child.stdin.take().ok_or(())?;
                crate::cast::pipe_size(&pipe, 4096);
                output = Some((child, pipe));
            }
            let (_, pipe) = output.as_mut().unwrap();
            timeout(Duration::from_millis(450), pipe.write_all(&pcm))
                .await
                .map_err(|_| ())?
                .map_err(|_| ())?;
        }
    }
}
