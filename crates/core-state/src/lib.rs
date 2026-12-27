#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod config;
pub mod db;
pub mod error;
pub mod models;

pub use config::AppConfig;
pub use db::StateStore;
pub use error::StateError;
pub use models::{
    BoostSession, ChecksumResult, ChecksumSpec, DownloadKind, DownloadStatus, DownloadTask,
    InstalledPackage, SegmentState, TorrentFileEntry,
};
