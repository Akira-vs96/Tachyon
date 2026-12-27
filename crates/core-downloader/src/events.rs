use std::path::PathBuf;

use core_state::{DownloadStatus, SegmentState};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum DownloadEvent {
    Started {
        task_id: String,
        source: String,
        dest_path: PathBuf,
    },
    Probed {
        task_id: String,
        total_size: Option<u64>,
        supports_ranges: bool,
        filename: String,
        connections: usize,
    },
    Progress {
        task_id: String,
        downloaded: u64,
        total: Option<u64>,
        speed_bps: f64,
        segments: Vec<SegmentState>,
    },
    WorkStolen {
        task_id: String,
        from_segment: usize,
        new_segment: usize,
        split_offset: u64,
    },
    StatusChanged {
        task_id: String,
        status: DownloadStatus,
    },
    Completed {
        task_id: String,
        output_path: PathBuf,
        total_bytes: u64,
        sha256: String,
        blake3: String,
    },
    Failed {
        task_id: String,
        error: String,
    },
}
