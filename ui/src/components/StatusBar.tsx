import type { EnvironmentStatus } from "../types";

interface StatusBarProps {
  env: EnvironmentStatus;
}

export function StatusBar({ env }: StatusBarProps) {
  const dot = (ok: boolean) => (
    <span
      className="status-dot"
      style={{ background: ok ? "var(--accent-teal)" : "var(--accent-danger)" }}
    />
  );

  return (
    <footer className="status-bar">
      <div className="status-group">
        <span>
          {dot(env.db_ready)}
          SQLite {env.db_ready ? "ready" : "offline"}
        </span>
        <span className="mono">
          {dot(Boolean(env.proxy_addr))}
          Proxy {env.proxy_addr ?? "stopped"}
        </span>
      </div>

      <div className="status-group">
        <span>{dot(env.warp_installed)}warp-cli</span>
        <span>{dot(env.yt_dlp)}yt-dlp</span>
        <span>{dot(env.ffmpeg)}ffmpeg</span>
      </div>
    </footer>
  );
}
