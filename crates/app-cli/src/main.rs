#![cfg_attr(not(test), deny(clippy::unwrap_used))]

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use core_downloader::batch::{download_batch, parse_batch_urls, BatchOptions};
use core_downloader::{
    download_dash, download_hls, download_http, download_with_ytdlp, inspect_torrent_file,
    DownloadEvent, DownloadOptions, TorrentEngine, TorrentOptions,
};
use core_extractor::extract_atomic;
use core_netboost::{
    benchmark_routes, AutoBoostPolicy, LocalProxyServer, NetworkRestoreGuard,
    RouteBenchmarkConfig, SystemCommandRunner, SystemDnsHealthChecker, WarpController,
    DEFAULT_DNS_PROBE_HOST, DEFAULT_DNS_PROBE_TIMEOUT,
};
use core_providers::{install_pipeline, uninstall_package, InstallTarget, PipelineOptions};
use core_state::{AppConfig, ChecksumSpec, StateStore};
use indicatif::{ProgressBar, ProgressStyle};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Parser)]
#[command(
    name = "tachyon",
    version,
    about = "Tachyon — multi-threaded downloader, pipeline package installer, and network accelerator"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Download a file, magnet/torrent, HLS/DASH stream, or batch URL list
    Get {
        /// URL, magnet: link, or path to .torrent file (optional when --batch is provided)
        source: Option<String>,
        /// Path to a text file containing one URL per line
        #[arg(long)]
        batch: Option<PathBuf>,
        /// Output directory
        #[arg(short, long)]
        output_dir: Option<PathBuf>,
        /// Parallel connections per file (1..=32)
        #[arg(short, long, default_value_t = 16)]
        connections: usize,
        /// Optional speed limit in bytes per second
        #[arg(long)]
        limit: Option<u64>,
        /// Expected SHA-256 hex digest
        #[arg(long)]
        sha256: Option<String>,
        /// Expected BLAKE3 hex digest
        #[arg(long)]
        blake3: Option<String>,
        /// Preserve remote URL directory structure in batch mode
        #[arg(long)]
        preserve_structure: bool,
        /// Max concurrent files in batch mode
        #[arg(long, default_value_t = 3)]
        parallel: usize,
        /// List files in a .torrent without downloading
        #[arg(long)]
        list_files: bool,
        /// Comma-separated file indices to download selectively from a torrent
        #[arg(long)]
        files: Option<String>,
        /// Enable sequential torrent download mode
        #[arg(long)]
        sequential: bool,
        /// Upload rate limit in bytes per second for BitTorrent
        #[arg(long)]
        upload_limit: Option<u64>,
        /// Force yt-dlp adapter for streaming web links
        #[arg(long)]
        ytdlp: bool,
    },
    /// Install one or more targets through the 3-stage pipeline
    Install {
        /// Targets (URL, owner/repo[@tag], gitlab:group/proj[@tag], apt:pkg, .deb, .AppImage, .msi, .exe, archive)
        #[arg(required = true)]
        targets: Vec<String>,
        /// Parallel connections per download
        #[arg(short, long, default_value_t = 16)]
        connections: usize,
    },
    /// Remove an installed package by name
    Remove {
        /// Package name
        name: String,
    },
    /// Extract an archive (.zip, .tar.gz, .tar.xz, .tar.zst, .7z) atomically
    Extract {
        /// Archive path
        archive: PathBuf,
        /// Destination directory
        #[arg(short, long)]
        output_dir: PathBuf,
        /// Expected SHA-256 hex digest
        #[arg(long)]
        sha256: Option<String>,
        /// Expected BLAKE3 hex digest
        #[arg(long)]
        blake3: Option<String>,
    },
    /// List recorded downloads and/or installed packages
    List {
        /// Show installed packages instead of downloads
        #[arg(long)]
        packages: bool,
    },
    /// Benchmark direct ISP, DoH edges, and Cloudflare WARP routes for a URL
    Bench {
        /// Target URL to benchmark
        url: String,
        /// Include Cloudflare WARP probe (restores initial WARP state afterward)
        #[arg(long)]
        warp: bool,
        /// Skip DoH resolver benchmarking
        #[arg(long)]
        no_doh: bool,
    },
    /// Boost a target URL/domain with optional auto-WARP and split tunneling
    Boost {
        /// Target URL or hostname
        target: String,
        /// Automatically toggle WARP only if speedup exceeds --threshold percent
        #[arg(long)]
        auto: bool,
        /// Minimum speedup threshold percentage
        #[arg(long, default_value_t = 25.0)]
        threshold: f64,
        /// Add host to WARP split tunnel for this session
        #[arg(long)]
        split_tunnel: bool,
    },
    /// Start local connection-pooled HTTP/CONNECT accelerator proxy on 127.0.0.1
    Proxy {
        /// Local port to listen on
        #[arg(long, default_value_t = 18080)]
        port: u16,
    },
}

