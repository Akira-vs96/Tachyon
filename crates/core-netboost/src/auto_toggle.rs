use std::sync::Arc;
use std::time::Duration;

use tracing::{info, warn};

use crate::dns_health::{DnsHealthChecker, DnsHealthReport};
use crate::error::NetBoostError;
use crate::warp::{CommandRunner, WarpController};

#[derive(Debug, Clone, Copy)]
pub struct AutoBoostPolicy {
    pub threshold_pct: f64,
}

impl Default for AutoBoostPolicy {
    fn default() -> Self {
        Self {
            threshold_pct: 25.0,
        }
    }
}

impl AutoBoostPolicy {
    pub fn new(threshold_pct: f64) -> Self {
        Self {
            threshold_pct: threshold_pct.max(0.0),
        }
    }

    pub fn speedup_pct(direct_bps: f64, candidate_bps: f64) -> f64 {
        if direct_bps <= 0.0 {
            return if candidate_bps > 0.0 { 100.0 } else { 0.0 };
        }
        ((candidate_bps - direct_bps) / direct_bps) * 100.0
    }

    /// Returns true if `candidate_bps` beats `direct_bps` by at least `threshold_pct` percent.
    pub fn should_boost(&self, direct_bps: f64, candidate_bps: f64) -> bool {
        if candidate_bps <= direct_bps {
            return false;
        }
        Self::speedup_pct(direct_bps, candidate_bps) >= self.threshold_pct
    }
}

/// RAII guard that guarantees restoring Cloudflare WARP connection state and removing
/// any temporary split-tunnel hosts added for a boosted session.
pub struct NetworkRestoreGuard<R: CommandRunner> {
    controller: Arc<WarpController<R>>,
    initial_connected: bool,
    engaged_warp: bool,
    added_hosts: Vec<String>,
    restored: bool,
}

impl<R: CommandRunner> NetworkRestoreGuard<R> {
    pub fn capture(controller: Arc<WarpController<R>>) -> Result<Self, NetBoostError> {
        let initial_connected = controller
            .status()
            .map(|s| s.is_connected())
            .unwrap_or(false);
        Ok(Self {
            controller,
            initial_connected,
            engaged_warp: false,
            added_hosts: Vec::new(),
            restored: false,
        })
    }

    pub fn initial_connected(&self) -> bool {
        self.initial_connected
    }

    pub fn engage_warp(&mut self) -> Result<(), NetBoostError> {
        if !self.initial_connected && !self.engaged_warp {
            self.controller.connect()?;
            self.engaged_warp = true;
            info!("engaged Cloudflare WARP for boosted transfer");
        }
        Ok(())
    }

    /// Engages WARP and checks DNS health. If DNS stalls, rolls back immediately and leaves
    /// `engaged_warp = false`.
    pub fn engage_warp_checked(
        &mut self,
        dns: &dyn DnsHealthChecker,
        probe_host: &str,
        timeout: Duration,
    ) -> Result<DnsHealthReport, NetBoostError> {
        if !self.initial_connected && !self.engaged_warp {
            let report = self.controller.connect_checked(dns, probe_host, timeout)?;
            self.engaged_warp = true;
            info!("engaged Cloudflare WARP with healthy DNS check");
            return Ok(report);
        }
        Ok(DnsHealthReport::ok())
    }

    /// Restores initial network state and returns a DNS health report if WARP was disconnected.
    pub fn restore_checked(
        &mut self,
        dns: &dyn DnsHealthChecker,
        probe_host: &str,
        timeout: Duration,
    ) -> Result<Option<DnsHealthReport>, NetBoostError> {
        let should_check = self.engaged_warp && !self.initial_connected;
        self.restore()?;
        if should_check {
            let report = dns.check_dns(probe_host, timeout);
            if let Some(ref w) = report.warning {
                warn!("{w}");
            }
            return Ok(Some(report));
        }
        Ok(None)
    }

    pub fn add_split_tunnel_host(&mut self, host: &str) -> Result<(), NetBoostError> {
        self.controller.add_split_tunnel_host(host)?;
        self.added_hosts.push(host.to_string());
        Ok(())
    }

    /// Explicitly restores initial network state. Calling multiple times is safe (idempotent).
    pub fn restore(&mut self) -> Result<(), NetBoostError> {
        if self.restored {
            return Ok(());
        }
        self.restored = true;
        let mut first_err: Option<NetBoostError> = None;

        for host in self.added_hosts.drain(..) {
            if let Err(e) = self.controller.remove_split_tunnel_host(&host) {
                warn!("failed to remove split-tunnel host {host}: {e}");
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
        }

        if self.engaged_warp && !self.initial_connected {
            if let Err(e) = self.controller.disconnect() {
                warn!("failed to restore WARP disconnected state: {e}");
                if first_err.is_none() {
                    first_err = Some(e);
                }
            } else {
                info!("restored Cloudflare WARP to initial disconnected state");
            }
        }

        match first_err {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

impl<R: CommandRunner> Drop for NetworkRestoreGuard<R> {
    fn drop(&mut self) {
        if !self.restored {
            let _ = self.restore();
        }
    }
}
