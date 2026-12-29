//! Relais local entre mpv et YouTube. YouTube bride à 128 Kio/s une lecture d'une seule
//! traite, mais sert à pleine vitesse des morceaux de quelques Mo : on lui demande donc
//! des morceaux, et mpv voit un fichier ordinaire. Le HTTPS est confié à curl.
use crate::resolver::Media;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};

const CHUNK: u64 = 5_000_000;
const RETRIES: u32 = 3;
const STALL: Duration = Duration::from_secs(20);
/// Pistes gardées : la vidéo en cours et la précédente suffisent.
const KEEP: usize = 4;

#[derive(Clone)]
struct Source {
    id: u64,
    url: String,
    size: u64,
    user_agent: Option<String>,
}

#[derive(Default)]
struct Sources {
    next: u64,
    list: VecDeque<Source>,
}

#[derive(Clone)]
pub struct Proxy {
    port: u16,
    curl: PathBuf,
    sources: Arc<Mutex<Sources>>,
}

fn throttled(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|r| r.split(['/', ':', '?']).next())
        .is_some_and(|h| h.ends_with(".googlevideo.com"))
}

impl Proxy {
    pub async fn start(curl: PathBuf) -> anyhow::Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
        let proxy = Self { port: listener.local_addr()?.port(), curl, sources: Default::default() };
        let app = Router::new().route("/{id}", get(serve)).with_state(proxy.clone());
        tokio::spawn(async move { axum::serve(listener, app).await });
        Ok(proxy)
    }

    /// Fait passer par le relais les seules pistes que YouTube briderait.
    pub fn wrap(&self, mut m: Media) -> Media {
        let ua = m.user_agent.clone();
        for t in std::iter::once(&mut m.video).chain(m.audio.as_mut()) {
            if let Some(size) = t.size.filter(|_| throttled(&t.url)) {
                t.url = self.add(t.url.clone(), size, ua.clone());
            }
        }
        m
    }

    pub fn owns(&self, url: &str) -> bool {
        url.starts_with(&format!("http://127.0.0.1:{}/", self.port))
    }

    fn add(&self, url: String, size: u64, user_agent: Option<String>) -> String {
        let mut s = self.sources.lock().unwrap();
        s.next += 1;
        let id = s.next;
        s.list.push_back(Source { id, url, size, user_agent });
        while s.list.len() > KEEP {
            s.list.pop_front();
        }
        format!("http://127.0.0.1:{}/{id}", self.port)
    }
}

/// Début et fin inclus demandés par mpv, ou `None` si la plage est hors du fichier.
fn range(header: Option<&str>, size: u64) -> Option<(u64, u64)> {
    let last = size.checked_sub(1)?;
    let Some((a, b)) = header.and_then(|h| h.strip_prefix("bytes=")).and_then(|r| r.split_once('-')) else {
        return Some((0, last));
    };
    let start: u64 = a.parse().ok()?;
    let end = if b.is_empty() { last } else { b.parse::<u64>().ok()?.min(last) };
    (start <= end).then_some((start, end))
}

struct Fetch {
    curl: PathBuf,
    source: Source,
    pos: u64,
    end: u64,
    child: Option<Child>,
    chunk_end: u64,
    failures: u32,
}

impl Fetch {
    async fn next(&mut self) -> std::io::Result<Option<Bytes>> {
        while self.pos <= self.end {
            if self.child.is_none() {
                self.chunk_end = (self.pos + CHUNK - 1).min(self.end);
                let mut c = Command::new(&self.curl);
                // IPv4 comme yt-dlp : YouTube refuse un lien demandé depuis une autre adresse.
                c.args(["-4", "-sS", "--fail", "--proto", "=http,https", "--connect-timeout", "10"]);
                if let Some(ua) = &self.source.user_agent {
                    c.args(["-A", ua]);
                }
                c.args(["-r", &format!("{}-{}", self.pos, self.chunk_end), "--url", &self.source.url]);
                self.child = Some(c.stdin(Stdio::null()).stdout(Stdio::piped()).kill_on_drop(true).spawn()?);
            }
            let out = self.child.as_mut().and_then(|c| c.stdout.as_mut()).expect("sortie de curl redirigée");
            let left = (self.chunk_end + 1 - self.pos).min(64 * 1024) as usize;
            let mut buf = vec![0; left];
            match tokio::time::timeout(STALL, out.read(&mut buf)).await {
                Ok(Ok(n)) if n > 0 => {
                    buf.truncate(n);
                    self.pos += n as u64;
                    self.failures = 0;
                    if self.pos > self.chunk_end
                        && let Some(mut c) = self.child.take()
                    {
                        // Récolte le processus sans retarder la vidéo.
                        tokio::spawn(async move { c.wait().await });
                    }
                    return Ok(Some(buf.into()));
                }
                // Morceau coupé ou bloqué : on reprend là où il s'est arrêté.
                _ => {
                    // Code 22 : refus HTTP. Insister sur le même lien ne sert à rien.
                    let refused = match self.child.as_mut() {
                        Some(c) => matches!(tokio::time::timeout(Duration::from_secs(1), c.wait()).await, Ok(Ok(s)) if s.code() == Some(22)),
                        None => false,
                    };
                    self.child = None;
                    self.failures += 1;
                    if refused || self.failures > RETRIES {
                        return Err(std::io::Error::other("source vidéo injoignable"));
                    }
                    tokio::time::sleep(Duration::from_millis(500 * u64::from(self.failures))).await;
                }
            }
        }
        Ok(None)
    }
}

