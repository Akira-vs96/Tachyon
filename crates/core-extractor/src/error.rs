use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum ExtractError {
    #[error("zip slip path traversal blocked: {entry}")]
    ZipSlip { entry: String },

    #[error("unsupported archive format: {path}")]
    UnsupportedFormat { path: PathBuf },

    #[error("checksum mismatch ({algo}): expected {expected}, got {actual}")]
    ChecksumMismatch {
        algo: String,
        expected: String,
        actual: String,
    },

    #[error("corrupt archive: {0}")]
    CorruptArchive(String),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}
