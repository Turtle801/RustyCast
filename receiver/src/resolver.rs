//! Transforme un lien partagé en flux lisible, grâce à yt-dlp.
use crate::config::Config;
use serde_json::Value;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::process::Command;

const TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    pub url: String,
    /// Taille exacte en octets, quand le site la donne.
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Media {
    pub artist:Option<String>,
    pub photo:bool,
    pub title: Option<String>,
    pub duration: Option<f64>,
    pub live: bool,
    pub video: Track,
    pub audio: Option<Track>,
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
    /// Images par seconde annoncées par le site.
    pub fps: Option<f64>,
    /// Heure Unix avant laquelle YouTube répond 403.
    pub available_at: Option<u64>,
}

pub fn valid_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let host = lower.strip_prefix("https://").or_else(|| lower.strip_prefix("http://"));
    url.len() <= 4096
        && !url.chars().any(|c| c.is_control() || c.is_whitespace())
        && host.is_some_and(|h| !h.is_empty() && !h.starts_with('/'))
}

/// Le processeur ne suit bien qu'en H.264. Au-delà du 720p, `fps` borne la cadence : une
/// vidéo publiée en 1080p60 est donc lue en 720p60, plus légère.
fn format_selector(h: u32, fps: u32) -> String {
    let low = h.min(720);
    let best = "bv*[vcodec^=avc1]";
    let audio = "ba[acodec^=mp4a]";
    format!(
        "{best}[height>720][height<={h}][fps<=?{fps}]+{audio}/{best}[height<={low}][fps<=?60]+{audio}\
         /b[vcodec^=avc1][height<={h}]/b[height<=?{h}]/bv*[height<=?{low}]+ba"
    )
}

