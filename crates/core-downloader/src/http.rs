use std::fs::{self, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::Utc;
use core_state::{
    ChecksumSpec, DownloadKind, DownloadStatus, DownloadTask, SegmentState, StateStore,
};
use futures_util::StreamExt;
use reqwest::header::{ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, ETAG, RANGE};
use reqwest::{Client, StatusCode};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::error::DownloadError;
use crate::events::DownloadEvent;
use crate::io_util::PositionedFile;
use crate::ratelimit::RateLimiter;

const DEFAULT_MIN_SEGMENT_SIZE: u64 = 256 * 1024;
const DEFAULT_MAX_RETRIES: usize = 5;
const DEFAULT_BASE_BACKOFF_MS: u64 = 150;

#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub output_dir: PathBuf,
    pub output_path: Option<PathBuf>,
    pub connections: usize,
    pub min_segment_size: u64,
    pub speed_limit_bps: Option<u64>,
    pub expected_checksum: Option<ChecksumSpec>,
    pub max_retries: usize,
    pub base_backoff_ms: u64,
    pub task_id: Option<String>,
    pub store: Option<StateStore>,
    pub user_agent: String,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            output_dir: core_state::AppConfig::default_download_dir(),
            output_path: None,
            connections: 16,
            min_segment_size: DEFAULT_MIN_SEGMENT_SIZE,
            speed_limit_bps: None,
            expected_checksum: None,
            max_retries: DEFAULT_MAX_RETRIES,
            base_backoff_ms: DEFAULT_BASE_BACKOFF_MS,
            task_id: None,
            store: None,
            user_agent: "Tachyon/0.1".to_string(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ProbeInfo {
    pub total_size: Option<u64>,
    pub supports_ranges: bool,
    pub filename: String,
    pub etag: Option<String>,
}

#[derive(Debug, Clone)]
pub struct DownloadOutput {
    pub task_id: String,
    pub output_path: PathBuf,
    pub total_bytes: u64,
    pub sha256: String,
    pub blake3: String,
    pub work_steals: usize,
    pub used_multi_segment: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SidecarMeta {
    url: String,
    total_size: u64,
    etag: Option<String>,
    segments: Vec<SegmentState>,
}

pub(crate) struct LiveSegment {
    id: usize,
    start: u64,
    current: AtomicU64,
    end: AtomicU64,
    done: AtomicBool,
    stolen_from: Option<usize>,
}

impl LiveSegment {
    fn snapshot(&self) -> SegmentState {
        SegmentState {
            id: self.id,
            start: self.start,
            current: self.current.load(Ordering::Acquire),
            end: self.end.load(Ordering::Acquire),
            done: self.done.load(Ordering::Acquire),
            stolen_from: self.stolen_from,
        }
    }
}

#[derive(Clone)]
pub struct SegmentPool {
    inner: Arc<Mutex<Vec<Arc<LiveSegment>>>>,
}

impl SegmentPool {
    pub fn from_total(total_size: u64, connections: usize, min_segment_size: u64) -> Self {
        let min_seg = min_segment_size.max(1);
        let max_by_size = (total_size / min_seg).max(1) as usize;
        let count = connections.clamp(1, 32).min(max_by_size);
        let chunk = total_size / count as u64;
        let mut segs = Vec::with_capacity(count);
        for i in 0..count {
            let start = i as u64 * chunk;
            let end = if i + 1 == count {
                total_size
            } else {
                start + chunk
            };
            segs.push(Arc::new(LiveSegment {
                id: i,
                start,
                current: AtomicU64::new(start),
                end: AtomicU64::new(end),
                done: AtomicBool::new(start >= end),
                stolen_from: None,
            }));
        }
        Self {
            inner: Arc::new(Mutex::new(segs)),
        }
    }

    pub fn from_saved(saved: Vec<SegmentState>) -> Self {
        let segs = saved
            .into_iter()
            .map(|s| {
                Arc::new(LiveSegment {
                    id: s.id,
                    start: s.start,
                    current: AtomicU64::new(s.current),
                    end: AtomicU64::new(s.end),
                    done: AtomicBool::new(s.done || s.current >= s.end),
                    stolen_from: s.stolen_from,
                })
            })
            .collect();
        Self {
            inner: Arc::new(Mutex::new(segs)),
        }
    }

    pub(crate) fn initial_segments(&self) -> Vec<Arc<LiveSegment>> {
        self.inner
            .lock()
            .map(|v| v.clone())
            .unwrap_or_default()
    }

    pub fn snapshot(&self) -> Vec<SegmentState> {
        self.inner
            .lock()
            .map(|v| v.iter().map(|s| s.snapshot()).collect())
            .unwrap_or_default()
    }

    /// Steals the upper half of the active segment with the largest remaining byte range.
    /// Lowers the victim's `end` BEFORE exposing the new segment to guarantee zero duplicate ownership.
    pub(crate) fn steal_work(&self, min_split_bytes: u64) -> Option<(usize, Arc<LiveSegment>, u64)> {
        let mut segs = self.inner.lock().ok()?;
        let min_split = min_split_bytes.max(1);

        let mut best: Option<(usize, u64, u64, u64)> = None;
        for seg in segs.iter() {
            if seg.done.load(Ordering::Acquire) {
                continue;
            }
            let cur = seg.current.load(Ordering::Acquire);
            let end = seg.end.load(Ordering::Acquire);
            let remaining = end.saturating_sub(cur);
            if remaining >= min_split.saturating_mul(2) {
                match best {
                    None => best = Some((seg.id, cur, end, remaining)),
                    Some((_, _, _, best_rem)) if remaining > best_rem => {
                        best = Some((seg.id, cur, end, remaining));
                    }
                    _ => {}
                }
            }
        }

        let (victim_id, cur, old_end, remaining) = best?;
        let mid = cur + remaining / 2;
        let victim = segs.iter().find(|s| s.id == victim_id)?;

        // Shrink victim end first (Release ordering).
        victim.end.store(mid, Ordering::Release);

        // Re-check victim's cursor in case it raced past `mid` before our store became visible.
        let new_cur = victim.current.load(Ordering::Acquire);
        if new_cur >= mid {
            victim.end.store(old_end, Ordering::Release);
            return None;
        }

        let new_id = segs.len();
        let new_seg = Arc::new(LiveSegment {
            id: new_id,
            start: mid,
            current: AtomicU64::new(mid),
            end: AtomicU64::new(old_end),
            done: AtomicBool::new(false),
            stolen_from: Some(victim_id),
        });
        segs.push(new_seg.clone());
        Some((victim_id, new_seg, mid))
    }
}

pub fn build_http_client(user_agent: &str) -> Result<Client, DownloadError> {
    let client = Client::builder()
        .user_agent(user_agent)
        .tcp_nodelay(true)
        .pool_max_idle_per_host(32)
        .connect_timeout(Duration::from_secs(15))
        .build()?;
    Ok(client)
}

fn filename_from_headers_or_url(headers: &reqwest::header::HeaderMap, raw_url: &str) -> String {
    if let Some(val) = headers.get(CONTENT_DISPOSITION).and_then(|v| v.to_str().ok()) {
        for part in val.split(';') {
            let trimmed = part.trim();
            if let Some(rest) = trimmed.strip_prefix("filename=") {
                let cleaned = rest.trim_matches('"').trim_matches('\'').trim();
                if let Some(name) = Path::new(cleaned).file_name().and_then(|n| n.to_str()) {
                    if !name.is_empty() {
                        return name.to_string();
                    }
                }
            }
        }
    }
    if let Ok(parsed) = Url::parse(raw_url) {
        if let Some(seg) = parsed.path_segments().and_then(|mut s| s.next_back()) {
            if !seg.is_empty() {
                return seg.to_string();
            }
        }
    }
    "download.bin".to_string()
}

fn parse_content_range_total(val: &str) -> Option<u64> {
    // Format: "bytes 0-0/12345" or "bytes */12345"
    let slash = val.rfind('/')?;
    let total_str = val[slash + 1..].trim();
    if total_str == "*" {
        return None;
    }
    total_str.parse::<u64>().ok()
}

pub async fn probe_url(client: &Client, url: &str) -> Result<ProbeInfo, DownloadError> {
    let head_res = client.head(url).send().await;
    if let Ok(resp) = head_res {
        let status = resp.status();
        if status.is_success() {
            let headers = resp.headers();
            let total_size = headers
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|s| s.parse::<u64>().ok());
            let supports_ranges = headers
                .get(ACCEPT_RANGES)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.eq_ignore_ascii_case("bytes"))
                .unwrap_or(false);
            let etag = headers
                .get(ETAG)
                .and_then(|v| v.to_str().ok())
                .map(ToOwned::to_owned);
            let filename = filename_from_headers_or_url(headers, url);

            if total_size.is_some() && supports_ranges {
                return Ok(ProbeInfo {
                    total_size,
                    supports_ranges,
                    filename,
                    etag,
                });
            }
            // Fall through to Range GET check if HEAD did not advertise Accept-Ranges.
        } else if status != StatusCode::METHOD_NOT_ALLOWED && status != StatusCode::NOT_IMPLEMENTED {
            return Err(DownloadError::HttpStatus {
                status: status.as_u16(),
                message: format!("HEAD request failed for {url}"),
            });
        }
    }

    // Fallback probe: GET with Range: bytes=0-0
    let resp = client.get(url).header(RANGE, "bytes=0-0").send().await?;
    let status = resp.status();
    if status == StatusCode::PARTIAL_CONTENT {
        let headers = resp.headers();
        let total_size = headers
            .get(CONTENT_RANGE)
            .and_then(|v| v.to_str().ok())
            .and_then(parse_content_range_total);
        let etag = headers
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let filename = filename_from_headers_or_url(headers, url);
        return Ok(ProbeInfo {
            total_size,
            supports_ranges: total_size.is_some(),
            filename,
            etag,
        });
    }

    if status.is_success() {
        let headers = resp.headers();
        let total_size = headers
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok());
        let etag = headers
            .get(ETAG)
            .and_then(|v| v.to_str().ok())
            .map(ToOwned::to_owned);
        let filename = filename_from_headers_or_url(headers, url);
        return Ok(ProbeInfo {
            total_size,
            supports_ranges: false,
            filename,
            etag,
        });
    }

    Err(DownloadError::HttpStatus {
        status: status.as_u16(),
        message: format!("GET probe failed for {url}"),
    })
}

