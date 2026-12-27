import { CheckCircle2, FileBox, Pause, Play, ShieldCheck, Trash2, X } from "lucide-react";
import { formatBytes, formatSpeed, percent, shortHash } from "../lib/format";
import type { TransferItem } from "../types";

interface QueueViewProps {
  transfers: TransferItem[];
  selectedId: string | null;
  onSelect: (id: string) => void;
  onCancel: (id: string) => void;
  onToggleTorrentFile: (transferId: string, fileIndex: number) => void;
  clipboardUrl: string | null;
  onAcceptClipboard: () => void;
  onDismissClipboard: () => void;
}

export function QueueView({
  transfers,
  selectedId,
  onSelect,
  onCancel,
  onToggleTorrentFile,
  clipboardUrl,
  onAcceptClipboard,
  onDismissClipboard,
}: QueueViewProps) {
  const selected = transfers.find((t) => t.id === selectedId) ?? null;

  return (
    <div className={`queue-layout ${selected ? "" : "no-inspector"}`}>
      <div className="panel-scroll">
        {clipboardUrl && (
          <div className="clipboard-banner">
            <div style={{ overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
              Copied link detected: <span className="mono">{clipboardUrl}</span>
            </div>
            <div style={{ display: "flex", gap: 6, flexShrink: 0 }}>
              <button className="btn btn-primary" onClick={onAcceptClipboard}>
                Add download
              </button>
              <button className="btn btn-icon" onClick={onDismissClipboard} aria-label="Dismiss copied link">
                <X size={14} />
              </button>
            </div>
          </div>
        )}

        <div className="section-header">
          <h2 className="section-title">Transfer queue</h2>
          <span className="section-meta">{transfers.length} items</span>
        </div>

        {transfers.length === 0 ? (
          <div className="empty-state">
            Drop a .torrent, archive, or URL list here, or select Add transfer to start downloading.
          </div>
        ) : (
          <div className="transfer-list">
            {transfers.map((item) => {
              const pct = percent(item.downloaded, item.total_size);
              const isSelected = item.id === selectedId;
              return (
                <article
                  key={item.id}
                  className={`transfer-row ${isSelected ? "selected" : ""}`}
                  onClick={() => onSelect(item.id)}
                >
                  <div className="transfer-top">
                    <div className="transfer-name">{item.filename}</div>
                    <div className="transfer-badges">
                      <span className="badge badge-muted">{item.kind}</span>
                      {item.work_steals > 0 && (
                        <span className="badge badge-amber">{item.work_steals} stolen</span>
                      )}
                      {item.status === "completed" && item.sha256 ? (
                        <span className="badge badge-teal">
                          <ShieldCheck size={12} /> Verified
                        </span>
                      ) : item.status === "downloading" ? (
                        <span className="badge badge-blue mono">{formatSpeed(item.speed_bps)}</span>
                      ) : item.status === "failed" ? (
                        <span className="badge badge-danger">Failed</span>
                      ) : (
                        <span className="badge badge-muted">{item.status}</span>
                      )}
                    </div>
                  </div>

                  {item.segments.length > 0 ? (
                    <div className="segment-map" aria-label="Segment progress">
                      {item.segments.map((seg) => {
                        const segPct = percent(seg.current - seg.start, seg.end - seg.start);
                        const cls = seg.done
                          ? "segment-fill done"
                          : seg.stolen_from != null
                            ? "segment-fill stolen"
                            : "segment-fill";
                        return (
                          <div key={seg.id} className="segment-slot" title={`Thread ${seg.id}: ${segPct.toFixed(0)}%`}>
                            <div className={cls} style={{ width: `${segPct}%` }} />
                          </div>
                        );
                      })}
                    </div>
                  ) : (
                    <div className="mini-bar" style={{ margin: "8px 0" }}>
                      <div
                        style={{
                          width: `${pct}%`,
                          background: item.status === "completed" ? "var(--accent-teal)" : "var(--accent-blue)",
                        }}
                      />
                    </div>
                  )}

                  <div className="transfer-footer">
                    <div className="mono">
                      {formatBytes(item.downloaded)} / {formatBytes(item.total_size)} ({pct.toFixed(1)}%)
                    </div>
                    <div className="transfer-controls" onClick={(e) => e.stopPropagation()}>
                      {item.status === "downloading" ? (
                        <button className="btn btn-icon" onClick={() => onCancel(item.id)} title="Pause transfer">
                          <Pause size={13} />
                        </button>
                      ) : item.status === "paused" ? (
                        <button className="btn btn-icon" title="Resume transfer">
                          <Play size={13} />
                        </button>
                      ) : null}
                      <button className="btn btn-icon" onClick={() => onCancel(item.id)} title="Remove transfer">
                        <Trash2 size={13} />
                      </button>
                    </div>
                  </div>
                </article>
              );
            })}
          </div>
        )}
      </div>

      {selected && (
        <aside className="inspector" aria-label="Transfer inspector">
          <div className="inspector-block">
            <div className="section-header" style={{ marginBottom: 6 }}>
              <h3 className="section-title">Inspector</h3>
              <button className="btn btn-icon" onClick={() => onSelect("")} aria-label="Close inspector">
                <X size={14} />
              </button>
            </div>
            <div className="kv-row">
              <span className="kv-key">File</span>
              <span className="kv-val mono">{selected.filename}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Destination</span>
              <span className="kv-val mono">{selected.dest_path}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">Connections</span>
              <span className="kv-val mono">
                {selected.connections} ({selected.supports_ranges ? "Range" : "single stream"})
              </span>
            </div>
            <div className="kv-row">
              <span className="kv-key">SHA-256</span>
              <span className="kv-val mono">{shortHash(selected.sha256)}</span>
            </div>
            <div className="kv-row">
              <span className="kv-key">BLAKE3</span>
              <span className="kv-val mono">{shortHash(selected.blake3)}</span>
            </div>
            {selected.error_message && (
              <div style={{ marginTop: 8, fontSize: 12, color: "var(--accent-danger)" }}>
                {selected.error_message}
              </div>
            )}
          </div>

          {selected.segments.length > 0 && (
            <div className="inspector-block">
              <h3 className="section-title">Segment thread map</h3>
              <div className="thread-table">
                {selected.segments.map((seg) => {
                  const p = percent(seg.current - seg.start, seg.end - seg.start);
                  const color = seg.done
                    ? "var(--accent-teal)"
                    : seg.stolen_from != null
                      ? "var(--accent-amber)"
                      : "var(--accent-blue)";
                  return (
                    <div key={seg.id} className="thread-row">
                      <span className="mono" style={{ color: "var(--ink-secondary)" }}>
                        #{seg.id.toString().padStart(2, "0")}
                      </span>
                      <div className="mini-bar">
                        <div style={{ width: `${p}%`, background: color }} />
                      </div>
                      <span className="mono" style={{ textAlign: "right", color: seg.stolen_from != null ? "var(--accent-amber)" : "var(--ink-secondary)" }}>
                        {seg.done ? <CheckCircle2 size={12} style={{ verticalAlign: "middle" }} /> : `${p.toFixed(0)}%`}
                      </span>
                    </div>
                  );
                })}
              </div>
            </div>
          )}

          {selected.torrent_files && selected.torrent_files.length > 0 && (
            <div className="inspector-block">
              <div className="section-header" style={{ marginBottom: 4 }}>
                <h3 className="section-title" style={{ display: "flex", alignItems: "center", gap: 6 }}>
                  <FileBox size={14} /> Torrent files
                </h3>
                <span className="section-meta">
                  {selected.torrent_files.filter((f) => f.selected).length}/{selected.torrent_files.length}
                </span>
              </div>
              <div className="file-tree">
                {selected.torrent_files.map((file) => (
                  <label key={file.index} className="file-tree-row">
                    <input
                      type="checkbox"
                      checked={file.selected}
                      onChange={() => onToggleTorrentFile(selected.id, file.index)}
                    />
                    <span className="file-tree-path mono" title={file.path}>
                      {file.path}
                    </span>
                    <span className="mono" style={{ color: "var(--ink-secondary)", fontSize: 11 }}>
                      {formatBytes(file.size)}
                    </span>
                  </label>
                ))}
              </div>
            </div>
          )}
        </aside>
      )}
    </div>
  );
}
