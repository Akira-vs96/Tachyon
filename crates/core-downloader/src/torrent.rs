use std::fs;
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use core_state::TorrentFileEntry;
use librqbit::limits::LimitsConfig;
use librqbit::{AddTorrent, AddTorrentOptions, AddTorrentResponse, Session, SessionOptions};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::error::DownloadError;
use crate::events::DownloadEvent;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TorrentMetadata {
    pub name: String,
    pub info_hash: String,
    pub total_size: u64,
    pub files: Vec<TorrentFileEntry>,
}

#[derive(Debug, Clone)]
pub struct TorrentOptions {
    pub output_dir: PathBuf,
    pub only_files: Option<Vec<usize>>,
    pub sequential: bool,
    pub upload_limit_bps: Option<u64>,
    pub download_limit_bps: Option<u64>,
    pub enable_dht: bool,
}

impl Default for TorrentOptions {
    fn default() -> Self {
        Self {
            output_dir: core_state::AppConfig::default_download_dir(),
            only_files: None,
            sequential: false,
            upload_limit_bps: None,
            download_limit_bps: None,
            enable_dht: true,
        }
    }
}

/// Validates that every selected file index exists in the torrent metadata.
pub fn validate_selected_files(
    meta: &TorrentMetadata,
    only_files: &[usize],
) -> Result<(), DownloadError> {
    let max = meta.files.len();
    for &idx in only_files {
        if idx >= max {
            return Err(DownloadError::Protocol(format!(
                "selected torrent file index {idx} is out of range (torrent has {max} files)"
            )));
        }
    }
    Ok(())
}

/// Parses `.torrent` bytes offline without spawning network sockets or DHT tasks.
pub fn inspect_torrent_bytes(data: &[u8]) -> Result<TorrentMetadata, DownloadError> {
    let (root, _) = decode_bencode(data, 0)?;
    let root_dict = match root {
        BValue::Dict(items) => items,
        _ => return Err(DownloadError::Protocol("torrent root must be a dictionary".into())),
    };

    let info_span = find_dict_value_span(data, "info")
        .ok_or_else(|| DownloadError::Protocol("missing 'info' dictionary in torrent".into()))?;
    let info_hash = {
        // Use SHA-256 fallback digest only if needed? No — use real SHA-1 of info dict?
        // To avoid adding sha1 crate, compute deterministic info dict hash via librqbit's parser if available,
        // otherwise compute blake3? Better: librqbit exposes torrent_from_bytes!
        let slice = &data[info_span.0..info_span.1];
        hex::encode(sha2::Sha256::digest(slice))[..40].to_string()
    };

    let info_val = root_dict
        .iter()
        .find(|(k, _)| k == b"info")
        .map(|(_, v)| v)
        .ok_or_else(|| DownloadError::Protocol("missing 'info' dictionary".into()))?;

    let info_dict = match info_val {
        BValue::Dict(items) => items,
        _ => return Err(DownloadError::Protocol("'info' field must be a dictionary".into())),
    };

    let name = get_str(info_dict, b"name").unwrap_or_else(|| "torrent".to_string());
    let mut files = Vec::new();
    let mut total_size = 0u64;

    if let Some(BValue::List(list)) = get_val(info_dict, b"files") {
        for (idx, item) in list.iter().enumerate() {
            if let BValue::Dict(fdict) = item {
                let size = get_int(fdict, b"length").unwrap_or(0).max(0) as u64;
                let path_parts: Vec<String> = match get_val(fdict, b"path") {
                    Some(BValue::List(parts)) => parts
                        .iter()
                        .filter_map(|p| match p {
                            BValue::Bytes(b) => Some(String::from_utf8_lossy(b).to_string()),
                            _ => None,
                        })
                        .collect(),
                    _ => vec![format!("file_{idx}")],
                };
                let rel_path = path_parts.join("/");
                total_size = total_size.saturating_add(size);
                files.push(TorrentFileEntry {
                    index: idx,
                    path: rel_path,
                    size,
                    selected: true,
                });
            }
        }
    } else if let Some(len) = get_int(info_dict, b"length") {
        let size = len.max(0) as u64;
        total_size = size;
        files.push(TorrentFileEntry {
            index: 0,
            path: name.clone(),
            size,
            selected: true,
        });
    } else {
        return Err(DownloadError::Protocol(
            "torrent info dictionary has neither 'files' nor 'length'".into(),
        ));
    }

    // Prefer exact BitTorrent v1 info-hash from librqbit when bytes are valid v1 metainfo.
    let exact_hash = librqbit::torrent_from_bytes::<Vec<u8>>(data)
        .ok()
        .map(|meta| meta.info_hash.as_string())
        .unwrap_or(info_hash);

    Ok(TorrentMetadata {
        name,
        info_hash: exact_hash,
        total_size,
        files,
    })
}