fn build_checksum(sha256: Option<String>, blake3: Option<String>) -> Option<ChecksumSpec> {
    if let Some(h) = sha256 {
        Some(ChecksumSpec::Sha256(h))
    } else {
        blake3.map(ChecksumSpec::Blake3)
    }
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: &[&str] = &["B", "KiB", "MiB", "GiB", "TiB"];
    let mut val = bytes as f64;
    let mut idx = 0;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if idx == 0 {
        format!("{bytes} B")
    } else {
        format!("{val:.2} {}", UNITS[idx])
    }
}

fn parse_file_indices(raw: &str) -> Result<Vec<usize>, String> {
    raw.split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.parse::<usize>().map_err(|_| format!("invalid file index '{s}'")))
        .collect()
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_target(false)
        .init();

    let cli = Cli::parse();
    let cfg = AppConfig::load_or_default().unwrap_or_default();
    let store = AppConfig::default_db_path()
        .ok()
        .and_then(|p| StateStore::open(&p).ok());

    match run(cli, cfg, store).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli, cfg: AppConfig, store: Option<StateStore>) -> Result<(), String> {
    match cli.command {
        Commands::Get {
            source,
            batch,
            output_dir,
            connections,
            limit,
            sha256,
            blake3,
            preserve_structure,
            parallel,
            list_files,
            files,
            sequential,
            upload_limit,
            ytdlp,
        } => {
            let out_dir = output_dir.unwrap_or(cfg.download_dir);
            let cancel = CancellationToken::new();

            if let Some(batch_file) = batch {
                let raw = std::fs::read_to_string(&batch_file).map_err(|e| {
                    format!("failed to read batch file {}: {e}", batch_file.display())
                })?;
                let urls = parse_batch_urls(&raw);
                if urls.is_empty() {
                    return Err("batch file contains no URLs".into());
                }
                println!("Downloading {} URLs (parallel={parallel})...", urls.len());
                let results = download_batch(
                    urls,
                    BatchOptions {
                        output_dir: out_dir,
                        max_concurrent_files: parallel,
                        preserve_structure,
                        connections_per_file: connections.clamp(1, 32),
                        speed_limit_bps: limit,
                    },
                    None,
                    cancel,
                )
                .await;
                let mut failures = 0usize;
                for item in results {
                    match item.result {
                        Ok(out) => println!(
                            "OK  {} -> {} ({})",
                            item.url,
                            out.output_path.display(),
                            human_bytes(out.total_bytes)
                        ),
                        Err(e) => {
                            failures += 1;
                            eprintln!("ERR {} -> {e}", item.url);
                        }
                    }
                }
                if failures > 0 {
                    return Err(format!("{failures} batch downloads failed"));
                }
                return Ok(());
            }

            let url = source.ok_or_else(|| "provide a <SOURCE> or --batch <FILE>".to_string())?;
            let lower = url.to_ascii_lowercase();

            // Torrent inspection / download
            if lower.ends_with(".torrent") || url.starts_with("magnet:") {
                if list_files && lower.ends_with(".torrent") {
                    let meta = inspect_torrent_file(Path::new(&url)).map_err(|e| e.to_string())?;
                    println!("Torrent:   {}", meta.name);
                    println!("Info hash: {}", meta.info_hash);
                    println!("Total:     {}", human_bytes(meta.total_size));
                    for f in meta.files {
                        println!("  [{}] {} ({})", f.index, f.path, human_bytes(f.size));
                    }
                    return Ok(());
                }
                let only_files = match files {
                    Some(raw) => Some(parse_file_indices(&raw)?),
                    None => None,
                };
                let engine = TorrentEngine::new(
                    out_dir.clone(),
                    true,
                    upload_limit.or(cfg.torrent_upload_limit_bps),
                    limit,
                )
                .await
                .map_err(|e| e.to_string())?;
                println!("Starting BitTorrent download into {}...", out_dir.display());
                engine
                    .download(
                        &url,
                        TorrentOptions {
                            output_dir: out_dir,
                            only_files,
                            sequential,
                            upload_limit_bps: upload_limit.or(cfg.torrent_upload_limit_bps),
                            download_limit_bps: limit,
                            enable_dht: true,
                        },
                        None,
                        cancel,
                    )
                    .await
                    .map_err(|e| e.to_string())?;
                engine.stop().await;
                println!("Torrent download completed.");
                return Ok(());
            }

            // yt-dlp adapter
            if ytdlp {
                println!("Downloading via yt-dlp into {}...", out_dir.display());
                download_with_ytdlp(&url, &out_dir, None, cancel)
                    .await
                    .map_err(|e| e.to_string())?;
                println!("yt-dlp download completed.");
                return Ok(());
            }

            // Native HLS / DASH segmented streaming
            if lower.contains(".m3u8") {
                let target = out_dir.join("stream.mp4");
                download_hls(&url, &target, connections.clamp(1, 32), None, cancel)
                    .await
                    .map_err(|e| e.to_string())?;
                println!("Saved HLS stream to {}", target.display());
                return Ok(());
            }
            if lower.contains(".mpd") {
                let target = out_dir.join("stream.mp4");
                download_dash(&url, &target, connections.clamp(1, 32), None, cancel)
                    .await
                    .map_err(|e| e.to_string())?;
                println!("Saved DASH stream to {}", target.display());
                return Ok(());
            }

            // Direct HTTP/HTTPS segmented download
            let (tx, mut rx) = mpsc::channel(128);
            let pb = ProgressBar::new(0);
            if let Ok(style) = ProgressStyle::with_template(
                "{spinner:.cyan} [{bar:32.cyan/blue}] {bytes}/{total_bytes} ({bytes_per_sec}) {msg}",
            ) {
                pb.set_style(style.progress_chars("=>-"));
            }

            let pb_clone = pb.clone();
            let ev_task = tokio::spawn(async move {
                while let Some(ev) = rx.recv().await {
                    match ev {
                        DownloadEvent::Probed {
                            total_size,
                            filename,
                            connections,
                            supports_ranges,
                            ..
                        } => {
                            if let Some(total) = total_size {
                                pb_clone.set_length(total);
                            }
                            let mode = if supports_ranges {
                                format!("{connections} streams")
                            } else {
                                "1 stream".to_string()
                            };
                            pb_clone.set_message(format!("{filename} ({mode})"));
                        }
                        DownloadEvent::Progress { downloaded, .. } => {
                            pb_clone.set_position(downloaded);
                        }
                        DownloadEvent::Completed { total_bytes, .. } => {
                            pb_clone.set_position(total_bytes);
                            pb_clone.finish_with_message("done");
                        }
                        DownloadEvent::Failed { error, .. } => {
                            pb_clone.abandon_with_message(format!("failed: {error}"));
                        }
                        _ => {}
                    }
                }
            });

            let opts = DownloadOptions {
                output_dir: out_dir,
                connections: connections.clamp(1, 32),
                speed_limit_bps: limit,
                expected_checksum: build_checksum(sha256, blake3),
                store,
                ..DownloadOptions::default()
            };

            let result = download_http(&url, opts, Some(tx), cancel).await;
            let _ = ev_task.await;
            let out = result.map_err(|e| e.to_string())?;
            println!("Saved:    {}", out.output_path.display());
            println!("Size:     {}", human_bytes(out.total_bytes));
            println!("SHA-256:  {}", out.sha256);
            println!("BLAKE3:   {}", out.blake3);
            if out.work_steals > 0 {
                println!("Steals:   {} work-stealing handoffs", out.work_steals);
            }
            Ok(())
        }
        Commands::Install {
            targets,
            connections,
        } => {
            let mut parsed = Vec::with_capacity(targets.len());
            for raw in targets {
                parsed.push(InstallTarget::parse(&raw).map_err(|e| e.to_string())?);
            }
            let root = AppConfig::project_dirs()
                .map(|d| d.data_local_dir().to_path_buf())
                .unwrap_or_else(|_| PathBuf::from(".tachyon"));
            let bin_dir = AppConfig::default_bin_dir().unwrap_or_else(|_| root.join("bin"));
            let opts = PipelineOptions {
                apps_dir: root.join("apps"),
                bin_dir,
                shortcuts_dir: root.join("applications"),
                connections: connections.clamp(1, 32),
                create_shortcuts: true,
                store,
            };

            let results = install_pipeline(parsed, opts, None, CancellationToken::new()).await;
            let mut failures = 0usize;
            for res in results {
                match res {
                    Ok(pkg) => println!(
                        "Installed {} ({}) via {}",
                        pkg.name,
                        pkg.version.as_deref().unwrap_or("unversioned"),
                        pkg.provider
                    ),
                    Err(e) => {
                        failures += 1;
                        eprintln!("Install error: {e}");
                    }
                }
            }
            if failures > 0 {
                return Err(format!("{failures} package(s) failed to install"));
            }
            Ok(())
        }
        Commands::Remove { name } => {
            let store = store.ok_or_else(|| "state database unavailable".to_string())?;
            if uninstall_package(&store, &name).map_err(|e| e.to_string())? {
                println!("Removed {name}");
                Ok(())
            } else {
                Err(format!("package '{name}' not found"))
            }
        }
        Commands::Extract {
            archive,
            output_dir,
            sha256,
            blake3,
        } => {
            let spec = build_checksum(sha256, blake3);
            let res = extract_atomic(&archive, &output_dir, spec.as_ref())
                .map_err(|e| e.to_string())?;
            println!(
                "Extracted {} files to {} (sha256: {})",
                res.files.len(),
                res.dest_dir.display(),
                res.sha256
            );
            Ok(())
        }
        Commands::List { packages } => {
            let Some(store) = store else {
                println!("No state database available.");
                return Ok(());
            };
            if packages {
                let pkgs = store.list_packages().map_err(|e| e.to_string())?;
                if pkgs.is_empty() {
                    println!("No installed packages yet.");
                } else {
                    println!("Installed packages ({}):", pkgs.len());
                    for p in pkgs {
                        println!(
                            "  {} ({}) [{}] -> {}",
                            p.name,
                            p.version.as_deref().unwrap_or("?"),
                            p.provider,
                            p.install_path.display()
                        );
                    }
                }
                return Ok(());
            }
            let downloads = store.list_downloads().map_err(|e| e.to_string())?;
            if downloads.is_empty() {
                println!("No recorded downloads yet.");
            } else {
                println!("Downloads ({}):", downloads.len());
                for d in downloads {
                    let size = d.total_size.map(human_bytes).unwrap_or_else(|| "?".into());
                    println!(
                        "  [{:?}] {} ({}) -> {}",
                        d.status,
                        d.filename,
                        size,
                        d.dest_path.display()
                    );
                }
            }
            Ok(())
        }
        Commands::Bench { url, warp, no_doh } => {
            let ctrl = WarpController::system();
            let cfg_bench = RouteBenchmarkConfig {
                test_doh: !no_doh,
                test_warp: warp,
                doh_resolvers: cfg.doh_resolvers,
                ..Default::default()
            };
            let report = benchmark_routes::<SystemCommandRunner>(
                &url,
                cfg_bench,
                Some(&ctrl),
            )
            .await
            .map_err(|e| e.to_string())?;
            println!(
                "Direct: {:>10.2} KiB/s (TTFB {:.1} ms)",
                report.direct.speed_bps / 1024.0,
                report.direct.ttfb_ms
            );
            for cand in &report.candidates {
                if let Some(err) = &cand.error {
                    println!("  {}: error ({err})", cand.route);
                } else {
                    println!(
                        "  {}: {:>10.2} KiB/s (TTFB {:.1} ms)",
                        cand.route,
                        cand.speed_bps / 1024.0,
                        cand.ttfb_ms
                    );
                }
            }
            println!(
                "Best route: {} (+{:.1}%)",
                report.best_route, report.speedup_pct
            );
            Ok(())
        }
        Commands::Boost {
            target,
            auto,
            threshold,
            split_tunnel,
        } => {
            let ctrl = std::sync::Arc::new(WarpController::system());
            if !ctrl.is_installed() {
                return Err("warp-cli is not installed; install Cloudflare WARP to use route boosting".into());
            }
            let status = ctrl.status().map_err(|e| e.to_string())?;
            println!("WARP initial status: {status:?}");
            let mut guard =
                NetworkRestoreGuard::capture(ctrl.clone()).map_err(|e| e.to_string())?;
            let dns_checker = SystemDnsHealthChecker::new();
            if auto && target.starts_with("http") {
                let policy = AutoBoostPolicy::new(threshold);
                let report = benchmark_routes(
                    &target,
                    RouteBenchmarkConfig {
                        test_warp: true,
                        ..Default::default()
                    },
                    Some(ctrl.as_ref()),
                )
                .await
                .map_err(|e| e.to_string())?;
                if let Some(w) = report.candidates.iter().find(|c| c.route == "warp") {
                    if policy.should_boost(report.direct.speed_bps, w.speed_bps) {
                        guard
                            .engage_warp_checked(
                                &dns_checker,
                                DEFAULT_DNS_PROBE_HOST,
                                DEFAULT_DNS_PROBE_TIMEOUT,
                            )
                            .map_err(|e| e.to_string())?;
                        println!("Auto-boost engaged (+{:.1}% speedup)", report.speedup_pct);
                    } else {
                        println!(
                            "Direct route kept (WARP speedup {:.1}% < {:.1}% threshold)",
                            report.speedup_pct, threshold
                        );
                    }
                }
            } else {
                guard
                    .engage_warp_checked(
                        &dns_checker,
                        DEFAULT_DNS_PROBE_HOST,
                        DEFAULT_DNS_PROBE_TIMEOUT,
                    )
                    .map_err(|e| e.to_string())?;
            }
            if split_tunnel {
                let host = target
                    .trim_start_matches("https://")
                    .trim_start_matches("http://")
                    .split('/')
                    .next()
                    .unwrap_or(&target);
                guard
                    .add_split_tunnel_host(host)
                    .map_err(|e| e.to_string())?;
                println!("Added split-tunnel host: {host}");
            }
            println!("Boost active. Press Ctrl+C to stop and restore initial network state.");
            let _ = tokio::signal::ctrl_c().await;
            if let Some(report) = guard
                .restore_checked(
                    &dns_checker,
                    DEFAULT_DNS_PROBE_HOST,
                    DEFAULT_DNS_PROBE_TIMEOUT,
                )
                .map_err(|e| e.to_string())?
            {
                if let Some(warning) = report.warning {
                    eprintln!("warning: {warning}");
                }
            }
            println!("Initial network state restored.");
            Ok(())
        }
        Commands::Proxy { port } => {
            let proxy = LocalProxyServer::start(port)
                .await
                .map_err(|e| e.to_string())?;
            println!(
                "Tachyon local HTTP/CONNECT proxy listening on http://{}",
                proxy.bind_addr()
            );
            println!("Press Ctrl+C to stop.");
            let _ = tokio::signal::ctrl_c().await;
            let stats = proxy.stats();
            proxy.shutdown();
            println!(
                "Proxy stopped. Requests: {}, Rx: {}, Tx: {}",
                stats.total_requests,
                human_bytes(stats.rx_bytes),
                human_bytes(stats.tx_bytes)
            );
            Ok(())
        }
    }
}
