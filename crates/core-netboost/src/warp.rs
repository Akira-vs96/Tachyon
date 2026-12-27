use std::process::Command;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::dns_health::{DnsHealthChecker, DnsHealthReport};
use crate::error::NetBoostError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutput {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

pub trait CommandRunner: Send + Sync {
    fn is_available(&self, program: &str) -> bool;
    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, NetBoostError>;
}

#[derive(Debug, Clone, Default)]
pub struct SystemCommandRunner;

impl CommandRunner for SystemCommandRunner {
    fn is_available(&self, program: &str) -> bool {
        which::which(program).is_ok()
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, NetBoostError> {
        let output = Command::new(program).args(args).output()?;
        Ok(CommandOutput {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WarpStatus {
    Connected,
    Connecting,
    Disconnected,
    Unknown,
}

impl WarpStatus {
    pub fn is_connected(self) -> bool {
        matches!(self, Self::Connected)
    }
}

#[derive(Debug, Deserialize)]
struct WarpStatusJson {
    status: String,
}

pub fn parse_warp_status(raw: &str) -> WarpStatus {
    let trimmed = raw.trim();
    // Try JSON output from `warp-cli -j status` first.
    if let Ok(parsed) = serde_json::from_str::<WarpStatusJson>(trimmed) {
        return classify_status_text(&parsed.status);
    }
    // Fallback to plain-text output (`Status update: Connected`).
    classify_status_text(trimmed)
}

fn classify_status_text(text: &str) -> WarpStatus {
    let lower = text.to_ascii_lowercase();
    if lower.contains("disconnected") {
        WarpStatus::Disconnected
    } else if lower.contains("connecting") {
        WarpStatus::Connecting
    } else if lower.contains("connected") {
        WarpStatus::Connected
    } else {
        WarpStatus::Unknown
    }
}

pub struct WarpController<R: CommandRunner = SystemCommandRunner> {
    runner: R,
}

impl WarpController<SystemCommandRunner> {
    pub fn system() -> Self {
        Self {
            runner: SystemCommandRunner,
        }
    }
}

impl<R: CommandRunner> WarpController<R> {
    pub fn new(runner: R) -> Self {
        Self { runner }
    }

    pub fn runner(&self) -> &R {
        &self.runner
    }

    pub fn is_installed(&self) -> bool {
        self.runner.is_available("warp-cli")
    }

    fn ensure_installed(&self) -> Result<(), NetBoostError> {
        if !self.is_installed() {
            return Err(NetBoostError::WarpNotInstalled {
                hint: "Install Cloudflare WARP (https://pkg.cloudflareclient.com/ on Linux or https://one.one.one.one/ on Windows) to enable WARP route acceleration.".into(),
            });
        }
        Ok(())
    }

    pub fn status(&self) -> Result<WarpStatus, NetBoostError> {
        self.ensure_installed()?;
        let out = self.runner.run("warp-cli", &["-j", "status"])?;
        if out.success {
            return Ok(parse_warp_status(&out.stdout));
        }
        // Fallback for older warp-cli without `-j`
        let fallback = self.runner.run("warp-cli", &["status"])?;
        if !fallback.success {
            return Err(NetBoostError::CommandFailed {
                program: "warp-cli status".into(),
                message: fallback.stderr.trim().to_string(),
            });
        }
        Ok(parse_warp_status(&fallback.stdout))
    }

    pub fn connect(&self) -> Result<(), NetBoostError> {
        self.ensure_installed()?;
        let out = self.runner.run("warp-cli", &["connect"])?;
        if !out.success {
            return Err(NetBoostError::CommandFailed {
                program: "warp-cli connect".into(),
                message: out.stderr.trim().to_string(),
            });
        }
        Ok(())
    }

    pub fn disconnect(&self) -> Result<(), NetBoostError> {
        self.ensure_installed()?;
        let out = self.runner.run("warp-cli", &["disconnect"])?;
        if !out.success {
            return Err(NetBoostError::CommandFailed {
                program: "warp-cli disconnect".into(),
                message: out.stderr.trim().to_string(),
            });
        }
        Ok(())
    }

    /// Connects WARP and verifies system DNS resolution; if DNS stalls (e.g. stuck on
    /// `127.0.2.2`/`127.0.2.3`), immediately rolls back via `disconnect()` and returns `DnsStalled`.
    pub fn connect_checked(
        &self,
        dns: &dyn DnsHealthChecker,
        probe_host: &str,
        timeout: Duration,
    ) -> Result<DnsHealthReport, NetBoostError> {
        self.connect()?;
        let report = dns.check_dns(probe_host, timeout);
        if !report.healthy {
            let _ = self.disconnect();
            let warning = report
                .warning
                .unwrap_or_else(|| "System DNS failed after connecting Cloudflare WARP.".into());
            return Err(NetBoostError::DnsStalled { warning });
        }
        Ok(report)
    }

    /// Disconnects WARP and checks whether system DNS recovered cleanly.
    pub fn disconnect_checked(
        &self,
        dns: &dyn DnsHealthChecker,
        probe_host: &str,
        timeout: Duration,
    ) -> Result<DnsHealthReport, NetBoostError> {
        self.disconnect()?;
        Ok(dns.check_dns(probe_host, timeout))
    }

    pub fn list_split_tunnel_hosts(&self) -> Result<Vec<String>, NetBoostError> {
        self.ensure_installed()?;
        let out = self
            .runner
            .run("warp-cli", &["tunnel", "host", "list"])?;
        if !out.success {
            return Err(NetBoostError::CommandFailed {
                program: "warp-cli tunnel host list".into(),
                message: out.stderr.trim().to_string(),
            });
        }
        let hosts = out
            .stdout
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("Excluded") && !l.starts_with("Included"))
            .map(ToOwned::to_owned)
            .collect();
        Ok(hosts)
    }

    pub fn add_split_tunnel_host(&self, host: &str) -> Result<(), NetBoostError> {
        self.ensure_installed()?;
        let out = self
            .runner
            .run("warp-cli", &["tunnel", "host", "add", host])?;
        if !out.success {
            return Err(NetBoostError::CommandFailed {
                program: "warp-cli tunnel host add".into(),
                message: out.stderr.trim().to_string(),
            });
        }
        Ok(())
    }

    pub fn remove_split_tunnel_host(&self, host: &str) -> Result<(), NetBoostError> {
        self.ensure_installed()?;
        let out = self
            .runner
            .run("warp-cli", &["tunnel", "host", "remove", host])?;
        if !out.success {
            return Err(NetBoostError::CommandFailed {
                program: "warp-cli tunnel host remove".into(),
                message: out.stderr.trim().to_string(),
            });
        }
        Ok(())
    }
}
