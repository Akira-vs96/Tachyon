use std::net::ToSocketAddrs;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const DEFAULT_DNS_PROBE_HOST: &str = "one.one.one.one";
pub const DEFAULT_DNS_PROBE_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DnsHealthReport {
    pub healthy: bool,
    pub resolver_hint: Option<String>,
    pub warning: Option<String>,
}

impl DnsHealthReport {
    pub fn ok() -> Self {
        Self {
            healthy: true,
            resolver_hint: None,
            warning: None,
        }
    }
}

pub trait DnsHealthChecker: Send + Sync {
    fn check_dns(&self, host: &str, timeout: Duration) -> DnsHealthReport;
}

/// Detects Cloudflare WARP local DNS stub addresses (`127.0.2.2` / `127.0.2.3`) in `/etc/resolv.conf`.
pub fn parse_resolv_conf_warp_dns(content: &str) -> bool {
    content.lines().any(|line| {
        let trimmed = line.trim();
        if trimmed.starts_with('#') || trimmed.starts_with(';') {
            return false;
        }
        let mut parts = trimmed.split_whitespace();
        match (parts.next(), parts.next()) {
            (Some("nameserver"), Some(ip)) => ip == "127.0.2.2" || ip == "127.0.2.3",
            _ => false,
        }
    })
}

fn detect_warp_dns_stub() -> bool {
    #[cfg(target_os = "linux")]
    {
        if let Ok(content) = std::fs::read_to_string("/etc/resolv.conf") {
            return parse_resolv_conf_warp_dns(&content);
        }
        false
    }
    #[cfg(not(target_os = "linux"))]
    {
        false
    }
}

#[derive(Debug, Clone, Default)]
pub struct SystemDnsHealthChecker;

impl SystemDnsHealthChecker {
    pub fn new() -> Self {
        Self
    }
}

impl DnsHealthChecker for SystemDnsHealthChecker {
    fn check_dns(&self, host: &str, timeout: Duration) -> DnsHealthReport {
        let addr_target = format!("{host}:443");
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let res = addr_target.to_socket_addrs().map(|mut it| it.next().is_some());
            let _ = tx.send(res);
        });

        match rx.recv_timeout(timeout) {
            Ok(Ok(true)) => DnsHealthReport::ok(),
            Ok(Ok(false)) => build_unhealthy_report(host, "resolver returned no addresses"),
            Ok(Err(err)) => build_unhealthy_report(host, &format!("resolution failed: {err}")),
            Err(_) => build_unhealthy_report(host, &format!("timed out after {} ms", timeout.as_millis())),
        }
    }
}

fn build_unhealthy_report(host: &str, reason: &str) -> DnsHealthReport {
    if detect_warp_dns_stub() {
        DnsHealthReport {
            healthy: false,
            resolver_hint: Some("127.0.2.2 / 127.0.2.3 (cloudflare-warp)".into()),
            warning: Some(format!(
                "System DNS check for '{host}' failed ({reason}) while /etc/resolv.conf points to Cloudflare WARP local DNS (127.0.2.2 / 127.0.2.3). Rolled back WARP state; if DNS stays stuck, run `warp-cli disconnect` or restart NetworkManager."
            )),
        }
    } else {
        DnsHealthReport {
            healthy: false,
            resolver_hint: None,
            warning: Some(format!(
                "System DNS check for '{host}' failed ({reason}). Rolled back WARP state to protect system connectivity."
            )),
        }
    }
}
