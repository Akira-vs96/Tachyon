#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod archive;
pub mod checksum;
pub mod error;
pub mod security;
pub mod staging;

pub use archive::{detect_format, extract_archive, ArchiveFormat};
pub use checksum::{compute_blake3, compute_sha256, verify_checksum};
pub use error::ExtractError;
pub use security::sanitize_entry_path;
pub use staging::{extract_atomic, ExtractionResult};
