use std::collections::HashMap;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use sysinfo::{ProcessesToUpdate, System};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessNetStats {
    pub pid: u32,
    pub name: String,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub active_connections: usize,
}

#[derive(Debug, Clone, Copy)]
struct IoSample {
    rx_bytes: u64,
    tx_bytes: u64,
    at: Instant,
}

pub struct ProcessWatcher {
    system: System,
    prev: HashMap<u32, IoSample>,
}

impl Default for ProcessWatcher {
    fn default() -> Self {
        Self::new()
    }
}

impl ProcessWatcher {
    pub fn new() -> Self {
        Self {
            system: System::new_all(),
            prev: HashMap::new(),
        }
    }

    pub fn sample(&mut self, limit: usize) -> Vec<ProcessNetStats> {
        self.system.refresh_processes(ProcessesToUpdate::All, true);
        let now = Instant::now();
        let mut results = Vec::new();

        for (pid, proc_info) in self.system.processes() {
            let pid_u32 = pid.as_u32();
            let name = proc_info.name().to_string_lossy().to_string();
            let (rx_total, tx_total, conns) = read_process_io_and_sockets(pid_u32, proc_info);

            let (rx_bps, tx_bps) = if let Some(prev) = self.prev.get(&pid_u32) {
                let dt = now.duration_since(prev.at).as_secs_f64().max(0.001);
                (
                    rx_total.saturating_sub(prev.rx_bytes) as f64 / dt,
                    tx_total.saturating_sub(prev.tx_bytes) as f64 / dt,
                )
            } else {
                (0.0, 0.0)
            };

            self.prev.insert(
                pid_u32,
                IoSample {
                    rx_bytes: rx_total,
                    tx_bytes: tx_total,
                    at: now,
                },
            );

            if rx_bps > 0.0 || tx_bps > 0.0 || conns > 0 {
                results.push(ProcessNetStats {
                    pid: pid_u32,
                    name,
                    rx_bps,
                    tx_bps,
                    active_connections: conns,
                });
            }
        }

        results.sort_by(|a, b| {
            let total_a = a.rx_bps + a.tx_bps + (a.active_connections as f64 * 100.0);
            let total_b = b.rx_bps + b.tx_bps + (b.active_connections as f64 * 100.0);
            total_b
                .partial_cmp(&total_a)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        results.truncate(limit);
        results
    }
}

#[cfg(target_os = "linux")]
fn read_process_io_and_sockets(pid: u32, proc_info: &sysinfo::Process) -> (u64, u64, usize) {
    let mut rx = proc_info.disk_usage().total_read_bytes;
    let mut tx = proc_info.disk_usage().total_written_bytes;

    if let Ok(io_text) = std::fs::read_to_string(format!("/proc/{pid}/io")) {
        for line in io_text.lines() {
            if let Some(rest) = line.strip_prefix("rchar:") {
                if let Ok(v) = rest.trim().parse::<u64>() {
                    rx = v;
                }
            } else if let Some(rest) = line.strip_prefix("wchar:") {
                if let Ok(v) = rest.trim().parse::<u64>() {
                    tx = v;
                }
            }
        }
    }

    let mut socket_count = 0usize;
    if let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) {
        for entry in entries.flatten() {
            if let Ok(link) = std::fs::read_link(entry.path()) {
                if link.to_string_lossy().starts_with("socket:[") {
                    socket_count += 1;
                }
            }
        }
    }

    (rx, tx, socket_count)
}

#[cfg(target_os = "windows")]
fn read_process_io_and_sockets(_pid: u32, proc_info: &sysinfo::Process) -> (u64, u64, usize) {
    let du = proc_info.disk_usage();
    (du.total_read_bytes, du.total_written_bytes, 0)
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
fn read_process_io_and_sockets(_pid: u32, proc_info: &sysinfo::Process) -> (u64, u64, usize) {
    let du = proc_info.disk_usage();
    (du.total_read_bytes, du.total_written_bytes, 0)
}

/// Decides when to engage/release boost for a monitored third-party process.
#[derive(Debug, Clone)]
pub struct ProcessAutoBooster {
    pub slow_threshold_bps: f64,
    pub idle_ticks_to_restore: usize,
    idle_count: usize,
    boosted: bool,
}

impl ProcessAutoBooster {
    pub fn new(slow_threshold_bps: f64, idle_ticks_to_restore: usize) -> Self {
        Self {
            slow_threshold_bps,
            idle_ticks_to_restore: idle_ticks_to_restore.max(1),
            idle_count: 0,
            boosted: false,
        }
    }

    pub fn is_boosted(&self) -> bool {
        self.boosted
    }

    /// Returns `Some(true)` to engage boost, `Some(false)` to restore, or `None` for no change.
    pub fn observe(&mut self, rx_bps: f64) -> Option<bool> {
        if rx_bps > 0.0 && rx_bps < self.slow_threshold_bps {
            self.idle_count = 0;
            if !self.boosted {
                self.boosted = true;
                return Some(true);
            }
            return None;
        }
        if rx_bps == 0.0 && self.boosted {
            self.idle_count += 1;
            if self.idle_count >= self.idle_ticks_to_restore {
                self.boosted = false;
                self.idle_count = 0;
                return Some(false);
            }
        } else {
            self.idle_count = 0;
        }
        None
    }
}
