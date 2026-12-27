use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::error::DownloadError;
use crate::events::DownloadEvent;
use crate::http::{build_http_client, hash_file_dual};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaSegment {
    pub index: usize,
    pub url: String,
    pub is_init: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HlsPlaylist {
    Master {
        best_variant_url: String,
        bandwidth: u64,
    },
    Media {
        init_segment: Option<String>,
        segments: Vec<MediaSegment>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashManifest {
    pub init_segment: Option<String>,
    pub segments: Vec<MediaSegment>,
}

fn resolve_url(base: &Url, reference: &str) -> Result<String, DownloadError> {
    if reference.starts_with("http://") || reference.starts_with("https://") {
        Ok(reference.to_string())
    } else {
        Ok(base.join(reference)?.to_string())
    }
}

pub fn parse_hls_playlist(base_url: &str, body: &str) -> Result<HlsPlaylist, DownloadError> {
    let base = Url::parse(base_url)?;
    let lines: Vec<&str> = body.lines().map(str::trim).collect();

    // Master playlist detection
    if lines.iter().any(|l| l.starts_with("#EXT-X-STREAM-INF:")) {
        let mut best: Option<(u64, String)> = None;
        let mut pending_bw: Option<u64> = None;
        for line in lines {
            if let Some(rest) = line.strip_prefix("#EXT-X-STREAM-INF:") {
                let bw = rest
                    .split(',')
                    .find_map(|part| part.trim().strip_prefix("BANDWIDTH="))
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                pending_bw = Some(bw);
            } else if !line.is_empty() && !line.starts_with('#') {
                if let Some(bw) = pending_bw.take() {
                    let resolved = resolve_url(&base, line)?;
                    match &best {
                        None => best = Some((bw, resolved)),
                        Some((best_bw, _)) if bw > *best_bw => best = Some((bw, resolved)),
                        _ => {}
                    }
                }
            }
        }
        let (bandwidth, best_variant_url) = best
            .ok_or_else(|| DownloadError::Protocol("HLS master playlist has no variants".into()))?;
        return Ok(HlsPlaylist::Master {
            best_variant_url,
            bandwidth,
        });
    }

    // Media playlist
    let mut init_segment = None;
    let mut segments = Vec::new();
    let mut idx = 0usize;

    for line in lines {
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:") {
            for attr in rest.split(',') {
                if let Some(uri) = attr.trim().strip_prefix("URI=") {
                    let cleaned = uri.trim_matches('"');
                    init_segment = Some(resolve_url(&base, cleaned)?);
                }
            }
        } else if !line.is_empty() && !line.starts_with('#') {
            segments.push(MediaSegment {
                index: idx,
                url: resolve_url(&base, line)?,
                is_init: false,
            });
            idx += 1;
        }
    }

    if segments.is_empty() {
        return Err(DownloadError::Protocol(
            "HLS media playlist contains no segments".into(),
        ));
    }

    Ok(HlsPlaylist::Media {
        init_segment,
        segments,
    })
}

pub fn parse_dash_mpd(base_url: &str, xml: &str) -> Result<DashManifest, DownloadError> {
    let base = Url::parse(base_url)?;
    let doc = roxmltree::Document::parse(xml)
        .map_err(|e| DownloadError::Protocol(format!("invalid DASH MPD XML: {e}")))?;

    // Check for <SegmentList>
    if let Some(seg_list) = doc.descendants().find(|n| n.has_tag_name("SegmentList")) {
        let init_segment = seg_list
            .children()
            .find(|n| n.has_tag_name("Initialization"))
            .and_then(|n| n.attribute("sourceURL"))
            .map(|u| resolve_url(&base, u))
            .transpose()?;

        let mut segments = Vec::new();
        for (idx, seg) in seg_list
            .children()
            .filter(|n| n.has_tag_name("SegmentURL"))
            .enumerate()
        {
            if let Some(media) = seg.attribute("media") {
                segments.push(MediaSegment {
                    index: idx,
                    url: resolve_url(&base, media)?,
                    is_init: false,
                });
            }
        }
        if !segments.is_empty() {
            return Ok(DashManifest {
                init_segment,
                segments,
            });
        }
    }

    // Check for <SegmentTemplate> with <SegmentTimeline>
    if let Some(tmpl) = doc
        .descendants()
        .find(|n| n.has_tag_name("SegmentTemplate"))
    {
        let init_tmpl = tmpl.attribute("initialization");
        let media_tmpl = tmpl.attribute("media").ok_or_else(|| {
            DownloadError::Protocol("DASH SegmentTemplate missing media attribute".into())
        })?;
        let start_num = tmpl
            .attribute("startNumber")
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(1);

        let init_segment = init_tmpl
            .map(|u| resolve_url(&base, u))
            .transpose()?;

        let mut segments = Vec::new();
        if let Some(timeline) = tmpl
            .children()
            .find(|n| n.has_tag_name("SegmentTimeline"))
        {
            let mut time = 0u64;
            let mut number = start_num;
            let mut idx = 0usize;
            for s_node in timeline.children().filter(|n| n.has_tag_name("S")) {
                if let Some(t) = s_node.attribute("t").and_then(|v| v.parse::<u64>().ok()) {
                    time = t;
                }
                let d = s_node
                    .attribute("d")
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                let repeat = s_node
                    .attribute("r")
                    .and_then(|v| v.parse::<u64>().ok())
                    .unwrap_or(0);
                for _ in 0..=repeat {
                    let expanded = media_tmpl
                        .replace("$Number$", &number.to_string())
                        .replace("$Time$", &time.to_string());
                    segments.push(MediaSegment {
                        index: idx,
                        url: resolve_url(&base, &expanded)?,
                        is_init: false,
                    });
                    number += 1;
                    time = time.saturating_add(d);
                    idx += 1;
                }
            }
        }

        if !segments.is_empty() {
            return Ok(DashManifest {
                init_segment,
                segments,
            });
        }
    }

    Err(DownloadError::Protocol(
        "DASH manifest contains no supported SegmentList or SegmentTemplate entries".into(),
    ))
}

pub async fn download_hls(
    playlist_url: &str,
    output_path: &Path,
    concurrency: usize,
    events: Option<mpsc::Sender<DownloadEvent>>,
    cancel: CancellationToken,
) -> Result<PathBuf, DownloadError> {
    let client = build_http_client("Tachyon/0.1")?;
    let mut current_url = playlist_url.to_string();

    let (init_seg, segments) = loop {
        let body = client.get(&current_url).send().await?.error_for_status()?.text().await?;
        match parse_hls_playlist(&current_url, &body)? {
            HlsPlaylist::Master {
                best_variant_url, ..
            } => {
                current_url = best_variant_url;
            }
            HlsPlaylist::Media {
                init_segment,
                segments,
            } => break (init_segment, segments),
        }
    };

    download_and_stitch_segments(
        &client,
        init_seg,
        segments,
        output_path,
        concurrency,
        events,
        cancel,
    )
    .await
}

pub async fn download_dash(
    mpd_url: &str,
    output_path: &Path,
    concurrency: usize,
    events: Option<mpsc::Sender<DownloadEvent>>,
    cancel: CancellationToken,
) -> Result<PathBuf, DownloadError> {
    let client = build_http_client("Tachyon/0.1")?;
    let xml = client.get(mpd_url).send().await?.error_for_status()?.text().await?;
    let manifest = parse_dash_mpd(mpd_url, &xml)?;

    download_and_stitch_segments(
        &client,
        manifest.init_segment,
        manifest.segments,
        output_path,
        concurrency,
        events,
        cancel,
    )
    .await
}

async fn download_and_stitch_segments(
    client: &reqwest::Client,
    init_segment: Option<String>,
    segments: Vec<MediaSegment>,
    output_path: &Path,
    concurrency: usize,
    events: Option<mpsc::Sender<DownloadEvent>>,
    cancel: CancellationToken,
) -> Result<PathBuf, DownloadError> {
    let task_id = uuid::Uuid::new_v4().to_string();
    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let tmp_dir = tempfile::Builder::new()
        .prefix("tachyon-stream-")
        .tempdir()?;

    let mut all_urls: Vec<(usize, String)> = Vec::new();
    if let Some(init_url) = init_segment {
        all_urls.push((0, init_url));
    }
    let offset = all_urls.len();
    for seg in segments {
        all_urls.push((seg.index + offset, seg.url));
    }
    let total_count = all_urls.len();

    let sem = Arc::new(Semaphore::new(concurrency.clamp(1, 32)));
    let mut handles = Vec::with_capacity(total_count);
    let tmp_path = tmp_dir.path().to_path_buf();

    for (order, url) in all_urls {
        let client = client.clone();
        let sem = sem.clone();
        let cancel = cancel.clone();
        let seg_file = tmp_path.join(format!("seg_{order:06}.bin"));

        handles.push(tokio::spawn(async move {
            let _permit = sem
                .acquire_owned()
                .await
                .map_err(|_| DownloadError::Cancelled)?;
            if cancel.is_cancelled() {
                return Err(DownloadError::Cancelled);
            }
            let bytes = client
                .get(&url)
                .send()
                .await?
                .error_for_status()?
                .bytes()
                .await?;
            fs::write(&seg_file, &bytes)?;
            Ok::<(usize, PathBuf, u64), DownloadError>((order, seg_file, bytes.len() as u64))
        }));
    }

    let mut downloaded_parts = Vec::with_capacity(total_count);
    let mut total_bytes = 0u64;
    for h in handles {
        let (order, path, sz) = h
            .await
            .map_err(|e| DownloadError::Protocol(format!("segment join error: {e}")))??;
        total_bytes += sz;
        downloaded_parts.push((order, path));
        if let Some(tx) = &events {
            let _ = tx.try_send(DownloadEvent::Progress {
                task_id: task_id.clone(),
                downloaded: total_bytes,
                total: None,
                speed_bps: 0.0,
                segments: Vec::new(),
            });
        }
    }
    downloaded_parts.sort_by_key(|(order, _)| *order);

    // Stitch sequentially into a combined file.
    let stitched_path = tmp_path.join("stitched.bin");
    {
        let mut out = File::create(&stitched_path)?;
        for (_, part_path) in &downloaded_parts {
            let data = fs::read(part_path)?;
            out.write_all(&data)?;
        }
        out.sync_all()?;
    }

    // If output asks for .mp4 and ffmpeg is installed, remux cleanly; otherwise write stitched stream.
    let wants_mp4 = output_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.eq_ignore_ascii_case("mp4"))
        .unwrap_or(false);

    if wants_mp4 {
        if let Ok(ffmpeg) = which::which("ffmpeg") {
            let status = Command::new(ffmpeg)
                .args(["-y", "-i"])
                .arg(&stitched_path)
                .args(["-c", "copy", "-movflags", "+faststart"])
                .arg(output_path)
                .status()?;
            if !status.success() {
                fs::copy(&stitched_path, output_path)?;
            }
        } else {
            fs::copy(&stitched_path, output_path)?;
        }
    } else {
        fs::copy(&stitched_path, output_path)?;
    }

    let (sha256, blake3_hex, final_size) = hash_file_dual(output_path)?;
    if let Some(tx) = &events {
        let _ = tx.try_send(DownloadEvent::Completed {
            task_id,
            output_path: output_path.to_path_buf(),
            total_bytes: final_size,
            sha256,
            blake3: blake3_hex,
        });
    }

    Ok(output_path.to_path_buf())
}