fn sidecar_path_for(dest_path: &Path) -> PathBuf {
    let mut os = dest_path.as_os_str().to_os_string();
    os.push(".tachyon.meta.json");
    PathBuf::from(os)
}

fn part_path_for(dest_path: &Path) -> PathBuf {
    let mut os = dest_path.as_os_str().to_os_string();
    os.push(".tachyon.part");
    PathBuf::from(os)
}

fn save_sidecar(path: &Path, meta: &SidecarMeta) {
    if let Ok(json) = serde_json::to_string_pretty(meta) {
        let _ = fs::write(path, json);
    }
}

fn load_sidecar(path: &Path) -> Option<SidecarMeta> {
    let content = fs::read_to_string(path).ok()?;
    serde_json::from_str(&content).ok()
}

fn emit(tx: &Option<mpsc::Sender<DownloadEvent>>, event: DownloadEvent) {
    if let Some(sender) = tx {
        let _ = sender.try_send(event);
    }
}

pub fn hash_file_dual(path: &Path) -> Result<(String, String, u64), DownloadError> {
    let mut file = fs::File::open(path)?;
    let mut sha = Sha256::new();
    let mut b3 = blake3::Hasher::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sha.update(&buf[..n]);
        b3.update(&buf[..n]);
        total += n as u64;
    }
    Ok((
        hex::encode(sha.finalize()),
        b3.finalize().to_hex().to_string(),
        total,
    ))
}

