import { chart, type Point } from "../lib/chart";
import { Attribution } from "./attribution";
import { level } from "../lib/format";

/** Two lines and the gap between them. Plain SVG: it renders on the server and needs no script. */
export function IndexChart({ points, width = 640, height = 240 }: { points: Point[]; width?: number; height?: number }) {
  const drawn = chart(points, width, height);
  if (!drawn) return <p className="muted">Not enough history to draw yet.</p>;
  return (
    <figure className="chart">
      <svg viewBox={`0 0 ${drawn.width} ${drawn.height}`} role="img" aria-label={`Index level from ${level(drawn.min)} to ${level(drawn.max)}: sellable-weighted against cap-weighted`}>
        <path d={drawn.gap} className="chart-gap" />
        <path d={drawn.capLevel} className="chart-cap" fill="none" />
        <path d={drawn.level} className="chart-level" fill="none" />
      </svg>
      <figcaption>
        <span className="key key-level">Sellable-weighted</span> <span className="key key-cap">Cap-weighted</span>
        <span className="muted"> 30-day backtest of the current weights</span>
        <Attribution />
      </figcaption>
    </figure>
  );
}
