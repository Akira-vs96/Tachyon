use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::extract::{Path as AxumPath, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use bytes::Bytes;
use core_downloader::batch::{download_batch, parse_batch_urls, BatchOptions};
use core_downloader::{download_http, DownloadEvent, DownloadOptions};
use core_state::{ChecksumSpec, StateStore};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
struct MockState {
    data: Arc<Vec<u8>>,
    drop_once_counter: Arc<AtomicUsize>,
}

fn make_deterministic_data(len: usize) -> Vec<u8> {
    (0..len).map(|i| ((i * 31 + 17) % 251) as u8).collect()
}

fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

fn parse_range_header(headers: &HeaderMap, total: usize) -> Option<(usize, usize)> {
    let val = headers.get(header::RANGE)?.to_str().ok()?;
    let spec = val.strip_prefix("bytes=")?;
    let (start_s, end_s) = spec.split_once('-')?;
    let start = start_s.parse::<usize>().ok()?;
    let end = if end_s.is_empty() {
        total.saturating_sub(1)
    } else {
        end_s.parse::<usize>().ok()?.min(total.saturating_sub(1))
    };
    if start > end || start >= total {
        return None;
    }
    Some((start, end))
}

async fn handle_range_file(State(state): State<MockState>, headers: HeaderMap) -> Response {
    let total = state.data.len();
    if let Some((start, end)) = parse_range_header(&headers, total) {
        let slice = state.data[start..=end].to_vec();
        Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, slice.len())
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
            .header(header::ETAG, "\"mock-v1\"")
            .body(Body::from(slice))
            .unwrap()
    } else {
        Response::builder()
            .status(StatusCode::OK)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, total)
            .header(header::ETAG, "\"mock-v1\"")
            .body(Body::from(state.data.as_ref().clone()))
            .unwrap()
    }
}

async fn handle_no_range_file(State(state): State<MockState>) -> Response {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_LENGTH, state.data.len())
        .body(Body::from(state.data.as_ref().clone()))
        .unwrap()
}

async fn handle_slow_first_segment(State(state): State<MockState>, headers: HeaderMap) -> Response {
    let total = state.data.len();
    if let Some((start, end)) = parse_range_header(&headers, total) {
        let slice = state.data[start..=end].to_vec();
        let is_slow_first = start == 0 && end > 0;
        let stream = futures_util::stream::unfold(
            (slice, 0usize, is_slow_first),
            |(buf, pos, slow)| async move {
                if pos >= buf.len() {
                    return None;
                }
                let step = if slow { 1024 } else { 16 * 1024 };
                if slow && pos > 0 {
                    tokio::time::sleep(Duration::from_millis(6)).await;
                }
                let next = (pos + step).min(buf.len());
                let chunk = Bytes::copy_from_slice(&buf[pos..next]);
                Some((Ok::<Bytes, Infallible>(chunk), (buf, next, slow)))
            },
        );
        Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, end - start + 1)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
            .header(header::ETAG, "\"slow-v1\"")
            .body(Body::from_stream(stream))
            .unwrap()
    } else {
        Response::builder()
            .status(StatusCode::OK)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, total)
            .header(header::ETAG, "\"slow-v1\"")
            .body(Body::from(state.data.as_ref().clone()))
            .unwrap()
    }
}

async fn handle_flaky_file(State(state): State<MockState>, headers: HeaderMap) -> Response {
    let total = state.data.len();
    if let Some((start, end)) = parse_range_header(&headers, total) {
        // Drop first non-probe range request halfway through.
        if end > start && state.drop_once_counter.fetch_add(1, Ordering::SeqCst) == 0 {
            let full = state.data[start..=end].to_vec();
            let half = full.len() / 2;
            let partial = full[..half].to_vec();
            let stream = futures_util::stream::iter(vec![
                Ok::<Bytes, std::io::Error>(Bytes::from(partial)),
                Err(std::io::Error::new(
                    std::io::ErrorKind::ConnectionReset,
                    "simulated disconnect",
                )),
            ]);
            return Response::builder()
                .status(StatusCode::PARTIAL_CONTENT)
                .header(header::ACCEPT_RANGES, "bytes")
                .header(header::CONTENT_LENGTH, full.len())
                .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
                .body(Body::from_stream(stream))
                .unwrap();
        }
        let slice = state.data[start..=end].to_vec();
        Response::builder()
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::ACCEPT_RANGES, "bytes")
            .header(header::CONTENT_LENGTH, slice.len())
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{total}"))
            .body(Body::from(slice))
            .unwrap()
    } else {
        (StatusCode::OK, state.data.as_ref().clone()).into_response()
    }
}

async fn handle_batch_file(
    State(state): State<MockState>,
    AxumPath((dir, name)): AxumPath<(String, String)>,
) -> Response {
    let payload = format!("{dir}/{name}:{}", state.data.len());
    Response::builder()
        .status(StatusCode::OK)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CONTENT_LENGTH, payload.len())
        .body(Body::from(payload))
        .unwrap()
}

async fn spawn_mock_server(data: Vec<u8>) -> (SocketAddr, tokio::task::JoinHandle<()>) {
    let state = MockState {
        data: Arc::new(data),
        drop_once_counter: Arc::new(AtomicUsize::new(0)),
    };
    let app = Router::new()
        .route("/file.bin", get(handle_range_file))
        .route("/no-range.bin", get(handle_no_range_file))
        .route("/slow-first.bin", get(handle_slow_first_segment))
        .route("/flaky.bin", get(handle_flaky_file))
        .route("/series/:dir/:name", get(handle_batch_file))
        .with_state(state);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (addr, handle)
}

