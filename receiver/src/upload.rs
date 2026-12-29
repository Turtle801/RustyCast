use crate::{
    api::{App, fail},
    core::Msg,
    resolver::{Media, Track},
};
use axum::{
    body::Body,
    extract::{Query, State},
    http::StatusCode as S,
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde::Deserialize;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::AsyncWriteExt,
    sync::{Semaphore, oneshot},
};

const MAX: u64 = 512 * 1024 * 1024;
static FILES: Semaphore = Semaphore::const_new(8);
#[derive(Debug)]
pub struct Local {
    path: PathBuf,
    pub title: String,
    artist: Option<String>,
    photo: bool,
    _permit: tokio::sync::SemaphorePermit<'static>,
}
impl PartialEq for Local {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}
impl Drop for Local {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
impl Local {
    pub fn media(&self) -> Media {
        Media {
            title: Some(self.title.clone()),
            artist: self.artist.clone(),
            photo: self.photo,
            duration: None,
            live: false,
            video: Track {
                url: self.path.to_string_lossy().into_owned(),
                size: None,
            },
            audio: None,
            user_agent: None,
            referrer: None,
            fps: None,
            available_at: None,
        }
    }
}
#[derive(Deserialize)]
pub struct Meta {
    kind: String,
    title: String,
    artist: Option<String>,
}
fn valid(kind: &str, h: &[u8]) -> bool {
    let starts = |s: &[u8]| h.starts_with(s);
    let at = |s: &[u8]| h.get(8..12) == Some(s);
    match kind {
        "image" => {
            starts(b"\xff\xd8\xff")
                || starts(b"\x89PNG\r\n\x1a\n")
                || starts(b"RIFF") && at(b"WEBP")
        }
        "video" | "audio" => {
            h.get(4..8) == Some(b"ftyp")
                || starts(b"\x1a\x45\xdf\xa3")
                || starts(b"OggS")
                || starts(b"RIFF") && (at(b"WAVE") || at(b"AVI "))
                || kind == "audio"
                    && (starts(b"ID3")
                        || starts(b"fLaC")
                        || starts(b"\xff") && h.get(1).is_some_and(|b| b & 0xe0 == 0xe0))
        }
        _ => false,
    }
}
pub async fn receive(State(app): State<App>, Query(meta): Query<Meta>, body: Body) -> Response {
    let busy = || {
        fail(
            S::CONFLICT,
            "busy",
            "Diffusion PC en cours ou file pleine. Réessaie plus tard.",
        )
    };
    let invalid = || {
        fail(
            S::UNSUPPORTED_MEDIA_TYPE,
            "format",
            "Ce format de média n’est pas reconnu.",
        )
    };
    let io = || {
        fail(
            S::INSUFFICIENT_STORAGE,
            "storage",
            "Enregistrement du média impossible.",
        )
    };
    if app.state.borrow().playback == crate::core::Playback::Casting {
        return busy();
    }
    let Ok(permit) = FILES.try_acquire() else {
        return busy();
    };
    let mut random = [0u8; 16];
    rustycast_common::auth::fill_random(&mut random);
    let path = app
        .cfg
        .state_dir
        .join(format!("mobile-{:032x}.media", u128::from_le_bytes(random)));
    let Ok(mut file) = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
        .await
    else {
        return io();
    };
    let clean = |t: String| {
        t.chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect::<String>()
    };
    let local = Local {
        path,
        title: clean(meta.title),
        artist: (meta.kind == "audio")
            .then(|| clean(meta.artist.unwrap_or_else(|| "Artiste inconnu".into()))),
        photo: meta.kind == "image",
        _permit: permit,
    };
    let mut stream = body.into_data_stream();
    let mut header = Vec::new();
    let mut size = 0u64;
    loop {
        let Ok(next) = tokio::time::timeout(Duration::from_secs(30), stream.next()).await else {
            return S::REQUEST_TIMEOUT.into_response();
        };
        let Some(chunk) = next else { break };
        let Ok(bytes) = chunk else {
            return S::BAD_REQUEST.into_response();
        };
        size += bytes.len() as u64;
        if size > MAX {
            return fail(S::PAYLOAD_TOO_LARGE, "size", "Maximum 512 Mio par média.");
        }
        if header.len() < 16 {
            header.extend(bytes.iter().take(16 - header.len()).copied());
            if header.len() == 16 && !valid(&meta.kind, &header) {
                return invalid();
            }
        }
        if file.write_all(&bytes).await.is_err() {
            return io();
        }
    }
    if header.len() < 16 {
        return invalid();
    }
    if file.flush().await.is_err() {
        return io();
    }
    drop(file);
    let (tx, rx) = oneshot::channel();
    if app.core.send(Msg::Local(Arc::new(local), tx)).is_ok() && rx.await == Ok(true) {
        S::ACCEPTED.into_response()
    } else {
        busy()
    }
}
#[test]
fn rejects_playlists() {
    assert!(!valid("audio", b"#EXTM3U\nfile:///bad"));
    assert!(valid("audio", b"RIFF....WAVE"));
    assert!(valid("image", b"\xff\xd8\xff"));
}
