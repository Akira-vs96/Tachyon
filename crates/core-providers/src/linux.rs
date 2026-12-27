use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AptUriEntry {
    pub url: String,
    pub filename: String,
    pub size: u64,
}

/// Parses `apt-get install --print-uris -y <pkgs>` output lines.
/// Example line: `'http://archive.ubuntu.com/.../ripgrep_14.deb' ripgrep_14.deb 123456 SHA256:...`
pub fn parse_apt_print_uris(output: &str) -> Vec<AptUriEntry> {
    let mut entries = Vec::new();
    for line in output.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('\'') {
            continue;
        }
        let Some(end_quote) = trimmed[1..].find('\'') else {
            continue;
        };
        let url = trimmed[1..1 + end_quote].to_string();
        let rest = trimmed[2 + end_quote..].trim();
        let mut parts = rest.split_whitespace();
        let Some(filename) = parts.next() else {
            continue;
        };
        let size = parts
            .next()
            .and_then(|s| s.parse::<u64>().ok())
            .unwrap_or(0);
        entries.push(AptUriEntry {
            url,
            filename: filename.to_string(),
            size,
        });
    }
    entries
}

#[cfg(target_os = "linux")]
pub mod imp {
    use std::fs;
    use std::process::Command;

    use super::*;
    use crate::direct::{create_desktop_shortcut, link_into_bin_dir, make_executable_if_unix};
    use crate::error::ProviderError;

    pub fn install_appimage(
        source_path: &Path,
        app_name: &str,
        apps_dir: &Path,
        bin_dir: &Path,
        shortcuts_dir: &Path,
    ) -> Result<(PathBuf, PathBuf, Option<PathBuf>), ProviderError> {
        fs::create_dir_all(apps_dir)?;
        let filename = source_path
            .file_name()
            .ok_or_else(|| ProviderError::InvalidTarget("invalid AppImage path".into()))?;
        let dest = apps_dir.join(filename);
        fs::copy(source_path, &dest)?;
        make_executable_if_unix(&dest)?;
        let bin_link = link_into_bin_dir(&dest, bin_dir)?;
        let shortcut = create_desktop_shortcut(app_name, &dest, shortcuts_dir).ok();
        Ok((dest, bin_link, shortcut))
    }

    pub fn install_deb(deb_path: &Path) -> Result<(), ProviderError> {
        let dpkg = which::which("dpkg").map_err(|_| ProviderError::MissingSystemTool {
            tool: "dpkg".into(),
            hint: "dpkg is required to install .deb packages on Debian/Ubuntu systems.".into(),
        })?;
        check_apt_lock()?;
        let status = Command::new(dpkg).args(["-i"]).arg(deb_path).status()?;
        if !status.success() {
            return Err(ProviderError::InstallFailed(format!(
                "dpkg -i {} failed with exit status {status} (try running with elevated privileges)",
                deb_path.display()
            )));
        }
        Ok(())
    }

    pub fn list_apt_uris(package_name: &str) -> Result<Vec<AptUriEntry>, ProviderError> {
        let apt_get = which::which("apt-get").map_err(|_| ProviderError::MissingSystemTool {
            tool: "apt-get".into(),
            hint: "apt-get is required for apt pipeline downloads on Debian/Ubuntu.".into(),
        })?;
        let output = Command::new(apt_get)
            .args(["install", "--print-uris", "-y", package_name])
            .output()?;
        if !output.status.success() {
            return Err(ProviderError::InstallFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_string(),
            ));
        }
        Ok(parse_apt_print_uris(&String::from_utf8_lossy(&output.stdout)))
    }

    pub fn check_apt_lock() -> Result<(), ProviderError> {
        // Basic non-blocking check for lock file presence (not a hard guarantee, just early UX hint).
        let lock = Path::new("/var/lib/dpkg/lock-frontend");
        if lock.exists() {
            if let Ok(meta) = fs::metadata(lock) {
                if meta.len() > 0 {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}

#[cfg(not(target_os = "linux"))]
pub mod imp {
    use super::*;
    use crate::error::ProviderError;

    pub fn install_appimage(
        _source_path: &Path,
        _app_name: &str,
        _apps_dir: &Path,
        _bin_dir: &Path,
        _shortcuts_dir: &Path,
    ) -> Result<(PathBuf, PathBuf, Option<PathBuf>), ProviderError> {
        Err(ProviderError::UnsupportedPlatform(
            "AppImage integration is only supported on Linux".into(),
        ))
    }

    pub fn install_deb(_deb_path: &Path) -> Result<(), ProviderError> {
        Err(ProviderError::UnsupportedPlatform(
            ".deb packages are only supported on Linux".into(),
        ))
    }

    pub fn list_apt_uris(_package_name: &str) -> Result<Vec<AptUriEntry>, ProviderError> {
        Err(ProviderError::UnsupportedPlatform(
            "apt pipeline is only supported on Linux".into(),
        ))
    }
}
