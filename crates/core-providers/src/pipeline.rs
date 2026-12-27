use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use core_downloader::{download_http, DownloadOptions};
use core_extractor::{compute_sha256, extract_atomic};
use core_state::{InstalledPackage, StateStore};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use crate::direct::{create_desktop_shortcut, find_executables, link_into_bin_dir, make_executable_if_unix};
use crate::error::ProviderError;
use crate::github::resolve_github_release;
use crate::gitlab::resolve_gitlab_release;
use crate::linux::imp as linux_imp;
use crate::target::InstallTarget;
use crate::windows::imp::WindowsInstallerQueue;

#[derive(Debug, Clone)]
pub struct PipelineOptions {
    pub apps_dir: PathBuf,
    pub bin_dir: PathBuf,
    pub shortcuts_dir: PathBuf,
    pub connections: usize,
    pub create_shortcuts: bool,
    pub store: Option<StateStore>,
}

impl PipelineOptions {
    pub fn for_root(root: &Path, store: Option<StateStore>) -> Self {
        Self {
            apps_dir: root.join("apps"),
            bin_dir: root.join("bin"),
            shortcuts_dir: root.join("applications"),
            connections: 8,
            create_shortcuts: false,
            store,
        }
    }
}

#[derive(Debug, Clone)]
pub enum PipelineEvent {
    StageChanged { target: String, stage: String },
    Installed(InstalledPackage),
    Failed { target: String, error: String },
}

struct DownloadedArtifact {
    raw_target: String,
    name: String,
    version: Option<String>,
    provider: String,
    file_path: PathBuf,
    is_temp_download: bool,
}

struct StagedArtifact {
    raw_target: String,
    name: String,
    version: Option<String>,
    provider: String,
    install_path: PathBuf,
    sha256: Option<String>,
    is_archive_dir: bool,
}

/// 3-stage concurrent installation pipeline:
/// Stage 1 (Download) -> Stage 2 (Extract/Verify) -> Stage 3 (OS Register & SQLite Commit).
/// While one package is being registered, the next ones are already downloading & extracting.
pub async fn install_pipeline(
    targets: Vec<InstallTarget>,
    opts: PipelineOptions,
    events: Option<mpsc::Sender<PipelineEvent>>,
    cancel: CancellationToken,
) -> Vec<Result<InstalledPackage, ProviderError>> {
    let (dl_tx, mut dl_rx) = mpsc::channel::<Result<DownloadedArtifact, (String, ProviderError)>>(4);
    let (st_tx, mut st_rx) = mpsc::channel::<Result<StagedArtifact, (String, ProviderError)>>(4);

    let apps_dir = opts.apps_dir.clone();
    let dl_opts_base = opts.clone();
    let ev_dl = events.clone();
    let cancel_dl = cancel.clone();

    // Stage 1: Download / Resolve
    let stage1 = tokio::spawn(async move {
        let dl_temp = apps_dir.join(".downloads");
        let _ = fs::create_dir_all(&dl_temp);

        for target in targets {
            if cancel_dl.is_cancelled() {
                break;
            }
            let label = format!("{target:?}");
            emit(&ev_dl, PipelineEvent::StageChanged {
                target: label.clone(),
                stage: "downloading".into(),
            });

            let res = resolve_and_download(&target, &dl_temp, &dl_opts_base, &cancel_dl).await;
            let item = res.map_err(|e| (label, e));
            if dl_tx.send(item).await.is_err() {
                break;
            }
        }
    });

    // Stage 2: Extract / Verify into staging -> app directory
    let apps_dir_s2 = opts.apps_dir.clone();
    let ev_s2 = events.clone();
    let stage2 = tokio::spawn(async move {
        while let Some(item) = dl_rx.recv().await {
            match item {
                Err(e) => {
                    let _ = st_tx.send(Err(e)).await;
                }
                Ok(art) => {
                    emit(&ev_s2, PipelineEvent::StageChanged {
                        target: art.raw_target.clone(),
                        stage: "extracting".into(),
                    });
                    let staged = stage_artifact(art, &apps_dir_s2);
                    if st_tx.send(staged).await.is_err() {
                        break;
                    }
                }
            }
        }
    });

    // Stage 3: OS Registration & SQLite Commit (sequential to avoid dpkg / msiexec conflicts)
    let mut results = Vec::new();
    let win_queue = WindowsInstallerQueue::new();

    while let Some(item) = st_rx.recv().await {
        match item {
            Err((label, err)) => {
                emit(&events, PipelineEvent::Failed {
                    target: label,
                    error: err.to_string(),
                });
                results.push(Err(err));
            }
            Ok(staged) => {
                emit(&events, PipelineEvent::StageChanged {
                    target: staged.raw_target.clone(),
                    stage: "installing".into(),
                });
                let res = register_artifact(staged, &opts, &win_queue).await;
                match &res {
                    Ok(pkg) => emit(&events, PipelineEvent::Installed(pkg.clone())),
                    Err(err) => emit(&events, PipelineEvent::Failed {
                        target: "package".into(),
                        error: err.to_string(),
                    }),
                }
                results.push(res);
            }
        }
    }

    let _ = stage1.await;
    let _ = stage2.await;
    results
}