async fn serve(State(p): State<Proxy>, Path(id): Path<u64>, headers: HeaderMap) -> Response {
    let Some(source) = p.sources.lock().unwrap().list.iter().find(|s| s.id == id).cloned() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let size = source.size;
    let asked = headers.get(header::RANGE).and_then(|v| v.to_str().ok());
    let Some((start, end)) = range(asked, size) else {
        return (StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{size}"))]).into_response();
    };
    let mut fetch = Fetch { curl: p.curl, source, pos: start, end, child: None, chunk_end: 0, failures: 0 };
    // Les premiers octets avant l'en-tête : mpv voit ainsi un vrai refus, sans insister.
    let first = match fetch.next().await {
        Ok(b) => b.unwrap_or_default(),
        Err(_) => return StatusCode::FORBIDDEN.into_response(),
    };
    let rest = futures_util::stream::try_unfold(fetch, |mut f| async move { Ok::<_, std::io::Error>(f.next().await?.map(|b| (b, f))) });
    let body = futures_util::StreamExt::chain(futures_util::stream::iter([Ok(first)]), rest);
    let status = if asked.is_some() { StatusCode::PARTIAL_CONTENT } else { StatusCode::OK };
    let mut r = (
        status,
        [
            (header::ACCEPT_RANGES, "bytes".to_string()),
            (header::CONTENT_LENGTH, (end - start + 1).to_string()),
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
        ],
        Body::from_stream(body),
    )
        .into_response();
    if asked.is_some() {
        let v = format!("bytes {start}-{end}/{size}").parse().expect("en-tête numérique");
        r.headers_mut().insert(header::CONTENT_RANGE, v);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_youtube_goes_through() {
        assert!(throttled("https://rr1---sn-x.googlevideo.com/videoplayback?a=1"));
        assert!(!throttled("https://exemple.fr/x.googlevideo.com/"));
        assert!(!throttled("https://googlevideo.com.pirate.fr/"));
    }

    #[test]
    fn ranges() {
        assert_eq!(range(None, 10), Some((0, 9)));
        assert_eq!(range(Some("bytes=4-"), 10), Some((4, 9)));
        assert_eq!(range(Some("bytes=4-99"), 10), Some((4, 9)));
        assert_eq!(range(Some("bytes=10-"), 10), None);
        assert_eq!(range(None, 0), None);
    }

    /// Serveur d'origine qui coupe la première réponse en route, pour vérifier la reprise.
    async fn origin(data: Arc<Vec<u8>>, log: Arc<Mutex<Vec<(u64, u64)>>>) -> u16 {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let app = Router::new().route(
            "/v",
            get(move |h: HeaderMap| async move {
                let (a, b) = range(h[header::RANGE].to_str().ok(), data.len() as u64).unwrap();
                let first = {
                    let mut g = log.lock().unwrap();
                    g.push((a, b));
                    g.len() == 1
                };
                let part = Bytes::copy_from_slice(&data[a as usize..=b as usize]);
                let sent = if first { part.slice(..part.len() / 2) } else { part };
                (StatusCode::PARTIAL_CONTENT, sent)
            }),
        );
        tokio::spawn(async move { axum::serve(l, app).await });
        port
    }

    #[tokio::test]
    async fn reassembles_chunks_and_resumes() {
        let data: Arc<Vec<u8>> = Arc::new((0..12_000_000u32).map(|i| (i % 251) as u8).collect());
        let log = Arc::new(Mutex::new(vec![]));
        let port = origin(data.clone(), log.clone()).await;
        let p = Proxy::start("curl".into()).await.unwrap();
        let url = p.add(format!("http://127.0.0.1:{port}/v"), data.len() as u64, None);
        let out = Command::new("curl").args(["-sS", "-r", "1000-", &url]).output().await.unwrap();
        assert!(out.stdout == data[1000..], "contenu différent ({} octets)", out.stdout.len());
        let log = log.lock().unwrap();
        assert!(log.len() >= 3 && log.iter().all(|(a, b)| b - a < CHUNK), "{log:?}");
    }

    #[tokio::test]
    async fn dead_source_ends_instead_of_hanging() {
        let p = Proxy::start("curl".into()).await.unwrap();
        let url = p.add("http://127.0.0.1:1/v".into(), 1000, None);
        let run = Command::new("curl").args(["-si", &url]).output();
        let out = tokio::time::timeout(Duration::from_secs(10), run).await.unwrap().unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("403"));
    }
}