#[tokio::test]
async fn multi_segment_download_and_checksums() {
    let data = make_deterministic_data(512 * 1024);
    let expected_sha = sha256_hex(&data);
    let expected_b3 = blake3::hash(&data).to_hex().to_string();
    let (addr, _srv) = spawn_mock_server(data.clone()).await;

    let tmp = tempfile::tempdir().unwrap();
    let store = StateStore::open_in_memory().unwrap();
    let opts = DownloadOptions {
        output_dir: tmp.path().to_path_buf(),
        connections: 8,
        min_segment_size: 4 * 1024,
        expected_checksum: Some(ChecksumSpec::Sha256(expected_sha.clone())),
        store: Some(store.clone()),
        ..DownloadOptions::default()
    };

    let url = format!("http://{addr}/file.bin");
    let out = download_http(&url, opts, None, CancellationToken::new())
        .await
        .unwrap();

    assert!(out.used_multi_segment);
    assert_eq!(out.total_bytes, data.len() as u64);
    assert_eq!(out.sha256, expected_sha);
    assert_eq!(out.blake3, expected_b3);
    assert_eq!(std::fs::read(&out.output_path).unwrap(), data);
    assert_eq!(store.list_downloads().unwrap().len(), 1);
}

#[tokio::test]
async fn work_stealing_triggers_on_slow_segment() {
    let data = make_deterministic_data(512 * 1024);
    let expected_sha = sha256_hex(&data);
    let (addr, _srv) = spawn_mock_server(data.clone()).await;

    let tmp = tempfile::tempdir().unwrap();
    let (tx, mut rx) = mpsc::channel(128);
    let opts = DownloadOptions {
        output_dir: tmp.path().to_path_buf(),
        connections: 4,
        min_segment_size: 8 * 1024,
        ..DownloadOptions::default()
    };

    let url = format!("http://{addr}/slow-first.bin");
    let out = download_http(&url, opts, Some(tx), CancellationToken::new())
        .await
        .unwrap();

    let mut steal_events = 0usize;
    while let Ok(ev) = rx.try_recv() {
        if matches!(ev, DownloadEvent::WorkStolen { .. }) {
            steal_events += 1;
        }
    }

    assert_eq!(out.sha256, expected_sha);
    assert_eq!(std::fs::read(&out.output_path).unwrap(), data);
    assert!(
        out.work_steals > 0 && steal_events > 0,
        "expected work stealing to fire when segment 0 is throttled"
    );
}

#[tokio::test]
async fn disconnects_retry_and_resume_cleanly() {
    let data = make_deterministic_data(256 * 1024);
    let expected_sha = sha256_hex(&data);
    let (addr, _srv) = spawn_mock_server(data.clone()).await;

    let tmp = tempfile::tempdir().unwrap();
    let opts = DownloadOptions {
        output_dir: tmp.path().to_path_buf(),
        connections: 4,
        min_segment_size: 4 * 1024,
        max_retries: 3,
        base_backoff_ms: 20,
        ..DownloadOptions::default()
    };

    let url = format!("http://{addr}/flaky.bin");
    let out = download_http(&url, opts, None, CancellationToken::new())
        .await
        .unwrap();

    assert_eq!(out.sha256, expected_sha);
    assert_eq!(std::fs::read(&out.output_path).unwrap(), data);
}

#[tokio::test]
async fn fallback_when_no_accept_ranges() {
    let data = make_deterministic_data(128 * 1024);
    let expected_sha = sha256_hex(&data);
    let (addr, _srv) = spawn_mock_server(data.clone()).await;

    let tmp = tempfile::tempdir().unwrap();
    let opts = DownloadOptions {
        output_dir: tmp.path().to_path_buf(),
        connections: 8,
        min_segment_size: 4 * 1024,
        ..DownloadOptions::default()
    };

    let url = format!("http://{addr}/no-range.bin");
    let out = download_http(&url, opts, None, CancellationToken::new())
        .await
        .unwrap();

    assert!(!out.used_multi_segment);
    assert_eq!(out.sha256, expected_sha);
    assert_eq!(std::fs::read(&out.output_path).unwrap(), data);
}

#[tokio::test]
async fn rate_limiter_and_batch_preserve_structure() {
    let data = make_deterministic_data(64 * 1024);
    let (addr, _srv) = spawn_mock_server(data).await;

    let tmp = tempfile::tempdir().unwrap();
    let list = format!(
        "# comment line\n\nhttp://{addr}/series/ep1/part1.txt\nhttp://{addr}/series/ep2/part2.txt\n"
    );
    let urls = parse_batch_urls(&list);
    assert_eq!(urls.len(), 2);

    let batch_opts = BatchOptions {
        output_dir: tmp.path().to_path_buf(),
        max_concurrent_files: 2,
        preserve_structure: true,
        connections_per_file: 4,
        speed_limit_bps: None,
    };

    let results = download_batch(urls, batch_opts, None, CancellationToken::new()).await;
    assert_eq!(results.len(), 2);
    for res in results {
        let out = res.result.unwrap();
        assert!(out.output_path.exists());
    }
    assert!(tmp.path().join("series/ep1/part1.txt").exists());
    assert!(tmp.path().join("series/ep2/part2.txt").exists());

    // Quick rate limiter sanity check (64 KiB @ 256 KiB/s should take >= 100ms).
    let start = Instant::now();
    let limited_opts = DownloadOptions {
        output_dir: tmp.path().join("limited"),
        connections: 1,
        speed_limit_bps: Some(256 * 1024),
        ..DownloadOptions::default()
    };
    let out = download_http(
        &format!("http://{addr}/no-range.bin"),
        limited_opts,
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(out.total_bytes, 64 * 1024);
    assert!(start.elapsed() >= Duration::from_millis(80));
}
