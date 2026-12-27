use std::net::SocketAddr;
use std::time::{Duration, Instant};

use reqwest::header::RANGE;
use serde::{Deserialize, Serialize};
use url::Url;

use crate::doh::{benchmark_doh_resolvers, DEFAULT_DOH_RESOLVERS};
use crate::error::NetBoostError;
use crate::warp::{CommandRunner, WarpController};

#[derive(Debug, Clone)]
pub struct RouteBenchmarkConfig {
    pub chunk_bytes: usize,
    pub timeout_secs: u64,
    pub test_doh: bool,
    pub test_warp: bool,
    pub doh_resolvers: Vec<String>,
}

impl Default for RouteBenchmarkConfig {
    fn default() -> Self {
        Self {
            chunk_bytes: 256 * 1024,
            timeout_secs: 10,
            test_doh: true,
            test_warp: false,
            doh_resolvers: DEFAULT_DOH_RESOLVERS
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteMetric {
    pub route: String,
    pub ttfb_ms: f64,
    pub speed_bps: f64,
    pub bytes_read: usize,
    pub resolved_ip: Option<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BenchmarkReport {
    pub target_url: String,
    pub direct: RouteMetric,
    pub candidates: Vec<RouteMetric>,
    pub best_route: String,
    pub speedup_pct: f64,
}

async fn probe_chunk(
    url: &str,
    route_label: &str,
    resolve_override: Option<(String, SocketAddr)>,
    chunk_bytes: usize,
    timeout_secs: u64,
) -> RouteMetric {
    let resolved_ip_str = resolve_override.as_ref().map(|(_, addr)| addr.ip().to_string());
    let mut builder = reqwest::Client::builder()
        .user_agent("Tachyon-Bench/0.1")
        .timeout(Duration::from_secs(timeout_secs));
    if let Some((host, addr)) = resolve_override {
        builder = builder.resolve(&host, addr);
    }
    let client = match builder.build() {
        Ok(c) => c,
        Err(e) => {
            return RouteMetric {
                route: route_label.to_string(),
                ttfb_ms: 0.0,
                speed_bps: 0.0,
                bytes_read: 0,
                resolved_ip: resolved_ip_str,
                error: Some(e.to_string()),
            };
        }
    };

    let range_hdr = format!("bytes=0-{}", chunk_bytes.saturating_sub(1));
    let start = Instant::now();
    let resp = match client.get(url).header(RANGE, range_hdr).send().await {
        Ok(r) => r,
        Err(e) => {
            return RouteMetric {
                route: route_label.to_string(),
                ttfb_ms: 0.0,
                speed_bps: 0.0,
                bytes_read: 0,
                resolved_ip: resolved_ip_str,
                error: Some(e.to_string()),
            };
        }
    };
    let ttfb_ms = start.elapsed().as_secs_f64() * 1000.0;

    let body = match resp.bytes().await {
        Ok(b) => b,
        Err(e) => {
            return RouteMetric {
                route: route_label.to_string(),
                ttfb_ms,
                speed_bps: 0.0,
                bytes_read: 0,
                resolved_ip: resolved_ip_str,
                error: Some(e.to_string()),
            };
        }
    };

    let total_secs = start.elapsed().as_secs_f64().max(0.0005);
    let read_len = body.len();
    RouteMetric {
        route: route_label.to_string(),
        ttfb_ms,
        speed_bps: read_len as f64 / total_secs,
        bytes_read: read_len,
        resolved_ip: resolved_ip_str,
        error: None,
    }
}

/// Benchmarks direct ISP connection, optional DoH-resolved CDN edges, and optional Cloudflare WARP.
/// Always restores the initial WARP connection state after probing.
pub async fn benchmark_routes<R: CommandRunner>(
    target_url: &str,
    config: RouteBenchmarkConfig,
    warp: Option<&WarpController<R>>,
) -> Result<BenchmarkReport, NetBoostError> {
    let parsed = Url::parse(target_url)?;
    let host = parsed.host_str().unwrap_or_default().to_string();
    let port = parsed.port_or_known_default().unwrap_or(443);

    // 1. Direct route baseline
    let direct = probe_chunk(
        target_url,
        "direct",
        None,
        config.chunk_bytes,
        config.timeout_secs,
    )
    .await;

    let mut candidates = Vec::new();

    // 2. DoH edge candidates
    if config.test_doh && !host.is_empty() && !is_local_host(&host) {
        let edges = benchmark_doh_resolvers(&host, port, &config.doh_resolvers).await;
        if let Some(best_edge) = edges.into_iter().next() {
            let label = format!("doh:{}", best_edge.resolver);
            let sock = SocketAddr::new(best_edge.resolved_ip, port);
            let metric = probe_chunk(
                target_url,
                &label,
                Some((host.clone(), sock)),
                config.chunk_bytes,
                config.timeout_secs,
            )
            .await;
            candidates.push(metric);
        }
    }

    // 3. Cloudflare WARP candidate (strictly restoring initial connection state!)
    if config.test_warp {
        if let Some(ctrl) = warp {
            if ctrl.is_installed() {
                let was_connected = ctrl.status().map(|s| s.is_connected()).unwrap_or(false);
                if !was_connected && ctrl.connect().is_ok() {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                }
                let warp_metric = probe_chunk(
                    target_url,
                    "warp",
                    None,
                    config.chunk_bytes,
                    config.timeout_secs,
                )
                .await;
                if !was_connected {
                    let _ = ctrl.disconnect();
                }
                candidates.push(warp_metric);
            }
        }
    }

    let mut best_route = direct.route.clone();
    let mut best_speed = direct.speed_bps;
    for cand in &candidates {
        if cand.error.is_none() && cand.speed_bps > best_speed {
            best_speed = cand.speed_bps;
            best_route = cand.route.clone();
        }
    }

    let speedup_pct = if direct.speed_bps > 0.0 {
        ((best_speed - direct.speed_bps) / direct.speed_bps) * 100.0
    } else {
        0.0
    };

    Ok(BenchmarkReport {
        target_url: target_url.to_string(),
        direct,
        candidates,
        best_route,
        speedup_pct: speedup_pct.max(0.0),
    })
}

fn is_local_host(host: &str) -> bool {
    host == "localhost" || host == "127.0.0.1" || host == "::1"
}
