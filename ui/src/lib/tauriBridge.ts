import type {
  BenchmarkReportItem,
  EnvironmentStatus,
  PackageItem,
  ProcessRateItem,
  TransferItem,
} from "../types";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

async function tauriInvoke<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  const { invoke } = await import("@tauri-apps/api/core");
  return invoke<T>(cmd, args);
}

export const PREVIEW_TRANSFERS: TransferItem[] = [
  {
    id: "tx-ubuntu",
    source: "https://releases.ubuntu.com/24.04/ubuntu-24.04.1-desktop-amd64.iso",
    kind: "http",
    filename: "ubuntu-24.04.1-desktop-amd64.iso",
    dest_path: "~/Downloads/ubuntu-24.04.1-desktop-amd64.iso",
    total_size: 6_180_000_000,
    downloaded: 4_387_800_000,
    status: "downloading",
    speed_bps: 74_200_000,
    connections: 16,
    supports_ranges: true,
    sha256: null,
    blake3: null,
    work_steals: 3,
    error_message: null,
    segments: Array.from({ length: 16 }, (_, id) => {
      const span = 386_250_000;
      const done = id < 10;
      const frac = done ? 1 : id === 12 ? 0.25 : 0.62;
      return {
        id,
        start: id * span,
        current: Math.round(id * span + span * frac),
        end: (id + 1) * span,
        done,
        stolen_from: id === 11 || id === 14 || id === 15 ? 12 : null,
      };
    }),
  },
  {
    id: "tx-blender",
    source: "magnet:?xt=urn:btih:88a9b7c1d2e3f456&dn=blender-4.3-demo-scenes",
    kind: "magnet",
    filename: "blender-4.3-demo-scenes",
    dest_path: "~/Downloads/blender-4.3-demo-scenes",
    total_size: 1_940_000_000,
    downloaded: 1_125_200_000,
    status: "downloading",
    speed_bps: 22_800_000,
    connections: 8,
    supports_ranges: true,
    sha256: null,
    blake3: null,
    work_steals: 0,
    error_message: null,
    segments: [],
    torrent_files: [
      { index: 0, path: "scenes/classroom.blend", size: 420_000_000, selected: true },
      { index: 1, path: "scenes/barbershop_interior.blend", size: 680_000_000, selected: true },
      { index: 2, path: "textures/hdri_pack_4k.exr", size: 590_000_000, selected: false },
      { index: 3, path: "docs/render_notes.pdf", size: 250_000_000, selected: true },
    ],
  },
  {
    id: "tx-rg",
    source: "https://github.com/BurntSushi/ripgrep/releases/download/14.1.1/ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz",
    kind: "http",
    filename: "ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz",
    dest_path: "~/Downloads/ripgrep-14.1.1-x86_64-unknown-linux-musl.tar.gz",
    total_size: 2_380_000,
    downloaded: 2_380_000,
    status: "completed",
    speed_bps: 0,
    connections: 8,
    supports_ranges: true,
    sha256: "9b4f1a2d88e4c7012b6e5d3a7f901c4b2d8e6f1a9c3b5d7e0f2a4c6b8d0e1f2a",
    blake3: "3e7f91b2c4d6e8f01a2b3c4d5e6f7a8b9c0d1e2f3a4b5c6d7e8f9a0b1c2d3e4f",
    work_steals: 1,
    error_message: null,
    segments: [],
  },
];

export const PREVIEW_PROCESSES: ProcessRateItem[] = [
  { pid: 4182, name: "steam", rx_bps: 18_400_000, tx_bps: 420_000, active_connections: 14 },
  { pid: 2914, name: "firefox", rx_bps: 4_120_000, tx_bps: 310_000, active_connections: 26 },
  { pid: 6320, name: "cargo", rx_bps: 2_890_000, tx_bps: 95_000, active_connections: 6 },
  { pid: 8841, name: "discord", rx_bps: 185_000, tx_bps: 64_000, active_connections: 5 },
];

