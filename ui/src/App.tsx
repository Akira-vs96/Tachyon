import { useCallback, useEffect, useMemo, useState } from "react";
import { DownloadCloud, Gauge, Package, Plus, Zap } from "lucide-react";
import { AddTransferModal } from "./components/AddTransferModal";
import { PackagesView } from "./components/PackagesView";
import { QueueView } from "./components/QueueView";
import { StatusBar } from "./components/StatusBar";
import { TelemetryStrip } from "./components/TelemetryStrip";
import { TurboRouteView } from "./components/TurboRouteView";
import {
  cancelTransfer,
  getEnvironmentStatus,
  installPackageTarget,
  isTauriRuntime,
  listPackages,
  listTransfers,
  removePackageByName,
  runRouteBenchmark,
  sampleProcesses,
  setWarpConnection,
  startTransfer,
  toggleProxyServer,
} from "./lib/tauriBridge";
import type {
  BenchmarkReportItem,
  EnvironmentStatus,
  NavTab,
  PackageItem,
  ProcessRateItem,
  TransferItem,
} from "./types";

const INITIAL_ENV: EnvironmentStatus = {
  warp_installed: false,
  warp_status: "unknown",
  yt_dlp: false,
  ffmpeg: false,
  proxy_addr: null,
  proxy_rx_bytes: 0,
  proxy_tx_bytes: 0,
  proxy_requests: 0,
  split_tunnel_hosts: [],
  db_ready: true,
};

