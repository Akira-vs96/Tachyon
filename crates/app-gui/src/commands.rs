use std::path::PathBuf;
use std::sync::Arc;

use core_downloader::{
    detect_media_tools, download_dash, download_hls, download_http, DownloadEvent,
    DownloadOptions,
};
use core_netboost::{
    benchmark_routes, BenchmarkReport, LocalProxyServer, ProcessNetStats, RouteBenchmarkConfig,
    SystemCommandRunner, SystemDnsHealthChecker, DEFAULT_DNS_PROBE_HOST, DEFAULT_DNS_PROBE_TIMEOUT,
};
use core_providers::{install_pipeline, uninstall_package, InstallTarget, PipelineOptions};
use core_state::{AppConfig, InstalledPackage};
use tauri::State;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::state::{EnvironmentStatus, GuiState, GuiTransferItem};

#[tauri::command]
pub async fn list_downloads(state: State<'_, Arc<GuiState>>) -> Result<Vec<GuiTransferItem>, String> {
    let map = state.transfers.lock().await;
    Ok(map.values().cloned().collect())
}

#[tauri::command]
pub async fn start_download(
    state: State<'_, Arc<GuiState>>,
    source: String,
    connections: usize,
) -> Result<String, String> {
    let task_id = uuid::Uuid::new_v4().to_string();
    let lower = source.to_ascii_lowercase();
    let kind = if source.starts_with("magnet:") {
        "magnet"
    } else if lower.ends_with(".torrent") {
        "torrent"
    } else if lower.contains(".m3u8") {
        "hls"
    } else if lower.contains(".mpd") {
        "dash"
    } else {
        "http"
    };

    let filename = source
        .split('/')
        .next_back()
        .and_then(|s| s.split('?').next())
        .filter(|s| !s.is_empty())
        .unwrap_or("download.bin")
        .to_string();

    let item = GuiTransferItem {
        id: task_id.clone(),
        source: source.clone(),
        kind: kind.to_string(),
        filename,
        dest_path: state.config.download_dir.display().to_string(),
        total_size: None,
        downloaded: 0,
        status: "queued".to_string(),
        speed_bps: 0.0,
        connections: connections.clamp(1, 32),
        supports_ranges: false,
        sha256: None,
        blake3: None,
        work_steals: 0,
        segments: Vec::new(),
        error_message: None,
    };

    state.transfers.lock().await.insert(task_id.clone(), item);
    let cancel = CancellationToken::new();
    state
        .cancel_tokens
        .lock()
        .await
        .insert(task_id.clone(), cancel.clone());

    let shared = state.inner().clone();
    let out_dir = state.config.download_dir.clone();
    let store = state.store.clone();
    let tid = task_id.clone();

    tokio::spawn(async move {
        let (tx, mut rx) = mpsc::channel::<DownloadEvent>(128);
        let state_ev = shared.clone();
        let ev_tid = tid.clone();
        let ev_loop = tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                let mut map = state_ev.transfers.lock().await;
                let Some(entry) = map.get_mut(&ev_tid) else {
                    continue;
                };
                match ev {
                    DownloadEvent::Probed {
                        total_size,
                        supports_ranges,
                        filename,
                        connections,
                        ..
                    } => {
                        entry.total_size = total_size;
                        entry.supports_ranges = supports_ranges;
                        entry.filename = filename;
                        entry.connections = connections;
                        entry.status = "downloading".to_string();
                    }
                    DownloadEvent::Progress {
                        downloaded,
                        total,
                        speed_bps,
                        segments,
                        ..
                    } => {
                        entry.downloaded = downloaded;
                        if total.is_some() {
                            entry.total_size = total;
                        }
                        entry.speed_bps = speed_bps;
                        entry.segments = segments;
                        entry.status = "downloading".to_string();
                    }
                    DownloadEvent::WorkStolen { .. } => {
                        entry.work_steals += 1;
                    }
                    DownloadEvent::Completed {
                        output_path,
                        total_bytes,
                        sha256,
                        blake3,
                        ..
                    } => {
                        entry.dest_path = output_path.display().to_string();
                        entry.downloaded = total_bytes;
                        entry.total_size = Some(total_bytes);
                        entry.speed_bps = 0.0;
                        entry.sha256 = Some(sha256);
                        entry.blake3 = Some(blake3);
                        entry.status = "completed".to_string();
                    }
                    DownloadEvent::Failed { error, .. } => {
                        entry.status = "failed".to_string();
                        entry.speed_bps = 0.0;
                        entry.error_message = Some(error);
                    }
                    _ => {}
                }
            }
        });

        let dl_res = if lower.contains(".m3u8") {
            let dest = out_dir.join("stream.mp4");
            download_hls(&source, &dest, connections.clamp(1, 32), Some(tx), cancel)
                .await
                .map(|_| ())
        } else if lower.contains(".mpd") {
            let dest = out_dir.join("stream.mp4");
            download_dash(&source, &dest, connections.clamp(1, 32), Some(tx), cancel)
                .await
                .map(|_| ())
        } else {
            download_http(
                &source,
                DownloadOptions {
                    output_dir: out_dir,
                    connections: connections.clamp(1, 32),
                    task_id: Some(tid.clone()),
                    store,
                    ..DownloadOptions::default()
                },
                Some(tx),
                cancel,
            )
            .await
            .map(|_| ())
        };

        let _ = ev_loop.await;
        if let Err(err) = dl_res {
            let mut map = shared.transfers.lock().await;
            if let Some(entry) = map.get_mut(&tid) {
                entry.status = "failed".to_string();
                entry.error_message = Some(err.to_string());
            }
        }
        shared.cancel_tokens.lock().await.remove(&tid);
    });

    Ok(task_id)
}

