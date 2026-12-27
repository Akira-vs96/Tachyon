use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use tokio::sync::{mpsc, Semaphore};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::error::DownloadError;
use crate::events::DownloadEvent;
use crate::http::{download_http, DownloadOptions, DownloadOutput};

#[derive(Debug, Clone)]
pub struct BatchOptions {
    pub output_dir: PathBuf,
    pub max_concurrent_files: usize,
    pub preserve_structure: bool,
    pub connections_per_file: usize,
    pub speed_limit_bps: Option<u64>,
}

impl Default for BatchOptions {
    fn default() -> Self {
        Self {
            output_dir: core_state::AppConfig::default_download_dir(),
            max_concurrent_files: 3,
            preserve_structure: false,
            connections_per_file: 8,
            speed_limit_bps: None,
        }
    }
}

#[derive(Debug)]
pub struct BatchDownloadResult {
    pub url: String,
    pub result: Result<DownloadOutput, DownloadError>,
}

pub fn parse_batch_urls(input: &str) -> Vec<String> {
    input
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(ToOwned::to_owned)
        .collect()
}

pub fn url_to_relative_path(raw_url: &str) -> Result<PathBuf, DownloadError> {
    let parsed = Url::parse(raw_url)?;
    let path = parsed.path().trim_start_matches('/');
    let mut safe = PathBuf::new();
    for comp in Path::new(path).components() {
        if let Component::Normal(seg) = comp {
            let s = seg.to_string_lossy();
            if !s.is_empty() && s != "." && s != ".." {
                safe.push(seg);
            }
        }
    }
    if safe.as_os_str().is_empty() {
        safe.push("download.bin");
    }
    Ok(safe)
}

pub async fn download_batch(
    urls: Vec<String>,
    opts: BatchOptions,
    events: Option<mpsc::Sender<DownloadEvent>>,
    cancel: CancellationToken,
) -> Vec<BatchDownloadResult> {
    let concurrency = opts.max_concurrent_files.max(1);
    let sem = Arc::new(Semaphore::new(concurrency));
    let mut handles = Vec::with_capacity(urls.len());

    for url in urls {
        let sem = sem.clone();
        let opts = opts.clone();
        let events = events.clone();
        let cancel = cancel.clone();

        handles.push(tokio::spawn(async move {
            let _permit = match sem.acquire_owned().await {
                Ok(p) => p,
                Err(_) => {
                    return BatchDownloadResult {
                        url,
                        result: Err(DownloadError::Cancelled),
                    };
                }
            };

            let dest_path = if opts.preserve_structure {
                match url_to_relative_path(&url) {
                    Ok(rel) => Some(opts.output_dir.join(rel)),
                    Err(e) => {
                        return BatchDownloadResult {
                            url,
                            result: Err(e),
                        };
                    }
                }
            } else {
                None
            };

            let dl_opts = DownloadOptions {
                output_dir: opts.output_dir.clone(),
                output_path: dest_path,
                connections: opts.connections_per_file,
                speed_limit_bps: opts.speed_limit_bps,
                ..DownloadOptions::default()
            };

            let result = download_http(&url, dl_opts, events, cancel).await;
            BatchDownloadResult { url, result }
        }));
    }

    let mut out = Vec::with_capacity(handles.len());
    for handle in handles {
        match handle.await {
            Ok(item) => out.push(item),
            Err(e) => out.push(BatchDownloadResult {
                url: String::new(),
                result: Err(DownloadError::Protocol(format!("batch task join error: {e}"))),
            }),
        }
    }
    out
}
