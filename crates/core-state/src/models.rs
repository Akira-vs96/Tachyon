use std::path::PathBuf;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DownloadKind {
    Http,
    Torrent,
    Magnet,
    Hls,
    Dash,
    YtDlp,
}

impl DownloadKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Http => "http",
            Self::Torrent => "torrent",
            Self::Magnet => "magnet",
            Self::Hls => "hls",
            Self::Dash => "dash",
            Self::YtDlp => "ytdlp",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "torrent" => Self::Torrent,
            "magnet" => Self::Magnet,
            "hls" => Self::Hls,
            "dash" => Self::Dash,
            "ytdlp" => Self::YtDlp,
            _ => Self::Http,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DownloadStatus {
    Queued,
    Probing,
    Downloading,
    Paused,
    Verifying,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Probing => "probing",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Verifying => "verifying",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    pub fn from_db(s: &str) -> Self {
        match s {
            "probing" => Self::Probing,
            "downloading" => Self::Downloading,
            "paused" => Self::Paused,
            "verifying" => Self::Verifying,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Queued,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "algo", content = "expected", rename_all = "snake_case")]
pub enum ChecksumSpec {
    Sha256(String),
    Blake3(String),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChecksumResult {
    pub sha256: String,
    pub blake3: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SegmentState {
    pub id: usize,
    pub start: u64,
    pub current: u64,
    pub end: u64,
    pub done: bool,
    pub stolen_from: Option<usize>,
}

impl SegmentState {
    pub fn remaining(&self) -> u64 {
        self.end.saturating_sub(self.current)
    }

    pub fn downloaded(&self) -> u64 {
        self.current.saturating_sub(self.start)
    }

    pub fn total(&self) -> u64 {
        self.end.saturating_sub(self.start)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DownloadTask {
    pub id: String,
    pub source: String,
    pub kind: DownloadKind,
    pub filename: String,
    pub dest_path: PathBuf,
    pub total_size: Option<u64>,
    pub downloaded: u64,
    pub status: DownloadStatus,
    pub connections: usize,
    pub supports_ranges: bool,
    pub etag: Option<String>,
    pub sha256: Option<String>,
    pub blake3: Option<String>,
    pub error_message: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl DownloadTask {
    pub fn new(
        source: impl Into<String>,
        kind: DownloadKind,
        filename: impl Into<String>,
        dest_path: PathBuf,
        connections: usize,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4().to_string(),
            source: source.into(),
            kind,
            filename: filename.into(),
            dest_path,
            total_size: None,
            downloaded: 0,
            status: DownloadStatus::Queued,
            connections: connections.clamp(1, 32),
            supports_ranges: false,
            etag: None,
            sha256: None,
            blake3: None,
            error_message: None,
            created_at: now,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TorrentFileEntry {
    pub index: usize,
    pub path: String,
    pub size: u64,
    pub selected: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InstalledPackage {
    pub id: String,
    pub name: String,
    pub version: Option<String>,
    pub source: String,
    pub provider: String,
    pub install_path: PathBuf,
    pub bin_paths: Vec<PathBuf>,
    pub shortcut_path: Option<PathBuf>,
    pub sha256: Option<String>,
    pub installed_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BoostSession {
    pub id: String,
    pub target: String,
    pub chosen_route: String,
    pub direct_bps: f64,
    pub boosted_bps: f64,
    pub speedup_pct: f64,
    pub restored_initial_state: bool,
    pub started_at: DateTime<Utc>,
    pub ended_at: Option<DateTime<Utc>>,
}