fn verify_checksum_spec(
    spec: Option<&ChecksumSpec>,
    sha256: &str,
    blake3_hex: &str,
) -> Result<(), DownloadError> {
    let Some(expected) = spec else {
        return Ok(());
    };
    match expected {
        ChecksumSpec::Sha256(exp) => {
            if !sha256.eq_ignore_ascii_case(exp.trim()) {
                return Err(DownloadError::ChecksumMismatch {
                    algo: "sha256".into(),
                    expected: exp.trim().to_ascii_lowercase(),
                    actual: sha256.to_ascii_lowercase(),
                });
            }
        }
        ChecksumSpec::Blake3(exp) => {
            if !blake3_hex.eq_ignore_ascii_case(exp.trim()) {
                return Err(DownloadError::ChecksumMismatch {
                    algo: "blake3".into(),
                    expected: exp.trim().to_ascii_lowercase(),
                    actual: blake3_hex.to_ascii_lowercase(),
                });
            }
        }
    }
    Ok(())
}

pub async fn download_http(
    url: &str,
    opts: DownloadOptions,
    events: Option<mpsc::Sender<DownloadEvent>>,
    cancel: CancellationToken,
) -> Result<DownloadOutput, DownloadError> {
    let client = build_http_client(&opts.user_agent)?;
    let task_id = opts
        .task_id
        .clone()
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    let probe = probe_url(&client, url).await?;
    let dest_path = opts
        .output_path
        .clone()
        .unwrap_or_else(|| opts.output_dir.join(&probe.filename));

    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let part_path = part_path_for(&dest_path);
    let sidecar_path = sidecar_path_for(&dest_path);

    let connections = if probe.supports_ranges && probe.total_size.unwrap_or(0) > 0 {
        let total = probe.total_size.unwrap_or(0);
        let max_by_size = (total / opts.min_segment_size.max(1)).max(1) as usize;
        opts.connections.clamp(1, 32).min(max_by_size)
    } else {
        1
    };

    let mut task = DownloadTask::new(url, DownloadKind::Http, &probe.filename, dest_path.clone(), connections);
    task.id = task_id.clone();
    task.total_size = probe.total_size;
    task.supports_ranges = probe.supports_ranges;
    task.etag = probe.etag.clone();
    task.status = DownloadStatus::Downloading;

    if let Some(store) = &opts.store {
        let _ = store.upsert_download(&task);
    }

    emit(
        &events,
        DownloadEvent::Started {
            task_id: task_id.clone(),
            source: url.to_string(),
            dest_path: dest_path.clone(),
        },
    );
    emit(
        &events,
        DownloadEvent::Probed {
            task_id: task_id.clone(),
            total_size: probe.total_size,
            supports_ranges: probe.supports_ranges,
            filename: probe.filename.clone(),
            connections,
        },
    );

    let limiter = RateLimiter::new(opts.speed_limit_bps);
    let mut work_steals = 0usize;
    let used_multi_segment = probe.supports_ranges && probe.total_size.is_some() && connections > 1;

    let result = if probe.supports_ranges {
        if let Some(total_size) = probe.total_size {
            download_segmented(
                &client,
                url,
                &task,
                total_size,
                &part_path,
                &sidecar_path,
                &opts,
                &limiter,
                &events,
                &cancel,
                &mut work_steals,
            )
            .await
        } else {
            download_single_stream(
                &client,
                url,
                &task_id,
                probe.total_size,
                &part_path,
                &opts,
                &limiter,
                &events,
                &cancel,
            )
            .await
        }
    } else {
        download_single_stream(
            &client,
            url,
            &task_id,
            probe.total_size,
            &part_path,
            &opts,
            &limiter,
            &events,
            &cancel,
        )
        .await
    };

    if let Err(err) = result {
        task.status = if matches!(err, DownloadError::Cancelled) {
            DownloadStatus::Cancelled
        } else if matches!(err, DownloadError::Paused) {
            DownloadStatus::Paused
        } else {
            DownloadStatus::Failed
        };
        task.error_message = Some(err.to_string());
        task.updated_at = Utc::now();
        if let Some(store) = &opts.store {
            let _ = store.upsert_download(&task);
        }
        emit(
            &events,
            DownloadEvent::Failed {
                task_id: task_id.clone(),
                error: err.to_string(),
            },
        );
        return Err(err);
    }

    emit(
        &events,
        DownloadEvent::StatusChanged {
            task_id: task_id.clone(),
            status: DownloadStatus::Verifying,
        },
    );

    let (sha256, blake3_hex, total_bytes) = hash_file_dual(&part_path)?;
    if let Err(err) = verify_checksum_spec(opts.expected_checksum.as_ref(), &sha256, &blake3_hex) {
        let _ = fs::remove_file(&part_path);
        let _ = fs::remove_file(&sidecar_path);
        return Err(err);
    }

    if dest_path.exists() {
        let _ = fs::remove_file(&dest_path);
    }
    fs::rename(&part_path, &dest_path)?;
    let _ = fs::remove_file(&sidecar_path);

    task.downloaded = total_bytes;
    task.total_size = Some(total_bytes);
    task.status = DownloadStatus::Completed;
    task.sha256 = Some(sha256.clone());
    task.blake3 = Some(blake3_hex.clone());
    task.error_message = None;
    task.updated_at = Utc::now();
    if let Some(store) = &opts.store {
        let _ = store.upsert_download(&task);
    }

    emit(
        &events,
        DownloadEvent::Completed {
            task_id: task_id.clone(),
            output_path: dest_path.clone(),
            total_bytes,
            sha256: sha256.clone(),
            blake3: blake3_hex.clone(),
        },
    );

    Ok(DownloadOutput {
        task_id,
        output_path: dest_path,
        total_bytes,
        sha256,
        blake3: blake3_hex,
        work_steals,
        used_multi_segment,
    })
}