async fn resolve_and_download(
    target: &InstallTarget,
    dl_dir: &Path,
    opts: &PipelineOptions,
    cancel: &CancellationToken,
) -> Result<DownloadedArtifact, ProviderError> {
    match target {
        InstallTarget::DirectUrl { url } => {
            let dl = download_http(
                url,
                DownloadOptions {
                    output_dir: dl_dir.to_path_buf(),
                    connections: opts.connections,
                    store: opts.store.clone(),
                    ..DownloadOptions::default()
                },
                None,
                cancel.clone(),
            )
            .await?;
            let name = derive_package_name(&dl.output_path);
            Ok(DownloadedArtifact {
                raw_target: url.clone(),
                name,
                version: None,
                provider: "direct".into(),
                file_path: dl.output_path,
                is_temp_download: true,
            })
        }
        InstallTarget::GitHubRelease { owner, repo, tag } => {
            let rel = resolve_github_release(
                owner,
                repo,
                tag.as_deref(),
                std::env::consts::OS,
                std::env::consts::ARCH,
            )
            .await?;
            let dl = download_http(
                &rel.asset.download_url,
                DownloadOptions {
                    output_dir: dl_dir.to_path_buf(),
                    connections: opts.connections,
                    store: opts.store.clone(),
                    ..DownloadOptions::default()
                },
                None,
                cancel.clone(),
            )
            .await?;
            Ok(DownloadedArtifact {
                raw_target: format!("{owner}/{repo}"),
                name: rel.name,
                version: Some(rel.version),
                provider: rel.provider,
                file_path: dl.output_path,
                is_temp_download: true,
            })
        }
        InstallTarget::GitLabRelease { project_path, tag } => {
            let rel = resolve_gitlab_release(
                project_path,
                tag.as_deref(),
                std::env::consts::OS,
                std::env::consts::ARCH,
            )
            .await?;
            let dl = download_http(
                &rel.asset.download_url,
                DownloadOptions {
                    output_dir: dl_dir.to_path_buf(),
                    connections: opts.connections,
                    store: opts.store.clone(),
                    ..DownloadOptions::default()
                },
                None,
                cancel.clone(),
            )
            .await?;
            Ok(DownloadedArtifact {
                raw_target: format!("gitlab:{project_path}"),
                name: rel.name,
                version: Some(rel.version),
                provider: rel.provider,
                file_path: dl.output_path,
                is_temp_download: true,
            })
        }
        InstallTarget::LocalDeb { path } => Ok(DownloadedArtifact {
            raw_target: path.display().to_string(),
            name: derive_package_name(path),
            version: None,
            provider: "deb".into(),
            file_path: path.clone(),
            is_temp_download: false,
        }),
        InstallTarget::LocalAppImage { path } => Ok(DownloadedArtifact {
            raw_target: path.display().to_string(),
            name: derive_package_name(path),
            version: None,
            provider: "appimage".into(),
            file_path: path.clone(),
            is_temp_download: false,
        }),
        InstallTarget::LocalWindowsInstaller { path } => Ok(DownloadedArtifact {
            raw_target: path.display().to_string(),
            name: derive_package_name(path),
            version: None,
            provider: "windows-installer".into(),
            file_path: path.clone(),
            is_temp_download: false,
        }),
        InstallTarget::LocalArchive { path } => Ok(DownloadedArtifact {
            raw_target: path.display().to_string(),
            name: derive_package_name(path),
            version: None,
            provider: "local-archive".into(),
            file_path: path.clone(),
            is_temp_download: false,
        }),
        InstallTarget::AptPackage { name } => {
            let uris = linux_imp::list_apt_uris(name)?;
            let first = uris.first().ok_or_else(|| {
                ProviderError::InstallFailed(format!("no URIs returned by apt-get for '{name}'"))
            })?;
            let dl = download_http(
                &first.url,
                DownloadOptions {
                    output_dir: dl_dir.to_path_buf(),
                    output_path: Some(dl_dir.join(&first.filename)),
                    connections: opts.connections,
                    store: opts.store.clone(),
                    ..DownloadOptions::default()
                },
                None,
                cancel.clone(),
            )
            .await?;
            Ok(DownloadedArtifact {
                raw_target: format!("apt:{name}"),
                name: name.clone(),
                version: None,
                provider: "apt".into(),
                file_path: dl.output_path,
                is_temp_download: true,
            })
        }
    }
}

