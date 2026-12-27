use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_util::sync::CancellationToken;
use tracing::debug;

use crate::error::NetBoostError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyStats {
    pub bind_addr: SocketAddr,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub active_connections: u64,
    pub total_requests: u64,
}

#[derive(Default)]
struct ProxyCounters {
    rx_bytes: AtomicU64,
    tx_bytes: AtomicU64,
    active_connections: AtomicU64,
    total_requests: AtomicU64,
}

pub struct LocalProxyHandle {
    bind_addr: SocketAddr,
    counters: Arc<ProxyCounters>,
    cancel: CancellationToken,
}

impl LocalProxyHandle {
    pub fn bind_addr(&self) -> SocketAddr {
        self.bind_addr
    }

    pub fn stats(&self) -> ProxyStats {
        ProxyStats {
            bind_addr: self.bind_addr,
            rx_bytes: self.counters.rx_bytes.load(Ordering::Relaxed),
            tx_bytes: self.counters.tx_bytes.load(Ordering::Relaxed),
            active_connections: self.counters.active_connections.load(Ordering::Relaxed),
            total_requests: self.counters.total_requests.load(Ordering::Relaxed),
        }
    }

    pub fn shutdown(&self) {
        self.cancel.cancel();
    }
}

/// Pure network-level local HTTP + HTTPS `CONNECT` proxy bound to `127.0.0.1:<port>`.
/// Never performs TLS MITM or certificate interception — `CONNECT` tunnels raw TCP bytes.
pub struct LocalProxyServer;

impl LocalProxyServer {
    pub async fn start(port: u16) -> Result<LocalProxyHandle, NetBoostError> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let bind_addr = listener.local_addr()?;
        let counters = Arc::new(ProxyCounters::default());
        let cancel = CancellationToken::new();

        let client = reqwest::Client::builder()
            .pool_max_idle_per_host(32)
            .tcp_nodelay(true)
            .build()?;

        let accept_cancel = cancel.clone();
        let accept_counters = counters.clone();

        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = accept_cancel.cancelled() => break,
                    accept_res = listener.accept() => {
                        let Ok((stream, _)) = accept_res else {
                            continue;
                        };
                        let counters = accept_counters.clone();
                        let client = client.clone();
                        tokio::spawn(async move {
                            counters.active_connections.fetch_add(1, Ordering::Relaxed);
                            let _ = handle_client(stream, client, &counters).await;
                            counters.active_connections.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                }
            }
        });

        Ok(LocalProxyHandle {
            bind_addr,
            counters,
            cancel,
        })
    }
}

async fn handle_client(
    mut client_stream: TcpStream,
    http_client: reqwest::Client,
    counters: &ProxyCounters,
) -> Result<(), NetBoostError> {
    let mut buf = vec![0u8; 8192];
    let n = client_stream.read(&mut buf).await?;
    if n == 0 {
        return Ok(());
    }
    counters.tx_bytes.fetch_add(n as u64, Ordering::Relaxed);
    counters.total_requests.fetch_add(1, Ordering::Relaxed);

    let req_text = String::from_utf8_lossy(&buf[..n]);
    let first_line = req_text.lines().next().unwrap_or_default();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or_default();
    let target = parts.next().unwrap_or_default();

    if method.eq_ignore_ascii_case("CONNECT") {
        // Pure TCP tunnel for HTTPS — zero TLS interception.
        let mut upstream = match TcpStream::connect(target).await {
            Ok(s) => s,
            Err(e) => {
                let _ = client_stream
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
                    .await;
                return Err(NetBoostError::ProxyError(format!(
                    "CONNECT upstream {target} failed: {e}"
                )));
            }
        };
        client_stream
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;

        let (to_upstream, to_client) =
            tokio::io::copy_bidirectional(&mut client_stream, &mut upstream).await?;
        counters.tx_bytes.fetch_add(to_upstream, Ordering::Relaxed);
        counters.rx_bytes.fetch_add(to_client, Ordering::Relaxed);
        debug!("tunnel closed for {target}: tx={to_upstream} rx={to_client}");
        return Ok(());
    }

    // Plain HTTP forwarding via connection-pooled reqwest client.
    if target.starts_with("http://") || target.starts_with("https://") {
        let req_method = method.parse::<reqwest::Method>().unwrap_or(reqwest::Method::GET);
        let resp = http_client.request(req_method, target).send().await?;
        let status = resp.status();
        let headers = resp.headers().clone();
        let body = resp.bytes().await?;

        let mut head = format!(
            "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n",
            status.as_u16(),
            status.canonical_reason().unwrap_or("OK"),
            body.len()
        );
        for (k, v) in headers.iter() {
            let name = k.as_str();
            if name.eq_ignore_ascii_case("content-length")
                || name.eq_ignore_ascii_case("transfer-encoding")
                || name.eq_ignore_ascii_case("connection")
            {
                continue;
            }
            if let Ok(val) = v.to_str() {
                head.push_str(&format!("{name}: {val}\r\n"));
            }
        }
        head.push_str("\r\n");

        client_stream.write_all(head.as_bytes()).await?;
        client_stream.write_all(&body).await?;
        counters
            .rx_bytes
            .fetch_add((head.len() + body.len()) as u64, Ordering::Relaxed);
        return Ok(());
    }

    client_stream
        .write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n")
        .await?;
    Ok(())
}
