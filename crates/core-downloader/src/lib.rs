#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod batch;
pub mod error;
pub mod events;
pub mod http;
pub mod io_util;
pub mod ratelimit;
pub mod streaming;
pub mod torrent;
pub mod ytdlp;

pub use batch::{parse_batch_urls, url_to_relative_path, BatchDownloadResult, BatchOptions};
pub use error::DownloadError;
pub use events::DownloadEvent;
pub use http::{
    download_http, probe_url, DownloadOptions, DownloadOutput, ProbeInfo, SegmentPool,
};
pub use ratelimit::RateLimiter;
pub use streaming::{
    download_dash, download_hls, parse_dash_mpd, parse_hls_playlist, DashManifest, HlsPlaylist,
    MediaSegment,
};
pub use torrent::{
    inspect_torrent_bytes, inspect_torrent_file, validate_selected_files, TorrentEngine,
    TorrentMetadata, TorrentOptions,
};
pub use ytdlp::{detect_media_tools, download_with_ytdlp, parse_ytdlp_progress, MediaToolsStatus};
