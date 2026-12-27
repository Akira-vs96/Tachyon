import { formatSpeed } from "../lib/format";

interface TelemetryStripProps {
  velocityHistory: number[];
  baselineHistory: number[];
  aggregateSpeedBps: number;
  activeThreads: number;
  workSteals: number;
  activeRoute: string;
}

export function TelemetryStrip({
  velocityHistory,
  baselineHistory,
  aggregateSpeedBps,
  activeThreads,
  workSteals,
  activeRoute,
}: TelemetryStripProps) {
  const w = 520;
  const h = 64;
  const maxVal = Math.max(
    1,
    ...velocityHistory,
    ...baselineHistory
  ) * 1.15;

  const toPoints = (series: number[]) => {
    if (series.length === 0) return `0,${h}`;
    const step = series.length > 1 ? w / (series.length - 1) : w;
    return series
      .map((val, i) => {
        const x = i * step;
        const y = h - (val / maxVal) * (h - 6) - 2;
        return `${x.toFixed(1)},${y.toFixed(1)}`;
      })
      .join(" ");
  };

  const mainPts = toPoints(velocityHistory);
  const basePts = toPoints(baselineHistory);
  const fillPts = `0,${h} ${mainPts} ${w},${h}`;

  return (
    <section className="telemetry-strip" aria-label="Live telemetry">
      <div className="telemetry-cell telemetry-graph-cell">
        <svg
          className="oscilloscope-svg"
          viewBox={`0 0 ${w} ${h}`}
          preserveAspectRatio="none"
          role="img"
          aria-label="Download throughput oscilloscope"
        >
          <defs>
            <linearGradient id="velFill" x1="0" y1="0" x2="0" y2="1">
              <stop offset="0%" stopColor="#3b9eff" stopOpacity="0.28" />
              <stop offset="100%" stopColor="#3b9eff" stopOpacity="0.01" />
            </linearGradient>
          </defs>
          {[0.25, 0.5, 0.75].map((r) => (
            <line
              key={r}
              x1="0"
              y1={h * r}
              x2={w}
              y2={h * r}
              stroke="#1d2738"
              strokeWidth="1"
            />
          ))}
          <polyline
            fill="none"
            stroke="#5f6f8a"
            strokeWidth="1.25"
            strokeDasharray="4 4"
            points={basePts}
          />
          <polygon fill="url(#velFill)" points={fillPts} />
          <polyline
            fill="none"
            stroke="#3b9eff"
            strokeWidth="2"
            points={mainPts}
          />
        </svg>
      </div>

      <div className="telemetry-cell">
        <div className="telemetry-label">Throughput</div>
        <div className="telemetry-value mono">{formatSpeed(aggregateSpeedBps)}</div>
        <div className="telemetry-sub">Dashed trace shows baseline</div>
      </div>

      <div className="telemetry-cell">
        <div className="telemetry-label">Active threads</div>
        <div className="telemetry-value mono">{activeThreads}</div>
        <div className="telemetry-sub">{workSteals} work-steal handoffs</div>
      </div>

      <div className="telemetry-cell">
        <div className="telemetry-label">Active route</div>
        <div className="telemetry-value" style={{ fontSize: 16, color: activeRoute === "WARP" ? "var(--accent-teal)" : "var(--ink-primary)" }}>
          {activeRoute}
        </div>
        <div className="telemetry-sub">Auto-restore on exit</div>
      </div>
    </section>
  );
}
