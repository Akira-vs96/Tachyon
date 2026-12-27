export type NavTab = "queue" | "turbo" | "packages";

export interface SegmentItem {
  id: number;
  start: number;
  current: number;
  end: number;
  done: boolean;
  stolen_from: number | null;
}

export interface TorrentFileItem {
  index: number;
  path: string;
  size: number;
  selected: boolean;
}

export interface TransferItem {
  id: string;
  source: string;
  kind: "http" | "torrent" | "magnet" | "hls" | "dash" | "ytdlp";
  filename: string;
  dest_path: string;
  total_size: number | null;
  downloaded: number;
  status: "queued" | "probing" | "downloading" | "paused" | "verifying" | "completed" | "failed" | "cancelled";
  speed_bps: number;
  connections: number;
  supports_ranges: boolean;
  sha256: string | null;
  blake3: string | null;
  work_steals: number;
  segments: SegmentItem[];
  torrent_files?: TorrentFileItem[];
  error_message: string | null;
}

export interface ProcessRateItem {
  pid: number;
  name: string;
  rx_bps: number;
  tx_bps: number;
  active_connections: number;
}

export interface RouteMetricItem {
  route: string;
  ttfb_ms: number;
  speed_bps: number;
  bytes_read: number;
  resolved_ip: string | null;
  error: string | null;
}

export interface BenchmarkReportItem {
  target_url: string;
  direct: RouteMetricItem;
  candidates: RouteMetricItem[];
  best_route: string;
  speedup_pct: number;
}

export interface PackageItem {
  id: string;
  name: string;
  version: string | null;
  source: string;
  provider: string;
  install_path: string;
  bin_paths: string[];
  installed_at: string;
}

export interface EnvironmentStatus {
  warp_installed: boolean;
  warp_status: "connected" | "connecting" | "disconnected" | "unknown";
  yt_dlp: boolean;
  ffmpeg: boolean;
  proxy_addr: string | null;
  proxy_rx_bytes: number;
  proxy_tx_bytes: number;
  proxy_requests: number;
  split_tunnel_hosts: string[];
  db_ready: boolean;
}
