# Tachyon

Cross-platform (**Linux + Windows**) high-performance Rust desktop and CLI multi-threaded download manager, package pipeline installer, and network route accelerator.

## Architecture

```text
Tachyon/
├── crates/
│   ├── core-state       # Models, config (JSON), errors (thiserror), SQLite store (rusqlite)
│   ├── core-downloader  # HTTP/2 Range work-stealing, resume, batch, BitTorrent/Magnet, HLS/DASH, yt-dlp
│   ├── core-extractor   # Multi-core rayon extraction (.zip/.tar.gz/.tar.xz/.tar.zst/.7z), Zip Slip guard, atomic staging
│   ├── core-providers   # Direct URL, GitHub/GitLab Releases, Linux (apt/deb/AppImage), Windows (exe/msi), 3-stage pipeline
│   ├── core-netboost    # Route benchmark, Cloudflare WARP auto-toggle + RAII restore, DoH edges, Process Watcher, HTTP/CONNECT proxy
│   ├── app-cli          # `tachyon` CLI (clap + indicatif)
│   └── app-gui          # `tachyon-gui` desktop app (Tauri v2 + drag-and-drop + clipboard monitor)
└── ui/                  # React 18 + TypeScript + Vite console UI (Plus Jakarta Sans + JetBrains Mono)
```

## Features

- **Multi-threaded HTTP/HTTPS downloader**: `tokio` + `reqwest` (`rustls`, HTTP/2), 1–32 parallel `HTTP Range` segments with lock-free **work-stealing**, automatic single-stream fallback when `Accept-Ranges` is absent, pause/resume persistence, exponential backoff retries, rate limiting, and SHA-256 / BLAKE3 verification.
- **Batch queues**: load a text list of URLs (`--batch`) with bounded concurrency and optional URL directory preservation (`--preserve-structure`).
- **BitTorrent & Magnet**: `librqbit` (`rust-tls`, DHT, PEX, upload limits) plus offline `.torrent` bencode inspector and selective file selection (`--list-files`, `--files`).
- **Streaming video**: native multi-threaded HLS (`.m3u8`) and DASH (`.mpd`) downloader with automatic highest-bandwidth variant selection and optional `ffmpeg` remuxing, plus `yt-dlp` adapter (`--ytdlp`).
- **Parallel extraction & atomic staging**: multi-core `.zip` extraction via `rayon`, plus `.tar.gz`, `.tar.xz`, `.tar.zst`, and `.7z`. Protects against **Zip Slip** and extracts into a sibling staging folder before atomic swap/rollback.
- **3-stage installation pipeline**: overlaps downloading, extracting/verifying, and OS registration across Direct URLs, GitHub/GitLab Releases (`owner/repo[@tag]`, `gitlab:group/proj[@tag]`), Linux (`apt:`, `.deb`, `AppImage`), and Windows (`.msi`/`.exe` serialized queue preventing error `1618`).
- **Network route accelerator (Turbo Route)**: compares Direct ISP, DoH-resolved CDN edges (`1.1.1.1`, `8.8.8.8`, `9.9.9.9`), and Cloudflare WARP (`warp-cli`). Auto-toggles WARP only when speedup exceeds threshold (default `+25%`) and guarantees restoring the initial network state via `NetworkRestoreGuard`. Includes a pure TCP `CONNECT` local proxy (`127.0.0.1:PORT`) with zero TLS MITM.

## CLI Reference

```bash
# Multi-threaded HTTP download with checksum verification
tachyon get https://example.com/archive.iso -c 16 --sha256 <hex>

# Batch queue preserving remote folder layout
tachyon get --batch urls.txt --parallel 4 --preserve-structure

# Inspect and selectively download files from a .torrent
tachyon get ubuntu.torrent --list-files
tachyon get ubuntu.torrent --files 0,2 --upload-limit 524288

# Streaming HLS / DASH or yt-dlp adapter
tachyon get https://example.com/master.m3u8
tachyon get --ytdlp https://video.example/watch?v=123

# Extract archive atomically
tachyon extract bundle.tar.zst -o ./out

# Install & manage programs
tachyon install BurntSushi/ripgrep@14.1.1 gitlab:group/app apt:jq
tachyon list --packages
tachyon remove ripgrep

# Route benchmark, auto-WARP boost, and local HTTP/CONNECT proxy
tachyon bench https://speed.cloudflare.com/__down?bytes=262144 --warp
tachyon boost https://cdn.example.com/file.iso --auto --threshold 25 --split-tunnel
tachyon proxy --port 18080
```

## Build & Verify

### Prerequisites
- Rust toolchain (`rustc`, `cargo`, `clippy`)
- Node.js 20+ & npm (for `ui/`)
- Linux GUI libraries for Tauri v2: `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`
- Windows GUI: WebView2 Runtime (preinstalled on Windows 11)
- Optional runtime tools (gracefully handled when absent): `warp-cli`, `yt-dlp`, `ffmpeg`

### Commands

```bash
# Frontend
cd ui
npm install
npx tsc --noEmit
npm run build
cd ..

# Rust workspace (tests, lint, build)
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
```

## Testing Notes

- Every automated test is deterministic and offline (`127.0.0.1:0` mock HTTP/TCP servers, temp directories, `:memory:` SQLite).
- `core-netboost` tests always mock `warp-cli` via `CommandRunner` and never modify the host's live Cloudflare WARP connection.
- Every crate enforces `#![cfg_attr(not(test), deny(clippy::unwrap_used))]`.

## License

MIT
