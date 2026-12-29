//! Une pochette par lecture. Aucun accès réseau de ffmpeg, aucun nom choisi par le téléphone.
use crate::{config::Config, party};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command};

#[derive(Debug, PartialEq)]
pub struct Cover {
    pub raw: PathBuf,
    pub jpeg: Vec<u8>,
}
impl Drop for Cover {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.raw);
    }
}

async fn frame(input: &str, bytes: Option<Vec<u8>>, raw: bool) -> Option<Vec<u8>> {
    let mut ff = Command::new("ffmpeg");
    ff.kill_on_drop(true).args([
        "-v",
        "error",
        "-nostdin",
        "-threads",
        "1",
        "-filter_threads",
        "1",
        "-protocol_whitelist",
        "file,pipe",
        "-i",
        input,
        "-map",
        "0:v:0",
        "-frames:v",
        "1",
        "-an",
        "-threads",
        "1",
        "-vf",
        "scale=384:384:force_original_aspect_ratio=increase,crop=384:384,setsar=1",
    ]);
    if raw {
        ff.args(["-pix_fmt", "bgra", "-f", "rawvideo", "pipe:1"]);
    } else {
        ff.args(["-q:v", "3", "-c:v", "mjpeg", "-f", "image2pipe", "pipe:1"]);
    }
    let mut child = ff
        .stdin(if bytes.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    if let Some(data) = bytes {
        let mut pipe = child.stdin.take()?;
        tokio::spawn(async move {
            let _ = pipe.write_all(&data).await;
        });
    }
    let out = child.wait_with_output().await.ok()?;
    (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
}
pub async fn extract(cfg: &Config, url: &str, local: Option<&str>) -> Option<Cover> {
    let jpeg = if let Some(path) = local {
        frame(path, None, false).await?
    } else {
        let id = party::video_id(url)?;
        let out = Command::new(&cfg.curl)
            .kill_on_drop(true)
            .args([
                "-fsS",
                "--max-time",
                "6",
                "--max-filesize",
                "2097152",
                &format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg"),
            ])
            .output()
            .await
            .ok()?;
        if !out.status.success() || !out.stdout.starts_with(&[255, 216]) {
            return None;
        }
        frame("pipe:0", Some(out.stdout), false).await?
    };
    save(cfg, jpeg).await
}
pub async fn from_phone(cfg: &Config, bytes: Vec<u8>) -> Option<Cover> {
    if !bytes.starts_with(&[255, 216, 255]) {
        return None;
    }
    let jpeg = frame("pipe:0", Some(bytes), false).await?;
    save(cfg, jpeg).await
}
async fn save(cfg: &Config, jpeg: Vec<u8>) -> Option<Cover> {
    let pixels = frame("pipe:0", Some(jpeg.clone()), true).await?;
    if pixels.len() != 384 * 384 * 4 {
        return None;
    }
    let mut nonce = [0u8; 8];
    rustycast_common::auth::fill_random(&mut nonce);
    let raw = cfg
        .runtime_dir
        .join(format!("cover-{:016x}.bgra", u64::from_le_bytes(nonce)));
    let mut file = tokio::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&raw)
        .await
        .ok()?;
    let cover = Cover { raw, jpeg };
    file.write_all(&pixels).await.ok()?;
    file.flush().await.ok()?;
    Some(cover)
}
pub async fn load(cfg: &Config, url: &str, local: Option<&str>) -> Option<Cover> {
    tokio::time::timeout(Duration::from_secs(12), extract(cfg, url, local))
        .await
        .ok()
        .flatten()
}
