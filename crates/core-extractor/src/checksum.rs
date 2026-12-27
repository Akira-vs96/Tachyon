use std::fs::File;
use std::io::Read;
use std::path::Path;

use core_state::ChecksumSpec;
use sha2::{Digest, Sha256};

use crate::error::ExtractError;

pub fn compute_sha256(path: &Path) -> Result<String, ExtractError> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub fn compute_blake3(path: &Path) -> Result<String, ExtractError> {
    let mut file = File::open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

pub fn verify_checksum(path: &Path, spec: &ChecksumSpec) -> Result<String, ExtractError> {
    match spec {
        ChecksumSpec::Sha256(expected) => {
            let actual = compute_sha256(path)?;
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                return Err(ExtractError::ChecksumMismatch {
                    algo: "sha256".into(),
                    expected: expected.trim().to_ascii_lowercase(),
                    actual,
                });
            }
            Ok(actual)
        }
        ChecksumSpec::Blake3(expected) => {
            let actual = compute_blake3(path)?;
            if !actual.eq_ignore_ascii_case(expected.trim()) {
                return Err(ExtractError::ChecksumMismatch {
                    algo: "blake3".into(),
                    expected: expected.trim().to_ascii_lowercase(),
                    actual,
                });
            }
            Ok(actual)
        }
    }
}
