use std::fs;
use std::path::{Path, PathBuf};

use crate::error::ProviderError;

pub fn make_executable_if_unix(path: &Path) -> Result<(), ProviderError> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = fs::metadata(path)?.permissions();
        perms.set_mode(perms.mode() | 0o755);
        fs::set_permissions(path, perms)?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

/// Discovers candidate executable binaries inside an extracted directory.
pub fn find_executables(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(cur) = stack.pop() {
        let Ok(entries) = fs::read_dir(&cur) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if is_probable_binary(&path) {
                found.push(path);
            }
        }
    }
    found
}

fn is_probable_binary(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    #[cfg(target_os = "windows")]
    {
        return matches!(ext.as_deref(), Some("exe"));
    }
    #[cfg(not(target_os = "windows"))]
    {
        if let Some(e) = ext {
            if matches!(
                e.as_str(),
                "md" | "txt" | "toml" | "json" | "yaml" | "yml" | "png" | "svg" | "ico" | "man" | "1"
            ) {
                return false;
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = fs::metadata(path) {
                if meta.permissions().mode() & 0o111 != 0 {
                    return true;
                }
            }
        }
        path.parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            == Some("bin")
    }
}

/// Links or copies an executable into `bin_dir` and returns the exposed path.
pub fn link_into_bin_dir(target_bin: &Path, bin_dir: &Path) -> Result<PathBuf, ProviderError> {
    fs::create_dir_all(bin_dir)?;
    let name = target_bin
        .file_name()
        .ok_or_else(|| ProviderError::InstallFailed("binary has no file name".into()))?;
    let dest = bin_dir.join(name);
    if dest.exists() || fs::symlink_metadata(&dest).is_ok() {
        let _ = fs::remove_file(&dest);
    }

    make_executable_if_unix(target_bin)?;

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target_bin, &dest)?;
    }
    #[cfg(windows)]
    {
        fs::copy(target_bin, &dest)?;
    }

    Ok(dest)
}

/// Creates a desktop shortcut (`.desktop` on Linux, `.lnk` on Windows).
pub fn create_desktop_shortcut(
    app_name: &str,
    exec_path: &Path,
    shortcuts_dir: &Path,
) -> Result<PathBuf, ProviderError> {
    fs::create_dir_all(shortcuts_dir)?;

    #[cfg(target_os = "linux")]
    {
        let slug = app_name
            .to_ascii_lowercase()
            .replace([' ', '/'], "-");
        let desktop_file = shortcuts_dir.join(format!("tachyon-{slug}.desktop"));
        let content = format!(
            "[Desktop Entry]\nType=Application\nName={app_name}\nExec=\"{}\"\nTerminal=false\nCategories=Utility;\n",
            exec_path.display()
        );
        fs::write(&desktop_file, content)?;
        Ok(desktop_file)
    }

    #[cfg(target_os = "windows")]
    {
        let lnk_path = shortcuts_dir.join(format!("{app_name}.lnk"));
        let script = format!(
            "$ws = New-Object -ComObject WScript.Shell; $s = $ws.CreateShortcut('{}'); $s.TargetPath = '{}'; $s.Save()",
            lnk_path.display().to_string().replace('\'', "''"),
            exec_path.display().to_string().replace('\'', "''"),
        );
        let status = std::process::Command::new("powershell")
            .args(["-NoProfile", "-Command", &script])
            .status();
        if let Ok(st) = status {
            if st.success() {
                return Ok(lnk_path);
            }
        }
        Err(ProviderError::InstallFailed(
            "failed to create Windows shortcut".into(),
        ))
    }

    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    {
        let _ = (app_name, exec_path);
        Err(ProviderError::UnsupportedPlatform(
            "desktop shortcuts not supported on this OS".into(),
        ))
    }
}
