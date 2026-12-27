#![cfg_attr(not(test), deny(clippy::unwrap_used))]

pub mod auto_toggle;
pub mod benchmark;
pub mod dns_health;
pub mod doh;
pub mod error;
pub mod process_watcher;
pub mod proxy;
pub mod warp;

pub use auto_toggle::{AutoBoostPolicy, NetworkRestoreGuard};
pub use benchmark::{
    benchmark_routes, BenchmarkReport, RouteBenchmarkConfig, RouteMetric,
};
pub use dns_health::{
    parse_resolv_conf_warp_dns, DnsHealthChecker, DnsHealthReport, SystemDnsHealthChecker,
    DEFAULT_DNS_PROBE_HOST, DEFAULT_DNS_PROBE_TIMEOUT,
};
pub use doh::{benchmark_doh_resolvers, DohEdgeResult, DEFAULT_DOH_RESOLVERS};
pub use error::NetBoostError;
pub use process_watcher::{ProcessAutoBooster, ProcessNetStats, ProcessWatcher};
pub use proxy::{LocalProxyHandle, LocalProxyServer, ProxyStats};
pub use warp::{
    CommandOutput, CommandRunner, SystemCommandRunner, WarpController, WarpStatus,
};
