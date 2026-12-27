#![cfg_attr(not(test), deny(clippy::unwrap_used))]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use core_downloader::batch::{download_batch, parse_batch_urls, BatchOptions};
use core_downloader::{download_http, DownloadEvent, DownloadOptions};
use core_extractor::extract_atomic;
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
    /// Download a file or batch list of URLs using segmented HTTP Range work-stealing
    Get {
        /// URL to download (optional when --batch is provided)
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
    /// List recorded downloads and installed packages
    List,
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
        } => {
            let out_dir = output_dir.unwrap_or(cfg.download_dir);
            let cancel = CancellationToken::new();

            if let Some(batch_file) = batch {
                let raw = std::fs::read_to_string(&batch_file)
                    .map_err(|e| format!("failed to read batch file {}: {e}", batch_file.display()))?;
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

            let url = source.ok_or_else(|| "provide a <SOURCE> URL or --batch <FILE>".to_string())?;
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
                        DownloadEvent::WorkStolen { .. } => {}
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
        Commands::List => {
            let Some(store) = store else {
                println!("No state database available.");
                return Ok(());
            };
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
    }
}
