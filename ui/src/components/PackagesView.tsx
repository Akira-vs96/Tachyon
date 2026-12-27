import { useState } from "react";
import { Download, Package, RefreshCw, Trash2 } from "lucide-react";
import type { PackageItem } from "../types";

interface PackagesViewProps {
  packages: PackageItem[];
  installing: boolean;
  onInstall: (target: string) => void;
  onRemove: (name: string) => void;
}

export function PackagesView({
  packages,
  installing,
  onInstall,
  onRemove,
}: PackagesViewProps) {
  const [target, setTarget] = useState("");

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = target.trim();
    if (!trimmed) return;
    onInstall(trimmed);
    setTarget("");
  };

  return (
    <div className="panel-scroll" style={{ width: "100%" }}>
      <section className="panel-card" style={{ marginBottom: 16 }}>
        <div className="section-header">
          <h2 className="section-title" style={{ display: "flex", alignItems: "center", gap: 7 }}>
            <Download size={15} color="var(--accent-blue)" /> Install package or archive
          </h2>
          <span className="section-meta">3-stage pipeline: download, extract, register</span>
        </div>
        <form className="input-row" onSubmit={handleSubmit}>
          <input
            className="text-input mono"
            value={target}
            onChange={(e) => setTarget(e.target.value)}
            placeholder="owner/repo[@tag], gitlab:group/proj, apt:ripgrep, URL, or drop .deb / .msi / .zip"
            aria-label="Install target"
          />
          <button className="btn btn-primary" type="submit" disabled={installing || !target.trim()}>
            {installing ? "Installing…" : "Install"}
          </button>
        </form>
      </section>

      <section className="panel-card">
        <div className="section-header">
          <h2 className="section-title" style={{ display: "flex", alignItems: "center", gap: 7 }}>
            <Package size={15} color="var(--accent-teal)" /> Installed programs
          </h2>
          <span className="section-meta">{packages.length} managed</span>
        </div>

        {packages.length === 0 ? (
          <div className="empty-state">
            No packages installed through Tachyon yet. Enter a GitHub repo or drop an installer above.
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>Name</th>
                <th>Version</th>
                <th>Provider</th>
                <th>Install path</th>
                <th style={{ textAlign: "right" }}>Actions</th>
              </tr>
            </thead>
            <tbody>
              {packages.map((pkg) => (
                <tr key={pkg.id}>
                  <td style={{ fontWeight: 600 }}>{pkg.name}</td>
                  <td className="mono">{pkg.version ?? "—"}</td>
                  <td>
                    <span className="badge badge-muted">{pkg.provider}</span>
                  </td>
                  <td className="mono" style={{ fontSize: 11.5, color: "var(--ink-secondary)" }}>
                    {pkg.install_path}
                  </td>
                  <td style={{ textAlign: "right" }}>
                    <div style={{ display: "inline-flex", gap: 6 }}>
                      <button
                        className="btn"
                        disabled={installing}
                        onClick={() => onInstall(pkg.source)}
                        title="Check and reinstall latest"
                      >
                        <RefreshCw size={12} /> Update
                      </button>
                      <button
                        className="btn btn-danger"
                        onClick={() => onRemove(pkg.name)}
                        title="Uninstall package"
                      >
                        <Trash2 size={12} /> Remove
                      </button>
                    </div>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>
    </div>
  );
}
