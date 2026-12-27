# Tachyon

Cross-platform (Linux + Windows) high-performance Rust desktop and CLI multi-threaded download manager, package pipeline installer, and network route accelerator.

## Modules

1. **`core-state`** — shared domain models, configuration, error types (`thiserror`), and SQLite persistence (`rusqlite`).
2. **`core-downloader`** — async HTTP/HTTPS Range downloader with work-stealing segments, resume, rate limiting, SHA-256/BLAKE3 hashing, batch queues, BitTorrent/Magnet (`librqbit`), HLS/DASH, and `yt-dlp`/`ffmpeg` integration.
3. **`core-extractor`** — multi-core parallel archive extraction (`.zip`, `.tar.gz`, `.tar.xz`, `.tar.zst`, `.7z`) with Zip Slip protection and atomic staging/rollback.
4. **`core-providers`** — Direct URL, GitHub/GitLab Releases, Linux (`apt`, `.deb`, `AppImage`), Windows (`.exe`/`.msi`), and 3-stage concurrent installation pipeline.
5. **`core-netboost`** — Route Benchmark, Cloudflare WARP (`warp-cli`) auto-toggle with guaranteed state restore, DoH edge discovery, Process Watcher, and local HTTP/`CONNECT` proxy.
6. **`app-cli`** — fast CLI (`tachyon`) built with `clap` and `indicatif`.
7. **`app-gui`** — cross-platform Tauri v2 desktop application with live thread visualization, speed oscilloscope, torrent file tree, and Turbo Route controls.

## Status

Work in progress — built incrementally across verified milestones.
