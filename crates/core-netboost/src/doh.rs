use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;

pub const DEFAULT_DOH_RESOLVERS: &[&str] = &[
    "https://1.1.1.1/dns-query",
    "https://8.8.8.8/dns-query",
    "https://9.9.9.9/dns-query",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DohEdgeResult {
    pub resolver: String,
    pub resolved_ip: IpAddr,
    pub dns_ms: f64,
    pub tcp_connect_ms: Option<f64>,
}

#[derive(Debug, Deserialize)]
struct DohJsonResponse {
    #[serde(rename = "Answer")]
    answer: Option<Vec<DohAnswer>>,
}

#[derive(Debug, Deserialize)]
struct DohAnswer {
    #[serde(rename = "type")]
    record_type: u16,
    data: String,
}

/// Queries Cloudflare, Google, and Quad9 JSON DoH endpoints for `host` and probes
/// TCP connect latency on `port` to find the fastest reachable edge IP.
pub async fn benchmark_doh_resolvers(
    host: &str,
    port: u16,
    resolvers: &[String],
) -> Vec<DohEdgeResult> {
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()
    {
        Ok(c) => c,
        Err(_) => return Vec::new(),
    };

    let mut handles = Vec::with_capacity(resolvers.len());
    for resolver in resolvers {
        let client = client.clone();
        let resolver = resolver.clone();
        let host = host.to_string();

        handles.push(tokio::spawn(async move {
            let start = Instant::now();
            let resp = client
                .get(&resolver)
                .query(&[("name", host.as_str()), ("type", "A")])
                .header("Accept", "application/dns-json")
                .send()
                .await
                .ok()?;
            let body: DohJsonResponse = resp.json().await.ok()?;
            let dns_ms = start.elapsed().as_secs_f64() * 1000.0;

            let ips: Vec<IpAddr> = body
                .answer
                .unwrap_or_default()
                .into_iter()
                .filter(|a| a.record_type == 1)
                .filter_map(|a| a.data.parse::<IpAddr>().ok())
                .collect();

            let mut best: Option<DohEdgeResult> = None;
            for ip in ips.into_iter().take(4) {
                let tcp_start = Instant::now();
                let addr = SocketAddr::new(ip, port);
                let tcp_ms = match tokio::time::timeout(
                    Duration::from_secs(2),
                    TcpStream::connect(addr),
                )
                .await
                {
                    Ok(Ok(_)) => Some(tcp_start.elapsed().as_secs_f64() * 1000.0),
                    _ => None,
                };
                let candidate = DohEdgeResult {
                    resolver: resolver.clone(),
                    resolved_ip: ip,
                    dns_ms,
                    tcp_connect_ms: tcp_ms,
                };
                match &best {
                    None => best = Some(candidate),
                    Some(prev) => {
                        let c_lat = candidate.tcp_connect_ms.unwrap_or(f64::MAX);
                        let p_lat = prev.tcp_connect_ms.unwrap_or(f64::MAX);
                        if c_lat < p_lat {
                            best = Some(candidate);
                        }
                    }
                }
            }
            best
        }));
    }

    let mut results = Vec::new();
    for h in handles {
        if let Ok(Some(res)) = h.await {
            results.push(res);
        }
    }
    results.sort_by(|a, b| {
        let la = a.tcp_connect_ms.unwrap_or(f64::MAX);
        let lb = b.tcp_connect_ms.unwrap_or(f64::MAX);
        la.partial_cmp(&lb).unwrap_or(std::cmp::Ordering::Equal)
    });
    results
}
