#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod batch;
pub mod error;
pub mod events;
pub mod http;
pub mod io_util;
pub mod ratelimit;

pub use batch::{parse_batch_urls, url_to_relative_path, BatchDownloadResult, BatchOptions};
pub use error::DownloadError;
pub use events::DownloadEvent;
pub use http::{
    download_http, probe_url, DownloadOptions, DownloadOutput, ProbeInfo, SegmentPool,
};
pub use ratelimit::RateLimiter;
