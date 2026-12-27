use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::DownloadError;
use crate::events::DownloadEvent;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaToolsStatus {
    pub yt_dlp: Option<PathBuf>,
    pub ffmpeg: Option<PathBuf>,
}

pub fn detect_media_tools() -> MediaToolsStatus {
    MediaToolsStatus {
        yt_dlp: which::which("yt-dlp").ok(),
        ffmpeg: which::which("ffmpeg").ok(),
    }
}

/// Parses a `yt-dlp --newline` progress line such as:
/// `[download]  42.3% of   15.20MiB at    3.50MiB/s ETA 00:02`
pub fn parse_ytdlp_progress(line: &str) -> Option<(f64, Option<f64>)> {
    let trimmed = line.trim();
    let rest = trimmed.strip_prefix("[download]")?.trim();
    let pct_end = rest.find('%')?;
    let pct = rest[..pct_end].trim().parse::<f64>().ok()?;

    let speed_bps = rest.split(" at ").nth(1).and_then(|after| {
        let token = after.split_whitespace().next()?;
        parse_rate_token(token)
    });

    Some((pct.clamp(0.0, 100.0), speed_bps))
}

fn parse_rate_token(token: &str) -> Option<f64> {
    let cleaned = token.strip_suffix("/s")?;
    let split_idx = cleaned
        .find(|c: char| !c.is_ascii_digit() && c != '.')
        .unwrap_or(cleaned.len());
    let num: f64 = cleaned[..split_idx].parse().ok()?;
    let unit = &cleaned[split_idx..];
    let mult = match unit {
        "B" | "" => 1.0,
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "KB" => 1_000.0,
        "MB" => 1_000_000.0,
        "GB" => 1_000_000_000.0,
        _ => return None,
    };
    Some(num * mult)
}

pub async fn download_with_ytdlp(
    url: &str,
    output_dir: &Path,
    events: Option<mpsc::Sender<DownloadEvent>>,
    cancel: CancellationToken,
) -> Result<(), DownloadError> {
    let tools = detect_media_tools();
    let ytdlp = tools.yt_dlp.ok_or_else(|| DownloadError::MissingExternalTool {
        tool: "yt-dlp".into(),
        hint: "Install yt-dlp (e.g. `pipx install yt-dlp`, `winget install yt-dlp.yt-dlp`, or your OS package manager).".into(),
    })?;

    std::fs::create_dir_all(output_dir)?;
    let template = output_dir.join("%(title)s.%(ext)s");

    let mut cmd = Command::new(ytdlp);
    cmd.args(["--newline", "-o"])
        .arg(template);

    if let Some(ffmpeg) = tools.ffmpeg {
        cmd.arg("--ffmpeg-location").arg(ffmpeg);
    }

    cmd.arg(url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let stdout = child.stdout.take();
    let task_id = uuid::Uuid::new_v4().to_string();

    if let Some(tx) = &events {
        let _ = tx.try_send(DownloadEvent::Started {
            task_id: task_id.clone(),
            source: url.to_string(),
            dest_path: output_dir.to_path_buf(),
        });
    }

    if let Some(out) = stdout {
        let mut lines = BufReader::new(out).lines();
        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = child.kill().await;
                    return Err(DownloadError::Cancelled);
                }
                line_res = lines.next_line() => {
                    match line_res? {
                        Some(line) => {
                            if let Some((pct, speed)) = parse_ytdlp_progress(&line) {
                                if let Some(tx) = &events {
                                    let _ = tx.try_send(DownloadEvent::Progress {
                                        task_id: task_id.clone(),
                                        downloaded: pct.round() as u64,
                                        total: Some(100),
                                        speed_bps: speed.unwrap_or(0.0),
                                        segments: Vec::new(),
                                    });
                                }
                            }
                        }
                        None => break,
                    }
                }
            }
        }
    }

    let status = child.wait().await?;
    if !status.success() {
        return Err(DownloadError::Protocol(format!(
            "yt-dlp exited with status {status}"
        )));
    }

    if let Some(tx) = &events {
        let _ = tx.try_send(DownloadEvent::Completed {
            task_id,
            output_path: output_dir.to_path_buf(),
            total_bytes: 0,
            sha256: String::new(),
            blake3: String::new(),
        });
    }

    Ok(())
}