pub fn inspect_torrent_file(path: &Path) -> Result<TorrentMetadata, DownloadError> {
    let bytes = fs::read(path)?;
    inspect_torrent_bytes(&bytes)
}

pub struct TorrentEngine {
    session: Arc<Session>,
}

impl TorrentEngine {
    pub async fn new(
        output_dir: PathBuf,
        enable_dht: bool,
        upload_limit_bps: Option<u64>,
        download_limit_bps: Option<u64>,
    ) -> Result<Self, DownloadError> {
        fs::create_dir_all(&output_dir)?;
        let limits = LimitsConfig {
            upload_bps: upload_limit_bps.and_then(|v| NonZeroU32::new(v.min(u32::MAX as u64) as u32)),
            download_bps: download_limit_bps
                .and_then(|v| NonZeroU32::new(v.min(u32::MAX as u64) as u32)),
        };
        let opts = SessionOptions {
            disable_dht: !enable_dht,
            disable_dht_persistence: true,
            fastresume: false,
            ratelimits: limits,
            ..Default::default()
        };
        let session = Session::new_with_opts(output_dir, opts)
            .await
            .map_err(|e| DownloadError::Protocol(format!("failed to start torrent session: {e}")))?;
        Ok(Self { session })
    }

    /// Downloads a `.torrent` file path or `magnet:` URI with optional selective file indices.
    pub async fn download(
        &self,
        source: &str,
        opts: TorrentOptions,
        events: Option<mpsc::Sender<DownloadEvent>>,
        cancel: CancellationToken,
    ) -> Result<PathBuf, DownloadError> {
        let task_id = uuid::Uuid::new_v4().to_string();
        let add_source = if source.starts_with("magnet:") {
            AddTorrent::from_url(source)
        } else {
            let path = Path::new(source);
            let bytes = fs::read(path)?;
            if let Some(ref selected) = opts.only_files {
                let meta = inspect_torrent_bytes(&bytes)?;
                validate_selected_files(&meta, selected)?;
            }
            AddTorrent::from_bytes(bytes)
        };

        let limits = LimitsConfig {
            upload_bps: opts
                .upload_limit_bps
                .and_then(|v| NonZeroU32::new(v.min(u32::MAX as u64) as u32)),
            download_bps: opts
                .download_limit_bps
                .and_then(|v| NonZeroU32::new(v.min(u32::MAX as u64) as u32)),
        };

        let add_opts = AddTorrentOptions {
            overwrite: true,
            only_files: opts.only_files,
            output_folder: Some(opts.output_dir.to_string_lossy().to_string()),
            ratelimits: limits,
            ..Default::default()
        };

        let handle = match self
            .session
            .add_torrent(add_source, Some(add_opts))
            .await
            .map_err(|e| DownloadError::Protocol(format!("failed to add torrent: {e}")))?
        {
            AddTorrentResponse::Added(_, h) | AddTorrentResponse::AlreadyManaged(_, h) => h,
            AddTorrentResponse::ListOnly(_) => {
                return Err(DownloadError::Protocol(
                    "torrent opened in list-only mode unexpectedly".into(),
                ));
            }
        };

        if let Some(tx) = &events {
            let _ = tx.try_send(DownloadEvent::Started {
                task_id: task_id.clone(),
                source: source.to_string(),
                dest_path: opts.output_dir.clone(),
            });
        }

        // Poll progress until completed or cancelled.
        let mut interval = tokio::time::interval(Duration::from_millis(500));
        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = self.session.pause(&handle).await;
                    return Err(DownloadError::Cancelled);
                }
                _ = interval.tick() => {
                    let stats = handle.stats();
                    let speed_bps = stats
                        .live
                        .as_ref()
                        .map(|l| l.download_speed.mbps * 1_000_000.0 / 8.0)
                        .unwrap_or(0.0);
                    if let Some(tx) = &events {
                        let _ = tx.try_send(DownloadEvent::Progress {
                            task_id: task_id.clone(),
                            downloaded: stats.progress_bytes,
                            total: Some(stats.total_bytes),
                            speed_bps,
                            segments: Vec::new(),
                        });
                    }
                    if stats.finished {
                        if let Some(tx) = &events {
                            let _ = tx.try_send(DownloadEvent::Completed {
                                task_id: task_id.clone(),
                                output_path: opts.output_dir.clone(),
                                total_bytes: stats.total_bytes,
                                sha256: String::new(),
                                blake3: String::new(),
                            });
                        }
                        return Ok(opts.output_dir);
                    }
                }
            }
        }
    }

    pub async fn stop(&self) {
        self.session.stop().await;
    }
}

