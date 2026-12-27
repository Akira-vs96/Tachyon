use std::path::{Component, Path, PathBuf};

use crate::error::ExtractError;

/// Validates and joins an archive entry path under `root`, rejecting absolute paths,
/// Windows drive prefixes, and `..` directory traversal (Zip Slip).
pub fn sanitize_entry_path(root: &Path, entry_name: &str) -> Result<PathBuf, ExtractError> {
    if entry_name.contains('\0') {
        return Err(ExtractError::ZipSlip {
            entry: entry_name.to_string(),
        });
    }

    let normalized = entry_name.replace('\\', "/");
    let raw_path = Path::new(&normalized);

    if raw_path.is_absolute() || normalized.starts_with('/') {
        return Err(ExtractError::ZipSlip {
            entry: entry_name.to_string(),
        });
    }

    // Reject Windows drive letters like "C:/..." on all platforms for safety.
    if normalized.len() >= 2 && normalized.as_bytes()[1] == b':' && normalized.as_bytes()[0].is_ascii_alphabetic() {
        return Err(ExtractError::ZipSlip {
            entry: entry_name.to_string(),
        });
    }

    let mut clean = PathBuf::new();
    for component in raw_path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(ExtractError::ZipSlip {
                    entry: entry_name.to_string(),
                });
            }
        }
    }

    if clean.as_os_str().is_empty() {
        return Ok(root.to_path_buf());
    }

    Ok(root.join(clean))
}
