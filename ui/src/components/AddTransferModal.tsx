import { useState } from "react";
import { X } from "lucide-react";

interface AddTransferModalProps {
  initialValue?: string;
  onClose: () => void;
  onAdd: (source: string, connections: number) => void;
}

export function AddTransferModal({ initialValue = "", onClose, onAdd }: AddTransferModalProps) {
  const [source, setSource] = useState(initialValue);
  const [connections, setConnections] = useState(16);

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!source.trim()) return;
    onAdd(source.trim(), connections);
    onClose();
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="section-header">
          <h2 className="section-title">Add transfer</h2>
          <button className="btn btn-icon" onClick={onClose} aria-label="Close modal">
            <X size={14} />
          </button>
        </div>

        <form onSubmit={handleSubmit} style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div>
            <label htmlFor="source-input" style={{ display: "block", fontSize: 12, color: "var(--ink-secondary)", marginBottom: 5 }}>
              HTTP URL, magnet link, .torrent path, or HLS/DASH playlist
            </label>
            <input
              id="source-input"
              className="text-input mono"
              style={{ width: "100%" }}
              autoFocus
              value={source}
              onChange={(e) => setSource(e.target.value)}
              placeholder="https://... or magnet:?xt=urn:btih:..."
            />
          </div>

          <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between" }}>
            <label htmlFor="conn-range" style={{ fontSize: 12.5, color: "var(--ink-secondary)" }}>
              Parallel streams (HTTP Range work-stealing)
            </label>
            <div style={{ display: "flex", alignItems: "center", gap: 10 }}>
              <input
                id="conn-range"
                type="range"
                min={1}
                max={32}
                value={connections}
                onChange={(e) => setConnections(Number(e.target.value))}
              />
              <span className="mono" style={{ width: 26, textAlign: "right" }}>
                {connections}
              </span>
            </div>
          </div>

          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 6 }}>
            <button type="button" className="btn" onClick={onClose}>
              Cancel
            </button>
            <button type="submit" className="btn btn-primary" disabled={!source.trim()}>
              Start download
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
