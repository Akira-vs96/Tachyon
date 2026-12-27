use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use core_netboost::warp::parse_warp_status;
use core_netboost::{
    benchmark_routes, parse_resolv_conf_warp_dns, AutoBoostPolicy, CommandOutput, CommandRunner,
    DnsHealthChecker, DnsHealthReport, LocalProxyServer, NetBoostError, NetworkRestoreGuard,
    ProcessAutoBooster, RouteBenchmarkConfig, WarpController, WarpStatus,
};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone)]
struct MockRunner {
    available: bool,
    calls: Arc<Mutex<Vec<Vec<String>>>>,
    responses: Arc<Mutex<VecDeque<Result<CommandOutput, NetBoostError>>>>,
}

impl MockRunner {
    fn new(available: bool, responses: Vec<CommandOutput>) -> Self {
        Self {
            available,
            calls: Arc::new(Mutex::new(Vec::new())),
            responses: Arc::new(Mutex::new(responses.into_iter().map(Ok).collect())),
        }
    }

    fn recorded_calls(&self) -> Vec<Vec<String>> {
        self.calls.lock().unwrap().clone()
    }
}

impl CommandRunner for MockRunner {
    fn is_available(&self, _program: &str) -> bool {
        self.available
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<CommandOutput, NetBoostError> {
        let mut entry = vec![program.to_string()];
        entry.extend(args.iter().map(|s| (*s).to_string()));
        self.calls.lock().unwrap().push(entry);
        self.responses
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| {
                Ok(CommandOutput {
                    success: true,
                    stdout: String::new(),
                    stderr: String::new(),
                })
            })
    }
}