export const PREVIEW_PACKAGES: PackageItem[] = [
  {
    id: "pkg-1",
    name: "ripgrep",
    version: "14.1.1",
    source: "BurntSushi/ripgrep",
    provider: "github",
    install_path: "~/.local/share/Tachyon/apps/ripgrep",
    bin_paths: ["~/.local/bin/rg"],
    installed_at: new Date().toISOString(),
  },
  {
    id: "pkg-2",
    name: "fd",
    version: "10.2.0",
    source: "sharkdp/fd",
    provider: "github",
    install_path: "~/.local/share/Tachyon/apps/fd",
    bin_paths: ["~/.local/bin/fd"],
    installed_at: new Date().toISOString(),
  },
];

export const PREVIEW_ENV: EnvironmentStatus = {
  warp_installed: true,
  warp_status: "connected",
  yt_dlp: true,
  ffmpeg: true,
  proxy_addr: null,
  proxy_rx_bytes: 0,
  proxy_tx_bytes: 0,
  proxy_requests: 0,
  split_tunnel_hosts: [],
  db_ready: true,
};

export async function listTransfers(): Promise<TransferItem[]> {
  if (!isTauriRuntime()) return PREVIEW_TRANSFERS;
  return tauriInvoke<TransferItem[]>("list_downloads");
}

export async function startTransfer(source: string, connections: number): Promise<string> {
  if (!isTauriRuntime()) return `preview-${Date.now()}`;
  return tauriInvoke<string>("start_download", { source, connections });
}

export async function cancelTransfer(taskId: string): Promise<void> {
  if (!isTauriRuntime()) return;
  await tauriInvoke("cancel_download", { taskId });
}

export async function listPackages(): Promise<PackageItem[]> {
  if (!isTauriRuntime()) return PREVIEW_PACKAGES;
  return tauriInvoke<PackageItem[]>("list_packages");
}

export async function installPackageTarget(target: string): Promise<PackageItem> {
  if (!isTauriRuntime()) {
    return {
      id: `pkg-${Date.now()}`,
      name: target.split("/").pop() ?? target,
      version: "latest",
      source: target,
      provider: target.includes("/") ? "github" : "direct",
      install_path: `~/.local/share/Tachyon/apps/${target}`,
      bin_paths: [`~/.local/bin/${target.split("/").pop() ?? target}`],
      installed_at: new Date().toISOString(),
    };
  }
  return tauriInvoke<PackageItem>("install_package", { target });
}

export async function removePackageByName(name: string): Promise<boolean> {
  if (!isTauriRuntime()) return true;
  return tauriInvoke<boolean>("remove_package", { name });
}

export async function getEnvironmentStatus(): Promise<EnvironmentStatus> {
  if (!isTauriRuntime()) return PREVIEW_ENV;
  return tauriInvoke<EnvironmentStatus>("get_env_status");
}

export async function sampleProcesses(): Promise<ProcessRateItem[]> {
  if (!isTauriRuntime()) return PREVIEW_PROCESSES;
  return tauriInvoke<ProcessRateItem[]>("sample_processes");
}

export async function runRouteBenchmark(url: string, testWarp: boolean): Promise<BenchmarkReportItem> {
  if (!isTauriRuntime()) {
    return {
      target_url: url,
      direct: { route: "direct", ttfb_ms: 82.4, speed_bps: 31_200_000, bytes_read: 262_144, resolved_ip: null, error: null },
      candidates: [
        { route: "doh:https://1.1.1.1/dns-query", ttfb_ms: 48.2, speed_bps: 42_600_000, bytes_read: 262_144, resolved_ip: "104.18.24.11", error: null },
        { route: "warp", ttfb_ms: 34.7, speed_bps: 68_400_000, bytes_read: 262_144, resolved_ip: null, error: null },
      ],
      best_route: "warp",
      speedup_pct: 119.2,
    };
  }
  return tauriInvoke<BenchmarkReportItem>("run_route_benchmark", { url, testWarp });
}

export async function toggleProxyServer(enable: boolean, port: number): Promise<string | null> {
  if (!isTauriRuntime()) return enable ? `127.0.0.1:${port}` : null;
  return tauriInvoke<string | null>("toggle_proxy", { enable, port });
}

export async function setWarpConnection(connect: boolean): Promise<string> {
  if (!isTauriRuntime()) return connect ? "connected" : "disconnected";
  return tauriInvoke<string>("set_warp_connection", { connect });
}
