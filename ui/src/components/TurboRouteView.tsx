import { useState } from "react";
import { Activity, Gauge, Globe, Server, Shield, Zap } from "lucide-react";
import { formatBytes, formatSpeed } from "../lib/format";
import type { BenchmarkReportItem, EnvironmentStatus, ProcessRateItem } from "../types";

interface TurboRouteViewProps {
  env: EnvironmentStatus;
  processes: ProcessRateItem[];
  benchmark: BenchmarkReportItem | null;
  benchmarking: boolean;
  autoBoost: boolean;
  thresholdPct: number;
  proxyPort: number;
  onToggleAutoBoost: (v: boolean) => void;
  onThresholdChange: (v: number) => void;
  onRunBenchmark: (url: string, testWarp: boolean) => void;
  onToggleProxy: (enable: boolean, port: number) => void;
  onToggleWarp: (connect: boolean) => void;
  onBoostProcess: (name: string) => void;
}

export function TurboRouteView({
  env,
  processes,
  benchmark,
  benchmarking,
  autoBoost,
  thresholdPct,
  proxyPort,
  onToggleAutoBoost,
  onThresholdChange,
  onRunBenchmark,
  onToggleProxy,
  onToggleWarp,
  onBoostProcess,
}: TurboRouteViewProps) {
  const [benchUrl, setBenchUrl] = useState("https://speed.cloudflare.com/__down?bytes=262144");
  const [portInput, setPortInput] = useState(String(proxyPort));

  const maxSpeed = benchmark
    ? Math.max(
        benchmark.direct.speed_bps,
        ...benchmark.candidates.map((c) => c.speed_bps),
        1
      )
    : 1;

  return (
    <div className="panel-scroll" style={{ width: "100%" }}>
      <div className="turbo-grid">
        {/* Left: Process Watcher */}
        <section className="panel-card">
          <div className="section-header">
            <h2 className="section-title" style={{ display: "flex", alignItems: "center", gap: 7 }}>
              <Activity size={15} color="var(--accent-blue)" /> Active processes
            </h2>
            <span className="section-meta">{processes.length} with network I/O</span>
          </div>

          <table className="data-table">
            <thead>
              <tr>
                <th>Process</th>
                <th>PID</th>
                <th>Download</th>
                <th>Upload</th>
                <th>Sockets</th>
                <th style={{ textAlign: "right" }}>Action</th>
              </tr>
            </thead>
            <tbody>
              {processes.map((proc) => (
                <tr key={proc.pid}>
                  <td style={{ fontWeight: 500 }}>{proc.name}</td>
                  <td className="mono" style={{ color: "var(--ink-secondary)" }}>
                    {proc.pid}
                  </td>
                  <td className="mono">{formatSpeed(proc.rx_bps)}</td>
                  <td className="mono" style={{ color: "var(--ink-secondary)" }}>
                    {formatSpeed(proc.tx_bps)}
                  </td>
                  <td className="mono">{proc.active_connections}</td>
                  <td style={{ textAlign: "right" }}>
                    <button className="btn btn-amber" onClick={() => onBoostProcess(proc.name)}>
                      <Zap size={12} /> Boost app
                    </button>
                  </td>
                </tr>
              ))}
              {processes.length === 0 && (
                <tr>
                  <td colSpan={6} style={{ color: "var(--ink-secondary)", padding: 20, textAlign: "center" }}>
                    No active network processes sampled yet.
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </section>

        {/* Right: Route Benchmark + Controls */}
        <div style={{ display: "flex", flexDirection: "column", gap: 16 }}>
          <section className="panel-card">
            <div className="section-header">
              <h2 className="section-title" style={{ display: "flex", alignItems: "center", gap: 7 }}>
                <Gauge size={15} color="var(--accent-teal)" /> Route benchmark
              </h2>
              {benchmark && (
                <span className="badge badge-teal">
                  Winner: {benchmark.best_route} (+{benchmark.speedup_pct.toFixed(0)}%)
                </span>
              )}
            </div>

            <div className="input-row">
              <input
                className="text-input mono"
                value={benchUrl}
                onChange={(e) => setBenchUrl(e.target.value)}
                placeholder="https://..."
                aria-label="Benchmark URL"
              />
              <button
                className="btn btn-primary"
                disabled={benchmarking || !benchUrl.trim()}
                onClick={() => onRunBenchmark(benchUrl.trim(), env.warp_installed)}
              >
                {benchmarking ? "Testing…" : "Run test"}
              </button>
            </div>

            {benchmark ? (
              <div className="route-bar-wrap">
                {[benchmark.direct, ...benchmark.candidates].map((metric) => {
                  const pct = (metric.speed_bps / maxSpeed) * 100;
                  const isBest = metric.route === benchmark.best_route;
                  return (
                    <div key={metric.route} className="route-bar-row">
                      <div className="route-bar-head">
                        <span style={{ fontWeight: isBest ? 600 : 400 }}>{metric.route}</span>
                        <span className="mono" style={{ color: isBest ? "var(--accent-teal)" : "var(--ink-secondary)" }}>
                          {metric.error ? metric.error : `${formatSpeed(metric.speed_bps)} (${metric.ttfb_ms.toFixed(0)} ms)`}
                        </span>
                      </div>
                      <div className="route-track">
                        <div
                          className="route-fill"
                          style={{
                            width: `${metric.error ? 0 : pct}%`,
                            background: isBest ? "var(--accent-teal)" : "var(--accent-blue)",
                          }}
                        />
                      </div>
                    </div>
                  );
                })}
              </div>
            ) : (
              <p style={{ fontSize: 12.5, color: "var(--ink-secondary)", marginBottom: 0 }}>
                Compare Direct ISP, DoH edges (1.1.1.1, 8.8.8.8, 9.9.9.9), and Cloudflare WARP before routing downloads.
              </p>
            )}
          </section>

          <section className="panel-card">
            <div className="section-header">
              <h2 className="section-title" style={{ display: "flex", alignItems: "center", gap: 7 }}>
                <Shield size={15} color="var(--accent-blue)" /> Cloudflare WARP and auto-toggle
              </h2>
              <span
                className={`badge ${
                  env.warp_status === "connected" ? "badge-teal" : "badge-muted"
                }`}
              >
                {env.warp_installed ? env.warp_status : "not installed"}
              </span>
            </div>

            {!env.warp_installed ? (
              <div style={{ fontSize: 12.5, color: "var(--accent-amber)" }}>
                Install warp-cli to enable automatic WARP route switching and split tunneling.
              </div>
            ) : (
              <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
                <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12 }}>
                  <label style={{ display: "flex", alignItems: "center", gap: 8, cursor: "pointer" }}>
                    <input
                      type="checkbox"
                      checked={autoBoost}
                      onChange={(e) => onToggleAutoBoost(e.target.checked)}
                    />
                    Enable auto-boost when route beats direct by
                  </label>
                  <div style={{ display: "flex", alignItems: "center", gap: 6 }}>
                    <input
                      className="text-input mono"
                      style={{ width: 64, padding: "4px 6px", textAlign: "right" }}
                      type="number"
                      min={5}
                      max={200}
                      value={thresholdPct}
                      onChange={(e) => onThresholdChange(Number(e.target.value) || 25)}
                    />
                    <span>%</span>
                  </div>
                </div>
                <div style={{ display: "flex", gap: 8 }}>
                  <button
                    className={env.warp_status === "connected" ? "btn" : "btn btn-primary"}
                    onClick={() => onToggleWarp(env.warp_status !== "connected")}
                  >
                    <Globe size={13} />
                    {env.warp_status === "connected" ? "Disconnect WARP" : "Connect WARP"}
                  </button>
                </div>
              </div>
            )}
          </section>

          <section className="panel-card">
            <div className="section-header">
              <h2 className="section-title" style={{ display: "flex", alignItems: "center", gap: 7 }}>
                <Server size={15} color="var(--accent-amber)" /> Local HTTP/CONNECT proxy
              </h2>
              <span className={`badge ${env.proxy_addr ? "badge-teal" : "badge-muted"}`}>
                {env.proxy_addr ? env.proxy_addr : "stopped"}
              </span>
            </div>
            <div className="input-row">
              <input
                className="text-input mono"
                style={{ maxWidth: 110 }}
                value={portInput}
                onChange={(e) => setPortInput(e.target.value)}
                aria-label="Proxy port"
              />
              <button
                className={env.proxy_addr ? "btn btn-danger" : "btn btn-primary"}
                onClick={() => onToggleProxy(!env.proxy_addr, Number(portInput) || 18080)}
              >
                {env.proxy_addr ? "Stop proxy" : "Start proxy"}
              </button>
              <span className="mono" style={{ fontSize: 11.5, color: "var(--ink-secondary)", marginLeft: "auto" }}>
                Rx {formatBytes(env.proxy_rx_bytes)} / Tx {formatBytes(env.proxy_tx_bytes)}
              </span>
            </div>
            <div style={{ fontSize: 11.5, color: "var(--ink-muted)", marginTop: 8 }}>
              Pure TCP tunneling for HTTPS CONNECT — no certificate interception or MITM.
            </div>
          </section>
        </div>
      </div>
    </div>
  );
}