#[allow(clippy::too_many_arguments)]
async fn download_segmented(
    client: &Client,
    url: &str,
    task: &DownloadTask,
    total_size: u64,
    part_path: &Path,
    sidecar_path: &Path,
    opts: &DownloadOptions,
    limiter: &RateLimiter,
    events: &Option<mpsc::Sender<DownloadEvent>>,
    cancel: &CancellationToken,
    work_steals_out: &mut usize,
) -> Result<(), DownloadError> {
    if total_size == 0 {
        OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(part_path)?;
        return Ok(());
    }

    // Resume from SQLite or sidecar if matching URL, size, and ETag.
    let saved_segments: Option<Vec<SegmentState>> = if part_path.exists() {
        if let Some(store) = &opts.store {
            let db_segs = store.load_segments(&task.id).unwrap_or_default();
            if !db_segs.is_empty() {
                Some(db_segs)
            } else {
                load_sidecar(sidecar_path)
                    .filter(|m| m.url == url && m.total_size == total_size && m.etag == task.etag)
                    .map(|m| m.segments)
            }
        } else {
            load_sidecar(sidecar_path)
                .filter(|m| m.url == url && m.total_size == total_size && m.etag == task.etag)
                .map(|m| m.segments)
        }
    } else {
        None
    };

    let pool = match saved_segments {
        Some(segs) => SegmentPool::from_saved(segs),
        None => SegmentPool::from_total(total_size, task.connections, opts.min_segment_size),
    };

    let file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(part_path)?;
    let pfile = PositionedFile::new(file);
    pfile.set_len(total_size)?;

    let initial_segs = pool.initial_segments();
    let worker_count = initial_segs.len().min(task.connections.max(1));
    let initial_downloaded: u64 = initial_segs
        .iter()
        .map(|s| s.current.load(Ordering::Acquire).saturating_sub(s.start))
        .sum();
    let downloaded_total = Arc::new(AtomicU64::new(initial_downloaded));
    let steal_counter = Arc::new(AtomicU64::new(0));
    let start_time = Instant::now();

    // Persist progress periodically in background task.
    let persist_cancel = cancel.child_token();
    let persist_cancel_task = persist_cancel.clone();
    let persist_pool = pool.clone();
    let persist_dl = downloaded_total.clone();
    let persist_events = events.clone();
    let persist_store = opts.store.clone();
    let persist_task_id = task.id.clone();
    let persist_url = url.to_string();
    let persist_etag = task.etag.clone();
    let persist_sidecar = sidecar_path.to_path_buf();
    let persist_handle = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(200));
        loop {
            tokio::select! {
                _ = persist_cancel_task.cancelled() => break,
                _ = interval.tick() => {
                    let snap = persist_pool.snapshot();
                    let dl = persist_dl.load(Ordering::Acquire);
                    let elapsed = start_time.elapsed().as_secs_f64().max(0.001);
                    let speed_bps = dl.saturating_sub(initial_downloaded) as f64 / elapsed;
                    if let Some(st) = &persist_store {
                        let _ = st.save_segments(&persist_task_id, &snap);
                    }
                    save_sidecar(&persist_sidecar, &SidecarMeta {
                        url: persist_url.clone(),
                        total_size,
                        etag: persist_etag.clone(),
                        segments: snap.clone(),
                    });
                    emit(&persist_events, DownloadEvent::Progress {
                        task_id: persist_task_id.clone(),
                        downloaded: dl,
                        total: Some(total_size),
                        speed_bps,
                        segments: snap,
                    });
                }
            }
        }
    });

    // Queue of segments for workers to pick up initially.
    let pending = Arc::new(Mutex::new(
        initial_segs
            .into_iter()
            .filter(|s| !s.done.load(Ordering::Acquire))
            .collect::<Vec<_>>(),
    ));

    let mut handles = Vec::with_capacity(worker_count);
    for _ in 0..worker_count {
        let client = client.clone();
        let url = url.to_string();
        let pfile = pfile.clone();
        let pool = pool.clone();
        let pending = pending.clone();
        let limiter = limiter.clone();
        let events = events.clone();
        let cancel = cancel.clone();
        let downloaded_total = downloaded_total.clone();
        let steal_counter = steal_counter.clone();
        let task_id = task.id.clone();
        let max_retries = opts.max_retries;
        let base_backoff_ms = opts.base_backoff_ms;
        let min_split = opts.min_segment_size.max(1);

        handles.push(tokio::spawn(async move {
            loop {
                if cancel.is_cancelled() {
                    return Err(DownloadError::Cancelled);
                }

                let next_seg = pending
                    .lock()
                    .ok()
                    .and_then(|mut q| q.pop());

                let seg = match next_seg {
                    Some(s) => s,
                    None => match pool.steal_work(min_split) {
                        Some((from_seg, new_seg, split_offset)) => {
                            steal_counter.fetch_add(1, Ordering::Relaxed);
                            emit(
                                &events,
                                DownloadEvent::WorkStolen {
                                    task_id: task_id.clone(),
                                    from_segment: from_seg,
                                    new_segment: new_seg.id,
                                    split_offset,
                                },
                            );
                            new_seg
                        }
                        None => return Ok(()),
                    },
                };

                fetch_segment_with_retry(
                    &client,
                    &url,
                    &seg,
                    &pfile,
                    &limiter,
                    &downloaded_total,
                    &cancel,
                    max_retries,
                    base_backoff_ms,
                )
                .await?;
            }
        }));
    }

    let mut first_err: Option<DownloadError> = None;
    for h in handles {
        match h.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
            Err(e) => {
                if first_err.is_none() {
                    first_err = Some(DownloadError::Protocol(format!("worker join error: {e}")));
                }
            }
        }
    }

    persist_cancel.cancel();
    let _ = persist_handle.await;

    // Save final snapshot on exit (critical for pause/resume).
    let final_snap = pool.snapshot();
    if let Some(store) = &opts.store {
        let _ = store.save_segments(&task.id, &final_snap);
    }

    if let Some(err) = first_err {
        save_sidecar(
            sidecar_path,
            &SidecarMeta {
                url: url.to_string(),
                total_size,
                etag: task.etag.clone(),
                segments: final_snap,
            },
        );
        return Err(err);
    }

    pfile.sync_all()?;
    *work_steals_out = steal_counter.load(Ordering::Acquire) as usize;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn fetch_segment_with_retry(
    client: &Client,
    url: &str,
    seg: &Arc<LiveSegment>,
    pfile: &PositionedFile,
    limiter: &RateLimiter,
    downloaded_total: &AtomicU64,
    cancel: &CancellationToken,
    max_retries: usize,
    base_backoff_ms: u64,
) -> Result<(), DownloadError> {
    let mut attempt = 0usize;

    loop {
        if cancel.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }

        let start = seg.current.load(Ordering::Acquire);
        let end = seg.end.load(Ordering::Acquire);
        if start >= end {
            seg.done.store(true, Ordering::Release);
            return Ok(());
        }

        let range_header = format!("bytes={start}-{}", end - 1);
        let send_res = client.get(url).header(RANGE, range_header).send().await;

        let attempt_err = match send_res {
            Ok(resp) => {
                let status = resp.status();
                if status == StatusCode::PARTIAL_CONTENT || status == StatusCode::OK {
                    let mut stream = resp.bytes_stream();
                    let mut stream_err: Option<DownloadError> = None;

                    while let Some(chunk_res) = tokio::select! {
                        _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
                        item = stream.next() => item,
                    } {
                        match chunk_res {
                            Ok(chunk) => {
                                let cur = seg.current.load(Ordering::Acquire);
                                let current_end = seg.end.load(Ordering::Acquire);
                                if cur >= current_end {
                                    // Remaining tail was stolen by another worker; finish cleanly.
                                    seg.done.store(true, Ordering::Release);
                                    return Ok(());
                                }
                                let allowed = (current_end - cur).min(chunk.len() as u64) as usize;
                                if allowed == 0 {
                                    seg.done.store(true, Ordering::Release);
                                    return Ok(());
                                }
                                limiter.acquire(allowed).await;
                                pfile.write_all_at(&chunk[..allowed], cur)?;
                                seg.current.store(cur + allowed as u64, Ordering::Release);
                                downloaded_total.fetch_add(allowed as u64, Ordering::Relaxed);

                                if cur + allowed as u64 >= seg.end.load(Ordering::Acquire) {
                                    seg.done.store(true, Ordering::Release);
                                    return Ok(());
                                }
                            }
                            Err(e) => {
                                stream_err = Some(DownloadError::Network(e));
                                break;
                            }
                        }
                    }

                    if let Some(e) = stream_err {
                        e
                    } else if seg.current.load(Ordering::Acquire) >= seg.end.load(Ordering::Acquire)
                    {
                        seg.done.store(true, Ordering::Release);
                        return Ok(());
                    } else {
                        DownloadError::Protocol("server closed stream before segment end".into())
                    }
                } else if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                    DownloadError::HttpStatus {
                        status: status.as_u16(),
                        message: "transient HTTP error".into(),
                    }
                } else {
                    return Err(DownloadError::HttpStatus {
                        status: status.as_u16(),
                        message: format!("unexpected status for range request on {url}"),
                    });
                }
            }
            Err(e) => DownloadError::Network(e),
        };

        attempt += 1;
        if attempt > max_retries {
            return Err(DownloadError::RetriesExhausted {
                attempts: attempt,
                last_error: attempt_err.to_string(),
            });
        }

        let backoff_ms = base_backoff_ms.saturating_mul(1u64 << (attempt - 1).min(6));
        tokio::select! {
            _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
            _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn download_single_stream(
    client: &Client,
    url: &str,
    task_id: &str,
    total_size: Option<u64>,
    part_path: &Path,
    opts: &DownloadOptions,
    limiter: &RateLimiter,
    events: &Option<mpsc::Sender<DownloadEvent>>,
    cancel: &CancellationToken,
) -> Result<(), DownloadError> {
    let mut attempt = 0usize;
    loop {
        if cancel.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }

        let send_res = client.get(url).send().await;
        let last_err = match send_res {
            Ok(resp) => {
                let status = resp.status();
                if !status.is_success() {
                    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
                        DownloadError::HttpStatus {
                            status: status.as_u16(),
                            message: "transient error".into(),
                        }
                    } else {
                        return Err(DownloadError::HttpStatus {
                            status: status.as_u16(),
                            message: format!("GET failed for {url}"),
                        });
                    }
                } else {
                    let mut file = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(true)
                        .open(part_path)?;
                    let mut stream = resp.bytes_stream();
                    let mut downloaded = 0u64;
                    let start_time = Instant::now();
                    let mut last_emit = Instant::now();
                    let mut stream_err: Option<DownloadError> = None;

                    use std::io::Write;
                    while let Some(chunk_res) = tokio::select! {
                        _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
                        item = stream.next() => item,
                    } {
                        match chunk_res {
                            Ok(chunk) => {
                                limiter.acquire(chunk.len()).await;
                                file.write_all(&chunk)?;
                                downloaded += chunk.len() as u64;
                                if last_emit.elapsed() >= Duration::from_millis(150) {
                                    let speed = downloaded as f64
                                        / start_time.elapsed().as_secs_f64().max(0.001);
                                    emit(
                                        events,
                                        DownloadEvent::Progress {
                                            task_id: task_id.to_string(),
                                            downloaded,
                                            total: total_size,
                                            speed_bps: speed,
                                            segments: vec![SegmentState {
                                                id: 0,
                                                start: 0,
                                                current: downloaded,
                                                end: total_size.unwrap_or(downloaded),
                                                done: false,
                                                stolen_from: None,
                                            }],
                                        },
                                    );
                                    last_emit = Instant::now();
                                }
                            }
                            Err(e) => {
                                stream_err = Some(DownloadError::Network(e));
                                break;
                            }
                        }
                    }

                    if let Some(e) = stream_err {
                        e
                    } else {
                        file.sync_all()?;
                        return Ok(());
                    }
                }
            }
            Err(e) => DownloadError::Network(e),
        };

        attempt += 1;
        if attempt > opts.max_retries {
            return Err(DownloadError::RetriesExhausted {
                attempts: attempt,
                last_error: last_err.to_string(),
            });
        }
        let backoff_ms = opts
            .base_backoff_ms
            .saturating_mul(1u64 << (attempt - 1).min(6));
        tokio::select! {
            _ = cancel.cancelled() => return Err(DownloadError::Cancelled),
            _ = tokio::time::sleep(Duration::from_millis(backoff_ms)) => {}
        }
    }
}
