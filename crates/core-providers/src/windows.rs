#[cfg(target_os = "windows")]
pub mod imp {
    use std::path::Path;
    use std::process::Command;
    use std::sync::Arc;
    use std::time::Duration;

    use tokio::sync::Mutex;

    use crate::error::ProviderError;

    const ERROR_INSTALL_ALREADY_RUNNING: i32 = 1618;

    /// Strictly serialized installer queue preventing concurrent `msiexec` 1618 conflicts.
    #[derive(Clone, Default)]
    pub struct WindowsInstallerQueue {
        lock: Arc<Mutex<()>>,
    }

    impl WindowsInstallerQueue {
        pub fn new() -> Self {
            Self::default()
        }

        pub async fn install_silent(&self, installer_path: &Path) -> Result<(), ProviderError> {
            let _guard = self.lock.lock().await;
            let ext = installer_path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();

            let mut attempt = 0u32;
            loop {
                let status = if ext == "msi" {
                    Command::new("msiexec")
                        .args(["/i"])
                        .arg(installer_path)
                        .args(["/qn", "/norestart"])
                        .status()?
                } else {
                    Command::new(installer_path)
                        .args(["/S"])
                        .status()?
                };

                if status.success() {
                    return Ok(());
                }

                if status.code() == Some(ERROR_INSTALL_ALREADY_RUNNING) && attempt < 5 {
                    attempt += 1;
                    tokio::time::sleep(Duration::from_millis(500 * (1u64 << attempt.min(4)))).await;
                    continue;
                }

                return Err(ProviderError::InstallFailed(format!(
                    "Windows installer {} exited with {:?}",
                    installer_path.display(),
                    status.code()
                )));
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub mod imp {
    use std::path::Path;

    use crate::error::ProviderError;

    #[derive(Clone, Default)]
    pub struct WindowsInstallerQueue;

    impl WindowsInstallerQueue {
        pub fn new() -> Self {
            Self
        }

        pub async fn install_silent(&self, _installer_path: &Path) -> Result<(), ProviderError> {
            Err(ProviderError::UnsupportedPlatform(
                "Windows silent installer queue is only supported on Windows".into(),
            ))
        }
    }
}