#[test]
fn warp_status_parser_json_and_text() {
    assert_eq!(
        parse_warp_status(r#"{"status": "Connected", "reason": "NetworkHealthy"}"#),
        WarpStatus::Connected
    );
    assert_eq!(
        parse_warp_status(r#"{"status": "Disconnected"}"#),
        WarpStatus::Disconnected
    );
    assert_eq!(
        parse_warp_status(r#"{"status": "Connecting"}"#),
        WarpStatus::Connecting
    );
    assert_eq!(
        parse_warp_status("Status update: Connected\nNetwork: healthy"),
        WarpStatus::Connected
    );
    assert_eq!(
        parse_warp_status("Status update: Disconnected"),
        WarpStatus::Disconnected
    );
}

#[test]
fn warp_controller_missing_binary_and_split_tunnel() {
    let missing = WarpController::new(MockRunner::new(false, vec![]));
    assert!(!missing.is_installed());
    assert!(matches!(
        missing.status(),
        Err(NetBoostError::WarpNotInstalled { .. })
    ));

    let mock = MockRunner::new(
        true,
        vec![
            CommandOutput {
                success: true,
                stdout: "example.com\ncdn.example.net\n".into(),
                stderr: String::new(),
            },
            CommandOutput {
                success: true,
                stdout: "Success\n".into(),
                stderr: String::new(),
            },
        ],
    );
    let ctrl = WarpController::new(mock.clone());
    let hosts = ctrl.list_split_tunnel_hosts().unwrap();
    assert_eq!(hosts, vec!["example.com", "cdn.example.net"]);
    ctrl.add_split_tunnel_host("dl.example.org").unwrap();
    assert_eq!(mock.recorded_calls().len(), 2);
}

#[test]
fn auto_boost_threshold_boundaries() {
    let policy = AutoBoostPolicy::new(25.0);
    assert!(!policy.should_boost(100.0, 120.0)); // +20%
    assert!(!policy.should_boost(100.0, 100.0)); // 0%
    assert!(!policy.should_boost(100.0, 80.0)); // slower
    assert!(policy.should_boost(100.0, 125.0)); // exact +25%
    assert!(policy.should_boost(100.0, 130.0)); // +30%
}

#[test]
fn restore_guard_disconnects_only_if_initially_disconnected() {
    // Case 1: initially disconnected -> engage -> restore calls disconnect + removes split tunnel host
    let mock_off = MockRunner::new(
        true,
        vec![
            CommandOutput {
                success: true,
                stdout: r#"{"status": "Disconnected"}"#.into(),
                stderr: String::new(),
            },
            CommandOutput {
                success: true,
                stdout: "Success".into(),
                stderr: String::new(),
            },
            CommandOutput {
                success: true,
                stdout: "Success".into(),
                stderr: String::new(),
            },
            CommandOutput {
                success: true,
                stdout: "Success".into(),
                stderr: String::new(),
            },
            CommandOutput {
                success: true,
                stdout: "Success".into(),
                stderr: String::new(),
            },
        ],
    );
    let ctrl_off = Arc::new(WarpController::new(mock_off.clone()));
    {
        let mut guard = NetworkRestoreGuard::capture(ctrl_off).unwrap();
        assert!(!guard.initial_connected());
        guard.engage_warp().unwrap();
        guard.add_split_tunnel_host("cdn.test").unwrap();
        guard.restore().unwrap();
    }
    let calls = mock_off.recorded_calls();
    assert!(calls.iter().any(|c| c.contains(&"connect".to_string())));
    assert!(calls.iter().any(|c| c.contains(&"remove".to_string()) && c.contains(&"cdn.test".to_string())));
    assert!(calls.iter().any(|c| c.contains(&"disconnect".to_string())));

    // Case 2: initially connected -> engage -> restore MUST NOT call disconnect
    let mock_on = MockRunner::new(
        true,
        vec![CommandOutput {
            success: true,
            stdout: r#"{"status": "Connected"}"#.into(),
            stderr: String::new(),
        }],
    );
    let ctrl_on = Arc::new(WarpController::new(mock_on.clone()));
    {
        let mut guard = NetworkRestoreGuard::capture(ctrl_on).unwrap();
        assert!(guard.initial_connected());
        guard.engage_warp().unwrap();
        guard.restore().unwrap();
    }
    let calls_on = mock_on.recorded_calls();
    assert!(!calls_on.iter().any(|c| c.contains(&"disconnect".to_string())));
}

#[test]
fn process_auto_booster_engages_and_restores() {
    let mut booster = ProcessAutoBooster::new(500_000.0, 2);
    assert_eq!(booster.observe(0.0), None);
    assert_eq!(booster.observe(100_000.0), Some(true));
    assert!(booster.is_boosted());
    assert_eq!(booster.observe(0.0), None); // tick 1
    assert_eq!(booster.observe(0.0), Some(false)); // tick 2 -> restore
    assert!(!booster.is_boosted());
}

#[tokio::test]
async fn local_proxy_http_forwarding_and_connect_tunnel() {
    // Mock HTTP server
    let payload = vec![b'T'; 8192];
    let payload_clone = payload.clone();
    let app = Router::new().route(
        "/hello",
        get(move || {
            let body = payload_clone.clone();
            async move { (StatusCode::OK, body) }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let http_addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    // Mock echo TCP server for CONNECT tunnel test
    let echo_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let echo_addr: SocketAddr = echo_listener.local_addr().unwrap();
    tokio::spawn(async move {
        if let Ok((mut s, _)) = echo_listener.accept().await {
            let mut b = [0u8; 64];
            if let Ok(n) = s.read(&mut b).await {
                let _ = s.write_all(&b[..n]).await;
            }
        }
    });

    let proxy = LocalProxyServer::start(0).await.unwrap();
    let proxy_addr = proxy.bind_addr();

    // 1. Test HTTP forwarding through proxy
    let mut c = TcpStream::connect(proxy_addr).await.unwrap();
    let req = format!("GET http://{http_addr}/hello HTTP/1.1\r\nHost: {http_addr}\r\nConnection: close\r\n\r\n");
    c.write_all(req.as_bytes()).await.unwrap();
    let mut resp = Vec::new();
    c.read_to_end(&mut resp).await.unwrap();
    let resp_str = String::from_utf8_lossy(&resp);
    assert!(resp_str.contains("200 OK"));
    assert!(resp_str.contains("TTTT"));

    // 2. Test CONNECT pure TCP tunnel (no MITM)
    let mut t = TcpStream::connect(proxy_addr).await.unwrap();
    let connect_req = format!("CONNECT {echo_addr} HTTP/1.1\r\nHost: {echo_addr}\r\n\r\n");
    t.write_all(connect_req.as_bytes()).await.unwrap();
    let mut header_buf = [0u8; 64];
    let n = t.read(&mut header_buf).await.unwrap();
    assert!(String::from_utf8_lossy(&header_buf[..n]).contains("200 Connection Established"));
    t.write_all(b"ping-tunnel").await.unwrap();
    let mut echo_buf = [0u8; 32];
    let m = t.read(&mut echo_buf).await.unwrap();
    assert_eq!(&echo_buf[..m], b"ping-tunnel");

    let stats = proxy.stats();
    assert!(stats.total_requests >= 2);
    assert!(stats.rx_bytes > 0 && stats.tx_bytes > 0);
    proxy.shutdown();
}

#[tokio::test]
async fn route_benchmark_against_local_server() {
    let data = vec![b'X'; 64 * 1024];
    let app = Router::new().route(
        "/chunk",
        get(move || {
            let body = data.clone();
            async move { (StatusCode::OK, body) }
        }),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let cfg = RouteBenchmarkConfig {
        chunk_bytes: 64 * 1024,
        test_doh: false,
        test_warp: false,
        ..Default::default()
    };
    let report = benchmark_routes::<MockRunner>(&format!("http://{addr}/chunk"), cfg, None)
        .await
        .unwrap();
    assert_eq!(report.best_route, "direct");
    assert_eq!(report.direct.bytes_read, 64 * 1024);
    assert!(report.direct.speed_bps > 0.0);
}

struct MockDnsChecker {
    report: DnsHealthReport,
}

impl DnsHealthChecker for MockDnsChecker {
    fn check_dns(&self, _host: &str, _timeout: Duration) -> DnsHealthReport {
        self.report.clone()
    }
}

#[test]
fn resolv_conf_warp_dns_detection() {
    assert!(parse_resolv_conf_warp_dns(
        "# generated by cloudflare-warp\nnameserver 127.0.2.2\nnameserver 127.0.2.3\n"
    ));
    assert!(parse_resolv_conf_warp_dns("nameserver 127.0.2.3\n"));
    assert!(!parse_resolv_conf_warp_dns("# nameserver 127.0.2.2\nnameserver 1.1.1.1\n"));
    assert!(!parse_resolv_conf_warp_dns("nameserver 192.168.1.1\n"));
}

#[test]
fn engage_warp_checked_rolls_back_when_dns_stalls() {
    let mock = MockRunner::new(
        true,
        vec![
            CommandOutput {
                success: true,
                stdout: r#"{"status": "Disconnected"}"#.into(),
                stderr: String::new(),
            },
            CommandOutput {
                success: true,
                stdout: "Success".into(),
                stderr: String::new(),
            },
            CommandOutput {
                success: true,
                stdout: "Success".into(),
                stderr: String::new(),
            },
        ],
    );
    let ctrl = Arc::new(WarpController::new(mock.clone()));
    let mut guard = NetworkRestoreGuard::capture(ctrl).unwrap();

    let stalled_dns = MockDnsChecker {
        report: DnsHealthReport {
            healthy: false,
            resolver_hint: Some("127.0.2.2 / 127.0.2.3 (cloudflare-warp)".into()),
            warning: Some("DNS stuck on 127.0.2.2 / 127.0.2.3".into()),
        },
    };

    let err = guard
        .engage_warp_checked(&stalled_dns, "one.one.one.one", Duration::from_secs(1))
        .unwrap_err();
    assert!(matches!(err, NetBoostError::DnsStalled { .. }));
    assert!(err.to_string().contains("127.0.2.2"));

    let calls = mock.recorded_calls();
    assert!(calls.iter().any(|c| c.contains(&"connect".to_string())));
    assert!(calls.iter().any(|c| c.contains(&"disconnect".to_string())));
}

#[test]
fn restore_checked_warns_when_dns_stays_unhealthy() {
    let mock = MockRunner::new(
        true,
        vec![
            CommandOutput {
                success: true,
                stdout: r#"{"status": "Disconnected"}"#.into(),
                stderr: String::new(),
            },
            CommandOutput {
                success: true,
                stdout: "Success".into(),
                stderr: String::new(),
            },
            CommandOutput {
                success: true,
                stdout: "Success".into(),
                stderr: String::new(),
            },
        ],
    );
    let ctrl = Arc::new(WarpController::new(mock));
    let mut guard = NetworkRestoreGuard::capture(ctrl).unwrap();
    let healthy_dns = MockDnsChecker {
        report: DnsHealthReport::ok(),
    };
    guard
        .engage_warp_checked(&healthy_dns, "one.one.one.one", Duration::from_secs(1))
        .unwrap();

    let stuck_dns = MockDnsChecker {
        report: DnsHealthReport {
            healthy: false,
            resolver_hint: Some("127.0.2.2 / 127.0.2.3 (cloudflare-warp)".into()),
            warning: Some("Restart NetworkManager if DNS remains stuck on 127.0.2.2".into()),
        },
    };
    let report = guard
        .restore_checked(&stuck_dns, "one.one.one.one", Duration::from_secs(1))
        .unwrap()
        .unwrap();
    assert!(!report.healthy);
    assert!(report.warning.unwrap().contains("127.0.2.2"));
}