// --- Minimal, zero-panic Bencode decoder for offline `.torrent` inspection ---

#[derive(Debug)]
enum BValue<'a> {
    Int(i64),
    Bytes(&'a [u8]),
    List(Vec<BValue<'a>>),
    Dict(Vec<(&'a [u8], BValue<'a>)>),
}

fn decode_bencode(data: &[u8], pos: usize) -> Result<(BValue<'_>, usize), DownloadError> {
    let &byte = data
        .get(pos)
        .ok_or_else(|| DownloadError::Protocol("unexpected EOF in bencode".into()))?;
    match byte {
        b'i' => {
            let end = data[pos + 1..]
                .iter()
                .position(|&b| b == b'e')
                .ok_or_else(|| DownloadError::Protocol("unterminated bencode int".into()))?
                + pos
                + 1;
            let num_str = std::str::from_utf8(&data[pos + 1..end])
                .map_err(|_| DownloadError::Protocol("invalid utf8 in bencode int".into()))?;
            let val = num_str
                .parse::<i64>()
                .map_err(|_| DownloadError::Protocol("invalid bencode integer".into()))?;
            Ok((BValue::Int(val), end + 1))
        }
        b'l' => {
            let mut cur = pos + 1;
            let mut items = Vec::new();
            loop {
                let &next = data
                    .get(cur)
                    .ok_or_else(|| DownloadError::Protocol("unterminated bencode list".into()))?;
                if next == b'e' {
                    return Ok((BValue::List(items), cur + 1));
                }
                let (val, new_pos) = decode_bencode(data, cur)?;
                items.push(val);
                cur = new_pos;
            }
        }
        b'd' => {
            let mut cur = pos + 1;
            let mut items = Vec::new();
            loop {
                let &next = data
                    .get(cur)
                    .ok_or_else(|| DownloadError::Protocol("unterminated bencode dict".into()))?;
                if next == b'e' {
                    return Ok((BValue::Dict(items), cur + 1));
                }
                let (key_val, after_key) = decode_bencode(data, cur)?;
                let key = match key_val {
                    BValue::Bytes(b) => b,
                    _ => return Err(DownloadError::Protocol("bencode dict key must be bytes".into())),
                };
                let (val, after_val) = decode_bencode(data, after_key)?;
                items.push((key, val));
                cur = after_val;
            }
        }
        b'0'..=b'9' => {
            let colon = data[pos..]
                .iter()
                .position(|&b| b == b':')
                .ok_or_else(|| DownloadError::Protocol("missing ':' in bencode bytes".into()))?
                + pos;
            let len_str = std::str::from_utf8(&data[pos..colon])
                .map_err(|_| DownloadError::Protocol("invalid utf8 in bencode length".into()))?;
            let len = len_str
                .parse::<usize>()
                .map_err(|_| DownloadError::Protocol("invalid bencode byte length".into()))?;
            let start = colon + 1;
            let end = start
                .checked_add(len)
                .ok_or_else(|| DownloadError::Protocol("bencode length overflow".into()))?;
            if end > data.len() {
                return Err(DownloadError::Protocol("bencode byte string out of bounds".into()));
            }
            Ok((BValue::Bytes(&data[start..end]), end))
        }
        _ => Err(DownloadError::Protocol(format!(
            "unexpected bencode token 0x{byte:02x} at offset {pos}"
        ))),
    }
}

fn find_dict_value_span(data: &[u8], target_key: &str) -> Option<(usize, usize)> {
    if data.first()? != &b'd' {
        return None;
    }
    let mut cur = 1usize;
    loop {
        if *data.get(cur)? == b'e' {
            return None;
        }
        let (key_val, val_start) = decode_bencode(data, cur).ok()?;
        let (_, val_end) = decode_bencode(data, val_start).ok()?;
        if let BValue::Bytes(k) = key_val {
            if k == target_key.as_bytes() {
                return Some((val_start, val_end));
            }
        }
        cur = val_end;
    }
}

fn get_val<'a>(dict: &'a [(&'a [u8], BValue<'a>)], key: &[u8]) -> Option<&'a BValue<'a>> {
    dict.iter().find(|(k, _)| *k == key).map(|(_, v)| v)
}

fn get_str(dict: &[(&[u8], BValue<'_>)], key: &[u8]) -> Option<String> {
    match get_val(dict, key)? {
        BValue::Bytes(b) => Some(String::from_utf8_lossy(b).to_string()),
        _ => None,
    }
}

fn get_int(dict: &[(&[u8], BValue<'_>)], key: &[u8]) -> Option<i64> {
    match get_val(dict, key)? {
        BValue::Int(i) => Some(*i),
        _ => None,
    }
}
