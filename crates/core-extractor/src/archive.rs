use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use rayon::prelude::*;
use tar::Archive as TarArchive;
use xz2::read::XzDecoder;
use zip::ZipArchive;
use zstd::stream::read::Decoder as ZstdDecoder;

use crate::error::ExtractError;
use crate::security::sanitize_entry_path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    TarGz,
    TarXz,
    TarZst,
    SevenZ,
}

pub fn detect_format(path: &Path) -> Result<ArchiveFormat, ExtractError> {
    let lower = path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    if lower.ends_with(".zip") {
        return Ok(ArchiveFormat::Zip);
    }
    if lower.ends_with(".tar.gz") || lower.ends_with(".tgz") {
        return Ok(ArchiveFormat::TarGz);
    }
    if lower.ends_with(".tar.xz") || lower.ends_with(".txz") {
        return Ok(ArchiveFormat::TarXz);
    }
    if lower.ends_with(".tar.zst") || lower.ends_with(".tzst") {
        return Ok(ArchiveFormat::TarZst);
    }
    if lower.ends_with(".7z") {
        return Ok(ArchiveFormat::SevenZ);
    }

    // Magic byte fallback
    let mut magic = [0u8; 6];
    let n = File::open(path)?.read(&mut magic)?;
    if n >= 4 && &magic[..4] == b"PK\x03\x04" {
        return Ok(ArchiveFormat::Zip);
    }
    if n >= 2 && magic[0] == 0x1f && magic[1] == 0x8b {
        return Ok(ArchiveFormat::TarGz);
    }
    if n >= 6 && magic == [0xfd, b'7', b'z', b'X', b'Z', 0x00] {
        return Ok(ArchiveFormat::TarXz);
    }
    if n >= 4 && magic[..4] == [0x28, 0xb5, 0x2f, 0xfd] {
        return Ok(ArchiveFormat::TarZst);
    }
    if n >= 6 && magic == [b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c] {
        return Ok(ArchiveFormat::SevenZ);
    }

    Err(ExtractError::UnsupportedFormat {
        path: path.to_path_buf(),
    })
}

pub fn extract_archive(archive_path: &Path, dest_dir: &Path) -> Result<Vec<PathBuf>, ExtractError> {
    let format = detect_format(archive_path)?;
    fs::create_dir_all(dest_dir)?;

    match format {
        ArchiveFormat::Zip => extract_zip_parallel(archive_path, dest_dir),
        ArchiveFormat::TarGz => {
            let file = File::open(archive_path)?;
            extract_tar_stream(GzDecoder::new(file), dest_dir)
        }
        ArchiveFormat::TarXz => {
            let file = File::open(archive_path)?;
            extract_tar_stream(XzDecoder::new(file), dest_dir)
        }
        ArchiveFormat::TarZst => {
            let file = File::open(archive_path)?;
            let dec = ZstdDecoder::new(file)
                .map_err(|e| ExtractError::CorruptArchive(format!("zstd decoder error: {e}")))?;
            extract_tar_stream(dec, dest_dir)
        }
        ArchiveFormat::SevenZ => extract_7z(archive_path, dest_dir),
    }
}

fn extract_zip_parallel(archive_path: &Path, dest_dir: &Path) -> Result<Vec<PathBuf>, ExtractError> {
    let file = File::open(archive_path)?;
    let mut archive = ZipArchive::new(file)
        .map_err(|e| ExtractError::CorruptArchive(format!("invalid zip archive: {e}")))?;

    let mut dirs = Vec::new();
    let mut file_indices = Vec::new();

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| ExtractError::CorruptArchive(format!("zip entry error: {e}")))?;
        let name = entry.name().to_string();
        let target = sanitize_entry_path(dest_dir, &name)?;
        if entry.is_dir() {
            dirs.push(target);
        } else {
            if let Some(parent) = target.parent() {
                dirs.push(parent.to_path_buf());
            }
            file_indices.push((i, target, entry.unix_mode()));
        }
    }

    // Create directories sequentially before parallel file writes.
    for dir in dirs {
        fs::create_dir_all(dir)?;
    }

    // Parallel extraction across CPU cores: each worker opens its own file handle.
    let extracted: Result<Vec<PathBuf>, ExtractError> = file_indices
        .into_par_iter()
        .map(|(index, target, unix_mode)| {
            let f = File::open(archive_path)?;
            let mut local = ZipArchive::new(f)
                .map_err(|e| ExtractError::CorruptArchive(format!("zip reopen error: {e}")))?;
            let mut entry = local
                .by_index(index)
                .map_err(|e| ExtractError::CorruptArchive(format!("zip entry read error: {e}")))?;
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target)?;
            io::copy(&mut entry, &mut out)?;
            apply_unix_mode(&target, unix_mode);
            Ok(target)
        })
        .collect();

    extracted
}