#[tauri::command]
pub async fn cancel_download(
    state: State<'_, Arc<GuiState>>,
    task_id: String,
) -> Result<(), String> {
    if let Some(tok) = state.cancel_tokens.lock().await.remove(&task_id) {
        tok.cancel();
    }
    state.transfers.lock().await.remove(&task_id);
    if let Some(store) = &state.store {
        let _ = store.delete_download(&task_id);
    }
    Ok(())
}

#[tauri::command]
pub async fn list_packages(state: State<'_, Arc<GuiState>>) -> Result<Vec<InstalledPackage>, String> {
    let Some(store) = &state.store else {
        return Ok(Vec::new());
    };
    store.list_packages().map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn install_package(
    state: State<'_, Arc<GuiState>>,
    target: String,
) -> Result<InstalledPackage, String> {
    let parsed = InstallTarget::parse(&target).map_err(|e| e.to_string())?;
    let root = AppConfig::project_dirs()
        .map(|d| d.data_local_dir().to_path_buf())
        .unwrap_or_else(|_| PathBuf::from(".tachyon"));
    let bin_dir = AppConfig::default_bin_dir().unwrap_or_else(|_| root.join("bin"));
    let opts = PipelineOptions {
        apps_dir: root.join("apps"),
        bin_dir,
        shortcuts_dir: root.join("applications"),
        connections: state.config.clamped_connections(),
        create_shortcuts: true,
        store: state.store.clone(),
    };
    let mut results = install_pipeline(vec![parsed], opts, None, CancellationToken::new()).await;
    results
        .pop()
        .ok_or_else(|| "no installation result returned".to_string())?
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn remove_package(
    state: State<'_, Arc<GuiState>>,
    name: String,
) -> Result<bool, String> {
    let store = state
        .store
        .as_ref()
        .ok_or_else(|| "SQLite database unavailable".to_string())?;
    uninstall_package(store, &name).map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn get_env_status(state: State<'_, Arc<GuiState>>) -> Result<EnvironmentStatus, String> {
    let media = detect_media_tools();
    let warp_installed = state.warp.is_installed();
    let warp_status = if warp_installed {
        state
            .warp
            .status()
            .map(|s| format!("{s:?}").to_ascii_lowercase())
            .unwrap_or_else(|_| "unknown".to_string())
    } else {
        "not_installed".to_string()
    };

    let (proxy_addr, proxy_rx_bytes, proxy_tx_bytes, proxy_requests) = {
        let guard = state.proxy.lock().await;
        if let Some(handle) = guard.as_ref() {
            let st = handle.stats();
            (
                Some(st.bind_addr.to_string()),
                st.rx_bytes,
                st.tx_bytes,
                st.total_requests,
            )
        } else {
            (None, 0, 0, 0)
        }
    };

    let split_tunnel_hosts = if warp_installed {
        state.warp.list_split_tunnel_hosts().unwrap_or_default()
    } else {
        Vec::new()
    };

    Ok(EnvironmentStatus {
        warp_installed,
        warp_status,
        yt_dlp: media.yt_dlp.is_some(),
        ffmpeg: media.ffmpeg.is_some(),
        proxy_addr,
        proxy_rx_bytes,
        proxy_tx_bytes,
        proxy_requests,
        split_tunnel_hosts,
        db_ready: state.store.is_some(),
    })
}

#[tauri::command]
pub async fn sample_processes(state: State<'_, Arc<GuiState>>) -> Result<Vec<ProcessNetStats>, String> {
    let mut watcher = state.watcher.lock().await;
    Ok(watcher.sample(15))
}

#[tauri::command]
pub async fn run_route_benchmark(
    state: State<'_, Arc<GuiState>>,
    url: String,
    test_warp: bool,
) -> Result<BenchmarkReport, String> {
    let cfg = RouteBenchmarkConfig {
        test_doh: true,
        test_warp,
        doh_resolvers: state.config.doh_resolvers.clone(),
        ..Default::default()
    };
    benchmark_routes::<SystemCommandRunner>(&url, cfg, Some(state.warp.as_ref()))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn toggle_proxy(
    state: State<'_, Arc<GuiState>>,
    enable: bool,
    port: u16,
) -> Result<Option<String>, String> {
    let mut guard = state.proxy.lock().await;
    if !enable {
        if let Some(handle) = guard.take() {
            handle.shutdown();
        }
        return Ok(None);
    }
    if let Some(existing) = guard.as_ref() {
        return Ok(Some(existing.bind_addr().to_string()));
    }
    let handle = LocalProxyServer::start(port)
        .await
        .map_err(|e| e.to_string())?;
    let addr = handle.bind_addr().to_string();
    *guard = Some(handle);
    Ok(Some(addr))
}

#[tauri::command]
pub async fn set_warp_connection(
    state: State<'_, Arc<GuiState>>,
    connect: bool,
) -> Result<String, String> {
    let dns = SystemDnsHealthChecker::new();
    if connect {
        state
            .warp
            .connect_checked(&dns, DEFAULT_DNS_PROBE_HOST, DEFAULT_DNS_PROBE_TIMEOUT)
            .map_err(|e| e.to_string())?;
    } else {
        let report = state
            .warp
            .disconnect_checked(&dns, DEFAULT_DNS_PROBE_HOST, DEFAULT_DNS_PROBE_TIMEOUT)
            .map_err(|e| e.to_string())?;
        if let Some(warning) = report.warning {
            return Err(warning);
        }
    }
    let status = state.warp.status().map_err(|e| e.to_string())?;
    Ok(format!("{status:?}").to_ascii_lowercase())
}
