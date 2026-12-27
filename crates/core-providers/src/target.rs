use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::ProviderError;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InstallTarget {
    DirectUrl {
        url: String,
    },
    GitHubRelease {
        owner: String,
        repo: String,
        tag: Option<String>,
    },
    GitLabRelease {
        project_path: String,
        tag: Option<String>,
    },
    LocalDeb {
        path: PathBuf,
    },
    LocalAppImage {
        path: PathBuf,
    },
    AptPackage {
        name: String,
    },
    LocalWindowsInstaller {
        path: PathBuf,
    },
    LocalArchive {
        path: PathBuf,
    },
}

impl InstallTarget {
    pub fn parse(raw: &str) -> Result<Self, ProviderError> {
        let s = raw.trim();
        if s.is_empty() {
            return Err(ProviderError::InvalidTarget("target cannot be empty".into()));
        }

        if let Some(pkg) = s.strip_prefix("apt:") {
            let name = pkg.trim();
            if name.is_empty() {
                return Err(ProviderError::InvalidTarget("empty apt package name".into()));
            }
            return Ok(Self::AptPackage {
                name: name.to_string(),
            });
        }

        if let Some(rest) = s.strip_prefix("gitlab:") {
            let (proj, tag) = split_optional_tag(rest);
            if proj.is_empty() || !proj.contains('/') {
                return Err(ProviderError::InvalidTarget(format!(
                    "expected gitlab:group/project[@tag], got '{s}'"
                )));
            }
            return Ok(Self::GitLabRelease {
                project_path: proj.to_string(),
                tag: tag.map(ToOwned::to_owned),
            });
        }

        if s.starts_with("http://") || s.starts_with("https://") {
            return Ok(Self::DirectUrl { url: s.to_string() });
        }

        let lower = s.to_ascii_lowercase();
        let path = PathBuf::from(s);
        if lower.ends_with(".deb") {
            return Ok(Self::LocalDeb { path });
        }
        if lower.ends_with(".appimage") {
            return Ok(Self::LocalAppImage { path });
        }
        if lower.ends_with(".msi") || lower.ends_with(".exe") {
            return Ok(Self::LocalWindowsInstaller { path });
        }
        if lower.ends_with(".zip")
            || lower.ends_with(".tar.gz")
            || lower.ends_with(".tgz")
            || lower.ends_with(".tar.xz")
            || lower.ends_with(".tar.zst")
            || lower.ends_with(".7z")
        {
            return Ok(Self::LocalArchive { path });
        }

        // GitHub owner/repo[@tag]
        let (slug, tag) = split_optional_tag(s);
        let parts: Vec<&str> = slug.split('/').collect();
        if parts.len() == 2 && !parts[0].is_empty() && !parts[1].is_empty() {
            return Ok(Self::GitHubRelease {
                owner: parts[0].to_string(),
                repo: parts[1].to_string(),
                tag: tag.map(ToOwned::to_owned),
            });
        }

        Err(ProviderError::InvalidTarget(format!(
            "unrecognized install target '{s}' (use URL, owner/repo[@tag], gitlab:group/proj[@tag], apt:pkg, or local file)"
        )))
    }
}

fn split_optional_tag(s: &str) -> (&str, Option<&str>) {
    match s.split_once('@') {
        Some((base, tag)) if !tag.trim().is_empty() => (base.trim(), Some(tag.trim())),
        _ => (s.trim(), None),
    }
}