fn extract_tar_stream<R: Read>(reader: R, dest_dir: &Path) -> Result<Vec<PathBuf>, ExtractError> {
    let mut archive = TarArchive::new(reader);
    let mut extracted = Vec::new();

    let entries = archive
        .entries()
        .map_err(|e| ExtractError::CorruptArchive(format!("tar entries error: {e}")))?;

    for entry_res in entries {
        let mut entry = entry_res
            .map_err(|e| ExtractError::CorruptArchive(format!("tar entry error: {e}")))?;
        let raw_path = entry
            .path()
            .map_err(|e| ExtractError::CorruptArchive(format!("tar path error: {e}")))?
            .to_string_lossy()
            .to_string();

        let target = sanitize_entry_path(dest_dir, &raw_path)?;
        let kind = entry.header().entry_type();

        if kind.is_dir() {
            fs::create_dir_all(&target)?;
        } else if kind.is_symlink() || kind.is_hard_link() {
            // Reject symlinks/hardlinks pointing outside the destination root.
            if let Some(link_name) = entry
                .link_name()
                .map_err(|e| ExtractError::CorruptArchive(format!("tar link error: {e}")))?
            {
                let link_str = link_name.to_string_lossy();
                let _ = sanitize_entry_path(dest_dir, &link_str)?;
            }
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            let mut out = File::create(&target)?;
            io::copy(&mut entry, &mut out)?;
            let mode = entry.header().mode().ok();
            apply_unix_mode(&target, mode);
            extracted.push(target);
        }
    }

    Ok(extracted)
}

fn extract_7z(archive_path: &Path, dest_dir: &Path) -> Result<Vec<PathBuf>, ExtractError> {
    let mut extracted = Vec::new();
    let mut first_err: Option<ExtractError> = None;

    let res = sevenz_rust::decompress_file_with_extract_fn(archive_path, dest_dir, |entry, reader, _| {
        let name = entry.name();
        let target = match sanitize_entry_path(dest_dir, name) {
            Ok(p) => p,
            Err(e) => {
                first_err = Some(e);
                return Ok(false);
            }
        };
        if entry.is_directory() {
            if let Err(e) = fs::create_dir_all(&target) {
                first_err = Some(ExtractError::Io(e));
                return Ok(false);
            }
            return Ok(true);
        }
        if let Some(parent) = target.parent() {
            if let Err(e) = fs::create_dir_all(parent) {
                first_err = Some(ExtractError::Io(e));
                return Ok(false);
            }
        }
        match File::create(&target) {
            Ok(mut out) => {
                if let Err(e) = io::copy(reader, &mut out) {
                    first_err = Some(ExtractError::Io(e));
                    return Ok(false);
                }
                extracted.push(target);
                Ok(true)
            }
            Err(e) => {
                first_err = Some(ExtractError::Io(e));
                Ok(false)
            }
        }
    });

    if let Some(err) = first_err {
        return Err(err);
    }

    res.map_err(|e| ExtractError::CorruptArchive(format!("7z extract error: {e}")))?;
    Ok(extracted)
}

#[cfg(unix)]
fn apply_unix_mode(path: &Path, mode: Option<u32>) {
    use std::os::unix::fs::PermissionsExt;
    if let Some(m) = mode {
        let safe_mode = m & 0o777;
        if safe_mode != 0 {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(safe_mode));
        }
    }
}

#[cfg(not(unix))]
fn apply_unix_mode(_path: &Path, _mode: Option<u32>) {}