pub async fn resolve(cfg: &Config, url: &str, js: bool) -> Result<Media, String> {
    if !valid_url(url) {
        return Err("Ce lien n'est pas une adresse web valide.".into());
    }
    let out = match run(cfg, url, js && cfg.node.exists()).await {
        // Le mode rapide se passe de JavaScript. S'il échoue, on paie les 15 s du mode complet.
        Err(e) if e.retry && !js && cfg.node.exists() => run(cfg, url, true).await,
        r => r,
    }
    .map_err(|e| e.message)?;
    let json: Value = serde_json::from_slice(&out).map_err(|_| "Réponse illisible de yt-dlp.".to_string())?;
    let mut media = parse(&json).ok_or("Aucune vidéo lisible dans ce lien.")?;
    if url.contains("://music.youtube.com/") && media.artist.is_none() {
        media.artist=Some(json["uploader"].as_str().unwrap_or("Artiste inconnu").to_owned());
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    tokio::time::sleep(delay(media.available_at, now)).await;
    Ok(media)
}

/// Attente avant de lire, avec une seconde de marge. Bornée au cas où l'horloge serait fausse.
fn delay(available_at: Option<u64>, now: Duration) -> Duration {
    available_at.map_or(Duration::ZERO, |t| Duration::from_secs(t + 1).saturating_sub(now).min(Duration::from_secs(20)))
}

struct Failure {
    message: String,
    retry: bool,
}

async fn run(cfg: &Config, url: &str, js: bool) -> Result<Vec<u8>, Failure> {
    let stop = |message: String| Failure { message, retry: false };
    let mut c = Command::new(&cfg.ytdlp);
    c.args(["--ignore-config", "--no-warnings", "--no-playlist", "--playlist-items", "1", "--socket-timeout", "15", "--force-ipv4"]);
    if js {
        c.args(["--js-runtimes", &format!("node:{}", cfg.node.display())]);
    }
    c.args(["-f", &format_selector(cfg.max_height, cfg.max_fps), "-J", "--", url]);
    let child = c.stdin(Stdio::null()).kill_on_drop(true).output();
    let out = tokio::time::timeout(TIMEOUT, child)
        .await
        .map_err(|_| stop("Le site met trop de temps à répondre.".into()))?
        .map_err(|e| stop(format!("yt-dlp introuvable : {e}")))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let err = String::from_utf8_lossy(&out.stderr);
    eprintln!("yt-dlp : {}", err.trim());
    let hopeless = ["Unsupported URL", "Private video", "DRM"].iter().any(|s| err.contains(s));
    Err(Failure { message: explain(&err), retry: !hopeless })
}

fn explain(stderr: &str) -> String {
    let has = |s: &str| stderr.contains(s);
    if has("Unsupported URL") {
        "Pas de vidéo trouvée sur cette page.".into()
    } else if has("Private video") || has("Sign in") || has("login") {
        "Cette vidéo demande une connexion à un compte.".into()
    } else if has("DRM") {
        "Cette vidéo est protégée et ne peut pas être lue.".into()
    } else if has("Requested format is not available") {
        "Cette vidéo n'existe pas dans un format que la machine sait lire.".into()
    } else {
        let line = stderr.lines().rev().find(|l| l.starts_with("ERROR:")).unwrap_or("ERROR: cause inconnue");
        let text: String = line.trim_start_matches("ERROR:").trim().chars().take(160).collect();
        format!("Lecture impossible : {text}")
    }
}

fn music(j:&Value)->(Option<String>,Option<String>){
    let field=|k:&str| j[k].as_str().map(str::trim).filter(|s|!s.is_empty());
    let title=field("title").unwrap_or("");
    let artists=j["artists"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join(", ");
    let musical=field("track").is_some() || field("artist").is_some() || !artists.is_empty()
        || j["categories"].as_array().is_some_and(|v|v.iter().any(|a|a=="Music" || a=="Musique"))
        || field("channel").is_some_and(|s|s.ends_with(" - Topic"));
    if !musical {return (field("title").map(str::to_owned),None)}
    let split=title.split_once(" - ").or_else(||title.split_once(" – "));
    let artist=if !artists.is_empty(){artists.as_str()}else{field("artist").or_else(||split.map(|p|p.0)).or_else(||field("channel")).or_else(||field("uploader")).unwrap_or("Artiste inconnu")};
    (Some(field("track").or_else(||split.map(|p|p.1)).unwrap_or(title).to_owned()),Some(artist.trim_end_matches(" - Topic").to_owned()))
}
#[test]
fn detects_music(){
    let (t,a)=music(&serde_json::json!({"artists":["A","B"],"track":"Titre"}));
    assert_eq!((t,a),(Some("Titre".into()),Some("A, B".into())));
    assert!(music(&serde_json::json!({"title":"Test - Vidéo"})).1.is_none());
}
fn parse(json: &Value) -> Option<Media> {
    let json = match json["entries"].as_array() {
        Some(entries) => entries.first()?,
        None => json,
    };
    let text = |v: &Value| v.as_str().map(String::from);
    let track = |f: &Value| {
        let url = text(&f["url"]).filter(|u| valid_url(u))?;
        Some(Track { url, size: f["filesize"].as_u64() })
    };
    let (first, audio) = match json["requested_formats"].as_array() {
        Some(f) if f.len() >= 2 => (&f[0], Some(track(&f[1])?)),
        Some(f) if f.len() == 1 => (&f[0], None),
        _ => (json, None),
    };
    let video = track(first)?;
    let parts = json["requested_formats"].as_array().map_or(std::slice::from_ref(json), Vec::as_slice);
    let available_at = parts.iter().filter_map(|f| f["available_at"].as_u64()).max();
    let (title,artist)=music(json);
    Some(Media {
        artist,photo:false,title,
        duration: json["duration"].as_f64(),
        live: json["is_live"].as_bool().unwrap_or(false),
        video,
        audio,
        user_agent: text(&first["http_headers"]["User-Agent"]),
        referrer: text(&first["http_headers"]["Referer"]),
        fps: first["fps"].as_f64(),
        available_at,
    })
}

impl Media {
    /// Adresse pour mpv. Les pistes séparées sont réunies par une EDL, où chaque
    /// adresse est préfixée de sa longueur : aucun caractère n'est à échapper.
    pub fn mpv_url(&self) -> String {
        match &self.audio {
            None => self.video.url.clone(),
            Some(a) => format!(
                "edl://!no_clip;!no_chapters;%{}%{};!new_stream;!no_clip;!no_chapters;%{}%{}",
                self.video.url.len(),
                self.video.url,
                a.url.len(),
                a.url
            ),
        }
    }
}

/// Titre public d'une vidéo. `Err` si YouTube ne la connaît pas, `Ok(None)` s'il ne répond pas.
pub async fn youtube_title(cfg: &Config, url: &str) -> Result<Option<String>, ()> {
    // Plusieurs invités à la fois ne doivent pas ralentir la musique en cours.
    static TURNS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let _turn = TURNS.acquire().await;
    let ask = format!("https://www.youtube.com/oembed?format=json&url={url}");
    let out = tokio::process::Command::new(&cfg.curl).args(["-s", "--max-time", "6", "--max-filesize", "65536", "-w", "\n%{http_code}", &ask]).kill_on_drop(true).output().await;
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let (body, status) = text.rsplit_once('\n').unwrap_or_default();
    match status {
        "200" => Ok(serde_json::from_str::<serde_json::Value>(body).ok().and_then(|v| Some(v["title"].as_str()?.chars().take(200).collect()))),
        "400" | "401" | "403" | "404" => Err(()),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_web_links() {
        assert!(valid_url("https://youtu.be/abc?t=3"));
        assert!(valid_url("HTTP://exemple.fr/v.mp4"));
        for bad in ["file:///etc/passwd", "--exec=x", "https://", "http:///x", "ytsearch:chat", "https://a b", "edl://x", ""] {
            assert!(!valid_url(bad), "{bad}");
        }
    }

    #[test]
    fn separate_tracks_become_an_edl() {
        let m = parse(&json!({"title":"T","duration":12,"requested_formats":[
            {"url":"https://v/1;2","fps":60,"http_headers":{"User-Agent":"UA, x"}},{"url":"https://a/1"}]}))
        .unwrap();
        assert_eq!(m.mpv_url(), "edl://!no_clip;!no_chapters;%13%https://v/1;2;!new_stream;!no_clip;!no_chapters;%11%https://a/1");
        assert_eq!(m.fps, Some(60.0));
        assert_eq!((m.duration, m.live, m.user_agent.as_deref()), (Some(12.0), false, Some("UA, x")));
    }

    #[test]
    fn waits_for_availability() {
        let m = parse(&json!({"requested_formats":[{"url":"https://v","available_at":100},{"url":"https://a","available_at":104}]})).unwrap();
        assert_eq!(m.available_at, Some(104));
        let s = Duration::from_secs;
        assert_eq!(delay(Some(104), s(100)), s(5));
        assert_eq!(delay(Some(104), s(200)), s(0));
        assert_eq!(delay(Some(9999), s(100)), s(20));
        assert_eq!(delay(None, s(100)), s(0));
    }

    #[test]
    fn single_file_playlists_and_hostile_urls() {
        assert_eq!(parse(&json!({"entries":[{"url":"https://v/a.mp4"}]})).unwrap().mpv_url(), "https://v/a.mp4");
        assert!(parse(&json!({"entries":[]})).is_none());
        assert!(parse(&json!({"url":"file:///etc/passwd"})).is_none());
    }
}