export function App() {
  const [tab, setTab] = useState<NavTab>("queue");
  const [transfers, setTransfers] = useState<TransferItem[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [packages, setPackages] = useState<PackageItem[]>([]);
  const [processes, setProcesses] = useState<ProcessRateItem[]>([]);
  const [env, setEnv] = useState<EnvironmentStatus>(INITIAL_ENV);
  const [benchmark, setBenchmark] = useState<BenchmarkReportItem | null>(null);
  const [benchmarking, setBenchmarking] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [autoBoost, setAutoBoost] = useState(true);
  const [thresholdPct, setThresholdPct] = useState(25);
  const [showAddModal, setShowAddModal] = useState(false);
  const [modalInitialUrl, setModalInitialUrl] = useState("");
  const [clipboardUrl, setClipboardUrl] = useState<string | null>(null);
  const [dragging, setDragging] = useState(false);
  const [toast, setToast] = useState<string | null>(null);

  const [velocityHistory, setVelocityHistory] = useState<number[]>(() =>
    Array.from({ length: 32 }, (_, i) => (i > 12 ? 42_000_000 + Math.sin(i * 0.6) * 18_000_000 : 12_000_000))
  );
  const [baselineHistory] = useState<number[]>(() =>
    Array.from({ length: 32 }, () => 28_000_000)
  );

  const showToast = useCallback((msg: string) => {
    setToast(msg);
    window.setTimeout(() => setToast(null), 3200);
  }, []);

  useEffect(() => {
    void (async () => {
      const [t, p, e, pr] = await Promise.all([
        listTransfers(),
        listPackages(),
        getEnvironmentStatus(),
        sampleProcesses(),
      ]);
      setTransfers(t);
      if (t.length > 0 && !selectedId) {
        setSelectedId(t[0].id);
      }
      setPackages(p);
      setEnv(e);
      setProcesses(pr);
    })();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // Poll live telemetry and process rates
  useEffect(() => {
    const timer = window.setInterval(async () => {
      if (isTauriRuntime()) {
        const [e, pr, t] = await Promise.all([
          getEnvironmentStatus(),
          sampleProcesses(),
          listTransfers(),
        ]);
        setEnv(e);
        setProcesses(pr);
        setTransfers(t);
        const total = t.reduce((acc, item) => acc + item.speed_bps, 0);
        setVelocityHistory((prev) => [...prev.slice(-31), total]);
      } else {
        setVelocityHistory((prev) => {
          const last = prev[prev.length - 1] ?? 48_000_000;
          const next = Math.max(10_000_000, last + (Math.random() - 0.45) * 12_000_000);
          return [...prev.slice(-31), next];
        });
      }
    }, 1500);
    return () => window.clearInterval(timer);
  }, []);

  // Listen to Tauri events (drag-drop, clipboard, progress)
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let unsubs: Array<() => void> = [];
    void (async () => {
      const { listen } = await import("@tauri-apps/api/event");
      unsubs.push(
        await listen<string>("clipboard-detected", (ev) => {
          setClipboardUrl(ev.payload);
        })
      );
      unsubs.push(
        await listen<string[]>("files-dropped", (ev) => {
          const first = ev.payload[0];
          if (!first) return;
          const lower = first.toLowerCase();
          if (lower.endsWith(".deb") || lower.endsWith(".msi") || lower.endsWith(".appimage")) {
            setTab("packages");
            void handleInstall(first);
          } else {
            setModalInitialUrl(first);
            setShowAddModal(true);
          }
        })
      );
    })();
    return () => {
      unsubs.forEach((fn) => fn());
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const aggregateSpeedBps = useMemo(
    () => transfers.reduce((sum, item) => sum + (item.status === "downloading" ? item.speed_bps : 0), 0),
    [transfers]
  );

  const activeThreads = useMemo(
    () => transfers.reduce((sum, item) => sum + (item.status === "downloading" ? item.connections : 0), 0),
    [transfers]
  );

  const totalSteals = useMemo(
    () => transfers.reduce((sum, item) => sum + item.work_steals, 0),
    [transfers]
  );

  const activeRouteLabel = env.warp_status === "connected" ? "WARP" : "Direct ISP";

  const handleAddTransfer = async (source: string, connections: number) => {
    try {
      const id = await startTransfer(source, connections);
      const list = await listTransfers();
      if (isTauriRuntime()) {
        setTransfers(list);
      } else {
        setTransfers((prev) => [
          {
            id,
            source,
            kind: source.startsWith("magnet:") ? "magnet" : source.includes(".m3u8") ? "hls" : "http",
            filename: source.split("/").pop()?.split("?")[0] || "download.bin",
            dest_path: "~/Downloads",
            total_size: 100_000_000,
            downloaded: 0,
            status: "downloading",
            speed_bps: 14_500_000,
            connections,
            supports_ranges: true,
            sha256: null,
            blake3: null,
            work_steals: 0,
            error_message: null,
            segments: [],
          },
          ...prev,
        ]);
      }
      setSelectedId(id);
      setTab("queue");
      showToast("Transfer added to queue");
    } catch (err) {
      showToast(`Failed to start transfer: ${String(err)}`);
    }
  };

  const handleCancel = async (id: string) => {
    await cancelTransfer(id);
    setTransfers((prev) => prev.filter((item) => item.id !== id));
    if (selectedId === id) setSelectedId(null);
  };

  const handleToggleTorrentFile = (transferId: string, fileIndex: number) => {
    setTransfers((prev) =>
      prev.map((item) => {
        if (item.id !== transferId || !item.torrent_files) return item;
        return {
          ...item,
          torrent_files: item.torrent_files.map((f) =>
            f.index === fileIndex ? { ...f, selected: !f.selected } : f
          ),
        };
      })
    );
  };

  const handleInstall = async (target: string) => {
    setInstalling(true);
    try {
      const pkg = await installPackageTarget(target);
      setPackages((prev) => [pkg, ...prev.filter((p) => p.name !== pkg.name)]);
      showToast(`Installed ${pkg.name}`);
    } catch (err) {
      showToast(`Install failed: ${String(err)}`);
    } finally {
      setInstalling(false);
    }
  };

  const handleRemovePackage = async (name: string) => {
    const removed = await removePackageByName(name);
    if (removed) {
      setPackages((prev) => prev.filter((p) => p.name !== name));
      showToast(`Removed ${name}`);
    }
  };

  const handleBenchmark = async (url: string, testWarp: boolean) => {
    setBenchmarking(true);
    try {
      const report = await runRouteBenchmark(url, testWarp);
      setBenchmark(report);
    } catch (err) {
      showToast(`Benchmark failed: ${String(err)}`);
    } finally {
      setBenchmarking(false);
    }
  };

  const handleToggleProxy = async (enable: boolean, port: number) => {
    try {
      const addr = await toggleProxyServer(enable, port);
      setEnv((prev) => ({ ...prev, proxy_addr: addr }));
      showToast(addr ? `Proxy started on ${addr}` : "Proxy stopped");
    } catch (err) {
      showToast(`Proxy error: ${String(err)}`);
    }
  };

  const handleToggleWarp = async (connect: boolean) => {
    try {
      const status = await setWarpConnection(connect);
      setEnv((prev) => ({
        ...prev,
        warp_status: status as EnvironmentStatus["warp_status"],
      }));
      showToast(`Cloudflare WARP: ${status}`);
    } catch (err) {
      showToast(`WARP error: ${String(err)}`);
    }
  };

  const handleBoostProcess = (name: string) => {
    if (!env.warp_installed) {
      showToast("Install warp-cli to boost third-party apps");
      return;
    }
    void handleToggleWarp(true);
    showToast(`Boosting route for ${name}`);
  };

  return (
    <div
      className="app-shell"
      onDragOver={(e) => {
        e.preventDefault();
        setDragging(true);
      }}
      onDragLeave={(e) => {
        if (e.currentTarget === e.target) setDragging(false);
      }}
      onDrop={(e) => {
        e.preventDefault();
        setDragging(false);
        const file = e.dataTransfer.files[0];
        if (file) {
          setModalInitialUrl(file.name);
          setShowAddModal(true);
        }
      }}
    >
      <header className="top-rail">
        <div className="brand">
          <div className="brand-mark" aria-hidden="true">
            <Zap size={14} strokeWidth={2.4} />
          </div>
          <span>Tachyon</span>
        </div>

        <nav className="nav-tabs" aria-label="Primary sections">
          <button
            className={`nav-tab ${tab === "queue" ? "active" : ""}`}
            onClick={() => setTab("queue")}
          >
            <DownloadCloud size={14} /> Downloads
          </button>
          <button
            className={`nav-tab ${tab === "turbo" ? "active" : ""}`}
            onClick={() => setTab("turbo")}
          >
            <Gauge size={14} /> Turbo Route
          </button>
          <button
            className={`nav-tab ${tab === "packages" ? "active" : ""}`}
            onClick={() => setTab("packages")}
          >
            <Package size={14} /> Programs
          </button>
        </nav>

        <div className="top-actions">
          {toast && (
            <span className="badge badge-teal" role="status">
              {toast}
            </span>
          )}
          <button
            className="btn btn-primary"
            onClick={() => {
              setModalInitialUrl("");
              setShowAddModal(true);
            }}
          >
            <Plus size={14} /> Add transfer
          </button>
        </div>
      </header>

      <TelemetryStrip
        velocityHistory={velocityHistory}
        baselineHistory={baselineHistory}
        aggregateSpeedBps={aggregateSpeedBps}
        activeThreads={activeThreads}
        workSteals={totalSteals}
        activeRoute={activeRouteLabel}
      />

      <main className="workspace">
        {tab === "queue" && (
          <QueueView
            transfers={transfers}
            selectedId={selectedId}
            onSelect={(id) => setSelectedId(id || null)}
            onCancel={handleCancel}
            onToggleTorrentFile={handleToggleTorrentFile}
            clipboardUrl={clipboardUrl}
            onAcceptClipboard={() => {
              if (!clipboardUrl) return;
              setModalInitialUrl(clipboardUrl);
              setClipboardUrl(null);
              setShowAddModal(true);
            }}
            onDismissClipboard={() => setClipboardUrl(null)}
          />
        )}

        {tab === "turbo" && (
          <TurboRouteView
            env={env}
            processes={processes}
            benchmark={benchmark}
            benchmarking={benchmarking}
            autoBoost={autoBoost}
            thresholdPct={thresholdPct}
            proxyPort={18080}
            onToggleAutoBoost={setAutoBoost}
            onThresholdChange={setThresholdPct}
            onRunBenchmark={handleBenchmark}
            onToggleProxy={handleToggleProxy}
            onToggleWarp={handleToggleWarp}
            onBoostProcess={handleBoostProcess}
          />
        )}

        {tab === "packages" && (
          <PackagesView
            packages={packages}
            installing={installing}
            onInstall={handleInstall}
            onRemove={handleRemovePackage}
          />
        )}
      </main>

      <StatusBar env={env} />

      {showAddModal && (
        <AddTransferModal
          initialValue={modalInitialUrl}
          onClose={() => setShowAddModal(false)}
          onAdd={handleAddTransfer}
        />
      )}

      {dragging && (
        <div className="drop-overlay">
          Drop .torrent, archive, installer, or URL list to queue
        </div>
      )}
    </div>
  );
}
