use std::fs;
use std::path::{Path, PathBuf};

use core_state::ChecksumSpec;
use uuid::Uuid;

use crate::archive::{detect_format, extract_archive, ArchiveFormat};
use crate::checksum::{compute_sha256, verify_checksum};
use crate::error::ExtractError;

#[derive(Debug, Clone)]
pub struct ExtractionResult {
    pub format: ArchiveFormat,
    pub dest_dir: PathBuf,
    pub files: Vec<PathBuf>,
    pub sha256: String,
}

/// Extracts `archive_path` into a sibling staging directory first, validates checksum if provided,
/// and atomically swaps into `dest_dir`. On any failure, the staging directory is deleted and any
/// pre-existing `dest_dir` stays untouched.
pub fn extract_atomic(
    archive_path: &Path,
    dest_dir: &Path,
    expected_checksum: Option<&ChecksumSpec>,
) -> Result<ExtractionResult, ExtractError> {
    let format = detect_format(archive_path)?;
    let sha256 = match expected_checksum {
        Some(spec) => {
            verify_checksum(archive_path, spec)?;
            compute_sha256(archive_path)?
        }
        None => compute_sha256(archive_path)?,
    };

    let parent = match dest_dir.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => core_state::AppConfig::default_staging_dir(),
    };
    fs::create_dir_all(&parent)?;

    let staging_dir = parent.join(format!(".tachyon-staging-{}", Uuid::new_v4()));
    fs::create_dir_all(&staging_dir)?;

    let extract_res = extract_archive(archive_path, &staging_dir);
    let staging_files = match extract_res {
        Ok(files) => files,
        Err(err) => {
            let _ = fs::remove_dir_all(&staging_dir);
            return Err(err);
        }
    };

    let backup_dir = if dest_dir.exists() {
        let backup = parent.join(format!(".tachyon-backup-{}", Uuid::new_v4()));
        fs::rename(dest_dir, &backup)?;
        Some(backup)
    } else {
        None
    };

    if let Err(err) = fs::rename(&staging_dir, dest_dir) {
        // Restore backup if atomic promotion fails.
        if let Some(backup) = backup_dir {
            let _ = fs::rename(&backup, dest_dir);
        }
        let _ = fs::remove_dir_all(&staging_dir);
        return Err(ExtractError::Io(err));
    }

    if let Some(backup) = backup_dir {
        let _ = fs::remove_dir_all(&backup);
    }

    let final_files = staging_files
        .into_iter()
        .map(|p| {
            if let Ok(rel) = p.strip_prefix(&staging_dir) {
                dest_dir.join(rel)
            } else {
                p
            }
        })
        .collect();

    Ok(ExtractionResult {
        format,
        dest_dir: dest_dir.to_path_buf(),
        files: final_files,
        sha256,
    })
}
