use std::io::{Cursor, Write};
use std::net::SocketAddr;

use axum::http::{header, StatusCode};
use axum::response::Response;
use axum::routing::get;
use axum::Router;
use core_providers::linux::parse_apt_print_uris;
use core_providers::{
    install_pipeline, select_best_asset, uninstall_package, InstallTarget, PipelineOptions,
    ReleaseAsset,
};
use core_state::StateStore;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

fn make_zip_bytes(bin_name: &str, payload: &[u8]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
        let mut writer = ZipWriter::new(&mut cursor);
        let opts = SimpleFileOptions::default().unix_permissions(0o755);
        writer.start_file(format!("bin/{bin_name}"), opts).unwrap();
        writer.write_all(payload).unwrap();
        writer.finish().unwrap();
    }
    cursor.into_inner()
}

#[test]
fn select_best_asset_handles_os_arch_and_skips_signatures() {
    let assets = vec![
        ReleaseAsset {
            name: "tool-1.0-x86_64-apple-darwin.tar.gz".into(),
            download_url: "https://example/mac".into(),
            size: Some(100),
        },
        ReleaseAsset {
            name: "tool-1.0-x86_64-unknown-linux-musl.tar.zst".into(),
            download_url: "https://example/linux-x64-zst".into(),
            size: Some(100),
        },
        ReleaseAsset {
            name: "tool-1.0-x86_64-unknown-linux-musl.tar.zst.sha256".into(),
            download_url: "https://example/linux-x64-sha".into(),
            size: Some(100),
        },
        ReleaseAsset {
            name: "tool-1.0-aarch64-unknown-linux-gnu.tar.gz".into(),
            download_url: "https://example/linux-arm64".into(),
            size: Some(100),
        },
        ReleaseAsset {
            name: "tool-1.0-x86_64-pc-windows-msvc.zip".into(),
            download_url: "https://example/win-x64-zip".into(),
            size: Some(100),
        },
        ReleaseAsset {
            name: "tool-1.0-aarch64-pc-windows-msvc.zip".into(),
            download_url: "https://example/win-arm64-zip".into(),
            size: Some(100),
        },
    ];

    assert_eq!(
        select_best_asset(&assets, "linux", "x86_64")
            .unwrap()
            .download_url,
        "https://example/linux-x64-zst"
    );
    assert_eq!(
        select_best_asset(&assets, "linux", "aarch64")
            .unwrap()
            .download_url,
        "https://example/linux-arm64"
    );
    assert_eq!(
        select_best_asset(&assets, "windows", "x86_64")
            .unwrap()
            .download_url,
        "https://example/win-x64-zip"
    );
    assert_eq!(
        select_best_asset(&assets, "windows", "aarch64")
            .unwrap()
            .download_url,
        "https://example/win-arm64-zip"
    );
}

#[test]
fn install_target_parser_variants() {
    assert!(matches!(
        InstallTarget::parse("BurntSushi/ripgrep").unwrap(),
        InstallTarget::GitHubRelease { owner, repo, tag: None } if owner == "BurntSushi" && repo == "ripgrep"
    ));
    assert!(matches!(
        InstallTarget::parse("BurntSushi/ripgrep@14.1.1").unwrap(),
        InstallTarget::GitHubRelease { tag: Some(t), .. } if t == "14.1.1"
    ));
    assert!(matches!(
        InstallTarget::parse("gitlab:group/project@v2.0").unwrap(),
        InstallTarget::GitLabRelease { project_path, tag: Some(t) } if project_path == "group/project" && t == "v2.0"
    ));
    assert!(matches!(
        InstallTarget::parse("apt:ripgrep").unwrap(),
        InstallTarget::AptPackage { name } if name == "ripgrep"
    ));
    assert!(matches!(
        InstallTarget::parse("https://example.com/tool.zip").unwrap(),
        InstallTarget::DirectUrl { .. }
    ));
    assert!(matches!(
        InstallTarget::parse("/tmp/app.deb").unwrap(),
        InstallTarget::LocalDeb { .. }
    ));
    assert!(matches!(
        InstallTarget::parse("/tmp/app.AppImage").unwrap(),
        InstallTarget::LocalAppImage { .. }
    ));
    assert!(matches!(
        InstallTarget::parse("setup.msi").unwrap(),
        InstallTarget::LocalWindowsInstaller { .. }
    ));
}

#[test]
fn apt_print_uris_parser() {
    let sample = "\
'http://archive.ubuntu.com/ubuntu/pool/universe/r/rust-ripgrep/ripgrep_14.1.0-1_amd64.deb' ripgrep_14.1.0-1_amd64.deb 1456789 SHA256:abcdef
'http://archive.ubuntu.com/ubuntu/pool/main/f/foo/foo_1.0.deb' foo_1.0.deb 999 SHA256:1234
";
    let entries = parse_apt_print_uris(sample);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].filename, "ripgrep_14.1.0-1_amd64.deb");
    assert_eq!(entries[0].size, 1_456_789);
    assert_eq!(entries[1].filename, "foo_1.0.deb");
}

#[tokio::test]
async fn end_to_end_pipeline_install_and_uninstall() {
    let alpha_bin = if cfg!(windows) { "alpha.exe" } else { "alpha" };
    let beta_bin = if cfg!(windows) { "beta.exe" } else { "beta" };
    let zip_a = make_zip_bytes(alpha_bin, b"#!/bin/sh\necho alpha\n");
    let zip_b = make_zip_bytes(beta_bin, b"#!/bin/sh\necho beta\n");

    let app = Router::new()
        .route(
            "/alpha.zip",
            get(move || {
                let data = zip_a.clone();
                async move {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_LENGTH, data.len())
                        .body(axum::body::Body::from(data))
                        .unwrap()
                }
            }),
        )
        .route(
            "/beta.zip",
            get(move || {
                let data = zip_b.clone();
                async move {
                    Response::builder()
                        .status(StatusCode::OK)
                        .header(header::CONTENT_LENGTH, data.len())
                        .body(axum::body::Body::from(data))
                        .unwrap()
                }
            }),
        );

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let tmp = tempfile::tempdir().unwrap();
    let store = StateStore::open_in_memory().unwrap();
    let opts = PipelineOptions::for_root(tmp.path(), Some(store.clone()));

    let targets = vec![
        InstallTarget::parse(&format!("http://{addr}/alpha.zip")).unwrap(),
        InstallTarget::parse(&format!("http://{addr}/beta.zip")).unwrap(),
    ];

    let results = install_pipeline(targets, opts, None, CancellationToken::new()).await;
    assert_eq!(results.len(), 2);
    for res in results {
        let pkg = res.unwrap();
        assert!(pkg.install_path.exists());
        assert!(!pkg.bin_paths.is_empty());
        assert!(pkg.bin_paths[0].exists());
    }
    assert_eq!(store.list_packages().unwrap().len(), 2);

    // Uninstall alpha and verify files + DB row removed.
    assert!(uninstall_package(&store, "alpha").unwrap());
    assert!(store.get_package_by_name("alpha").unwrap().is_none());
    assert!(!tmp.path().join("apps/alpha").exists());
    assert!(!tmp.path().join("bin").join(alpha_bin).exists());
    assert_eq!(store.list_packages().unwrap().len(), 1);
}