fn stage_artifact(
    art: DownloadedArtifact,
    apps_dir: &Path,
) -> Result<StagedArtifact, (String, ProviderError)> {
    let lower = art
        .file_path
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();

    let is_archive = lower.ends_with(".zip")
        || lower.ends_with(".tar.gz")
        || lower.ends_with(".tgz")
        || lower.ends_with(".tar.xz")
        || lower.ends_with(".tar.zst")
        || lower.ends_with(".7z");

    if is_archive {
        let dest = apps_dir.join(&art.name);
        let res = extract_atomic(&art.file_path, &dest, None)
            .map_err(|e| (art.raw_target.clone(), ProviderError::Extract(e)))?;
        if art.is_temp_download {
            let _ = fs::remove_file(&art.file_path);
        }
        return Ok(StagedArtifact {
            raw_target: art.raw_target,
            name: art.name,
            version: art.version,
            provider: art.provider,
            install_path: res.dest_dir,
            sha256: Some(res.sha256),
            is_archive_dir: true,
        });
    }

    let sha256 = compute_sha256(&art.file_path).ok();
    Ok(StagedArtifact {
        raw_target: art.raw_target,
        name: art.name,
        version: art.version,
        provider: art.provider,
        install_path: art.file_path,
        sha256,
        is_archive_dir: false,
    })
}

async fn register_artifact(
    staged: StagedArtifact,
    opts: &PipelineOptions,
    win_queue: &WindowsInstallerQueue,
) -> Result<InstalledPackage, ProviderError> {
    let mut bin_paths = Vec::new();
    let mut shortcut_path = None;
    let mut final_install_path = staged.install_path.clone();

    if staged.is_archive_dir {
        let executables = find_executables(&staged.install_path);
        for exe in executables {
            if let Ok(linked) = link_into_bin_dir(&exe, &opts.bin_dir) {
                bin_paths.push(linked);
            }
        }
        if opts.create_shortcuts {
            if let Some(first_bin) = bin_paths.first() {
                shortcut_path =
                    create_desktop_shortcut(&staged.name, first_bin, &opts.shortcuts_dir).ok();
            }
        }
    } else {
        match staged.provider.as_str() {
            "deb" | "apt" => {
                linux_imp::install_deb(&staged.install_path)?;
            }
            "appimage" => {
                let (dest, link, shortcut) = linux_imp::install_appimage(
                    &staged.install_path,
                    &staged.name,
                    &opts.apps_dir,
                    &opts.bin_dir,
                    &opts.shortcuts_dir,
                )?;
                final_install_path = dest;
                bin_paths.push(link);
                shortcut_path = shortcut;
            }
            "windows-installer" => {
                win_queue.install_silent(&staged.install_path).await?;
            }
            _ => {
                // Single portable binary
                let app_dir = opts.apps_dir.join(&staged.name);
                fs::create_dir_all(&app_dir)?;
                let filename = staged
                    .install_path
                    .file_name()
                    .ok_or_else(|| ProviderError::InstallFailed("missing binary filename".into()))?;
                let dest = app_dir.join(filename);
                fs::copy(&staged.install_path, &dest)?;
                make_executable_if_unix(&dest)?;
                let linked = link_into_bin_dir(&dest, &opts.bin_dir)?;
                bin_paths.push(linked);
                final_install_path = app_dir;
            }
        }
    }

    let pkg = InstalledPackage {
        id: Uuid::new_v4().to_string(),
        name: staged.name,
        version: staged.version,
        source: staged.raw_target,
        provider: staged.provider,
        install_path: final_install_path,
        bin_paths,
        shortcut_path,
        sha256: staged.sha256,
        installed_at: Utc::now(),
    };

    if let Some(store) = &opts.store {
        store.upsert_package(&pkg)?;
    }

    Ok(pkg)
}

pub fn uninstall_package(store: &StateStore, name: &str) -> Result<bool, ProviderError> {
    let Some(pkg) = store.get_package_by_name(name)? else {
        return Ok(false);
    };

    for bin in &pkg.bin_paths {
        let _ = fs::remove_file(bin);
    }
    if let Some(sc) = &pkg.shortcut_path {
        let _ = fs::remove_file(sc);
    }
    if pkg.install_path.is_dir() {
        let _ = fs::remove_dir_all(&pkg.install_path);
    } else if pkg.install_path.is_file() {
        let _ = fs::remove_file(&pkg.install_path);
    }

    store.delete_package(name)?;
    Ok(true)
}

fn derive_package_name(path: &Path) -> String {
    let fname = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "package".into());
    for suffix in &[
        ".tar.gz", ".tar.xz", ".tar.zst", ".tgz", ".zip", ".7z", ".deb", ".AppImage", ".appimage",
        ".msi", ".exe",
    ] {
        if let Some(stripped) = fname.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    fname
}

fn emit(tx: &Option<mpsc::Sender<PipelineEvent>>, event: PipelineEvent) {
    if let Some(sender) = tx {
        let _ = sender.try_send(event);
    }
}
