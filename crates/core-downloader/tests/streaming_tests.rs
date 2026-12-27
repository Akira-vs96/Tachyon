use std::net::SocketAddr;

use axum::extract::Path as AxumPath;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;
use core_downloader::{download_dash, download_hls, parse_ytdlp_progress};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

fn segment_bytes(index: usize) -> Vec<u8> {
    format!("SEG-{index:02}-PAYLOAD-DATA|").into_bytes()
}

async fn spawn_stream_server() -> SocketAddr {
    let app = Router::new()
        .route(
            "/master.m3u8",
            get(|| async {
                let body = "\
#EXTM3U
#EXT-X-STREAM-INF:BANDWIDTH=800000
low.m3u8
#EXT-X-STREAM-INF:BANDWIDTH=4500000
high.m3u8
";
                (StatusCode::OK, body)
            }),
        )
        .route(
            "/high.m3u8",
            get(|| async {
                let mut body = String::from("#EXTM3U\n#EXT-X-TARGETDURATION:4\n");
                for i in 0..6 {
                    body.push_str(&format!("#EXTINF:4.0,\nseg/{i}.ts\n"));
                }
                body.push_str("#EXT-X-ENDLIST\n");
                (StatusCode::OK, body)
            }),
        )
        .route(
            "/low.m3u8",
            get(|| async { (StatusCode::NOT_FOUND, "should pick high variant") }),
        )
        .route(
            "/manifest.mpd",
            get(|| async {
                let xml = r#"<?xml version="1.0"?>
<MPD type="static">
  <Period>
    <AdaptationSet>
      <Representation>
        <SegmentList>
          <Initialization sourceURL="seg/0.ts"/>
          <SegmentURL media="seg/1.ts"/>
          <SegmentURL media="seg/2.ts"/>
          <SegmentURL media="seg/3.ts"/>
        </SegmentList>
      </Representation>
    </AdaptationSet>
  </Period>
</MPD>"#;
                (StatusCode::OK, xml)
            }),
        )
        .route(
            "/seg/:name",
            get(|AxumPath(name): AxumPath<String>| async move {
                let idx_s = name.strip_suffix(".ts").unwrap_or("0");
                let idx = idx_s.parse::<usize>().unwrap_or(0);
                (StatusCode::OK, segment_bytes(idx)).into_response()
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    addr
}

#[tokio::test]
async fn hls_master_selects_best_variant_and_stitches_in_order() {
    let addr = spawn_stream_server().await;
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("video.ts");

    download_hls(
        &format!("http://{addr}/master.m3u8"),
        &out,
        4,
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();

    let mut expected = Vec::new();
    for i in 0..6 {
        expected.extend_from_slice(&segment_bytes(i));
    }
    assert_eq!(std::fs::read(&out).unwrap(), expected);
}

#[tokio::test]
async fn dash_mpd_downloads_and_stitches_in_order() {
    let addr = spawn_stream_server().await;
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("dash_out.m4s");

    download_dash(
        &format!("http://{addr}/manifest.mpd"),
        &out,
        3,
        None,
        CancellationToken::new(),
    )
    .await
    .unwrap();

    let mut expected = Vec::new();
    for i in 0..4 {
        expected.extend_from_slice(&segment_bytes(i));
    }
    assert_eq!(std::fs::read(&out).unwrap(), expected);
}

#[test]
fn ytdlp_progress_line_parser() {
    let line = "[download]  42.3% of   15.20MiB at    3.50MiB/s ETA 00:02";
    let (pct, speed) = parse_ytdlp_progress(line).unwrap();
    assert!((pct - 42.3).abs() < 0.01);
    let s = speed.unwrap();
    assert!((s - 3.5 * 1024.0 * 1024.0).abs() < 10.0);

    assert!(parse_ytdlp_progress("[info] Downloading 1 format(s)").is_none());
}
