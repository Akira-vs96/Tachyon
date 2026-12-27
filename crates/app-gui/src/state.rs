use std::collections::HashMap;
use std::sync::Arc;

use core_netboost::{LocalProxyHandle, ProcessWatcher, WarpController};
use core_state::{AppConfig, SegmentState, StateStore};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuiTransferItem {
    pub id: String,
    pub source: String,
    pub kind: String,
    pub filename: String,
    pub dest_path: String,
    pub total_size: Option<u64>,
    pub downloaded: u64,
    pub status: String,
    pub speed_bps: f64,
    pub connections: usize,
    pub supports_ranges: bool,
    pub sha256: Option<String>,
    pub blake3: Option<String>,
    pub work_steals: usize,
    pub segments: Vec<SegmentState>,
    pub error_message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvironmentStatus {
    pub warp_installed: bool,
    pub warp_status: String,
    pub yt_dlp: bool,
    pub ffmpeg: bool,
    pub proxy_addr: Option<String>,
    pub proxy_rx_bytes: u64,
    pub proxy_tx_bytes: u64,
    pub proxy_requests: u64,
    pub split_tunnel_hosts: Vec<String>,
    pub db_ready: bool,
}

pub struct GuiState {
    pub config: AppConfig,
    pub store: Option<StateStore>,
    pub transfers: Mutex<HashMap<String, GuiTransferItem>>,
    pub cancel_tokens: Mutex<HashMap<String, CancellationToken>>,
    pub warp: Arc<WarpController>,
    pub proxy: Mutex<Option<LocalProxyHandle>>,
    pub watcher: Mutex<ProcessWatcher>,
}

impl GuiState {
    pub fn init() -> Self {
        let config = match AppConfig::load_or_default() {
            Ok(cfg) => cfg,
            Err(err) => {
                tracing::warn!("failed to load config, using defaults: {err}");
                AppConfig::default()
            }
        };
        let store = match AppConfig::default_db_path() {
            Ok(path) => match StateStore::open(&path) {
                Ok(st) => {
                    tracing::info!(db_path = %path.display(), "opened SQLite state store");
                    Some(st)
                }
                Err(err) => {
                    tracing::error!(db_path = %path.display(), "failed to open SQLite state store: {err}");
                    None
                }
            },
            Err(err) => {
                tracing::error!("failed to resolve SQLite state store path: {err}");
                None
            }
        };

        let mut initial_transfers = HashMap::new();
        if let Some(st) = &store {
            if let Ok(rows) = st.list_downloads() {
                for row in rows {
                    initial_transfers.insert(
                        row.id.clone(),
                        GuiTransferItem {
                            id: row.id,
                            source: row.source,
                            kind: row.kind.as_str().to_string(),
                            filename: row.filename,
                            dest_path: row.dest_path.display().to_string(),
                            total_size: row.total_size,
                            downloaded: row.downloaded,
                            status: row.status.as_str().to_string(),
                            speed_bps: 0.0,
                            connections: row.connections,
                            supports_ranges: row.supports_ranges,
                            sha256: row.sha256,
                            blake3: row.blake3,
                            work_steals: 0,
                            segments: Vec::new(),
                            error_message: row.error_message,
                        },
                    );
                }
            }
        }

        Self {
            config,
            store,
            transfers: Mutex::new(initial_transfers),
            cancel_tokens: Mutex::new(HashMap::new()),
            warp: Arc::new(WarpController::system()),
            proxy: Mutex::new(None),
            watcher: Mutex::new(ProcessWatcher::new()),
        }
    }
}
