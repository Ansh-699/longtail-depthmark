"use client";
import { useState } from "react";
import { candleDate, chart, nearestIndex, windowPoints, type Point } from "../lib/chart";
import { level, signedPct } from "../lib/format";
import { Attribution } from "./attribution";

/** HTML labels stay readable when the inner SVG scales to a phone. `weights`
 * names what was backtested: the weights an index holds on Solana, or those
 * of its latest measurement while the two differ. A preview and the fixture
 * demo have neither. */
export function IndexChart({ points, weights }: { points: Point[]; weights?: "onchain" | "measured" }) {
  const [days, setDays] = useState(30);
  const [hover, setHover] = useState<number | null>(null);
  const all = windowPoints(points, 30);
  const visible = windowPoints(all, days);
  const selected = visible.length >= 2 ? visible : all;
  const drawn = chart(selected, 720, 200, 0);
  if (!drawn) return <p className="muted">Waiting for two daily closes across all constituents.</p>;
  const { min, max } = drawn;
  const last = selected.length - 1;
  const span = selected[last].time - selected[0].time;
  const i = Math.min(last, hover ?? last);
  const current = selected[i];
  const x = span ? (current.time - selected[0].time) / span * 100 : 50;
  const y = (n: number) => max === min ? 50 : (max - n) / (max - min) * 100;
  const date = candleDate(current.time);
  const gap = current.capLevel > 0 ? signedPct(current.level / current.capLevel - 1) : "–";
  const activeDays = selected === visible ? days : 30;
  return (
    <figure className="chart">
      <div className="chart-top">
        <strong>Backtest</strong>
        <div className="segment" role="group" aria-label="Chart window">
          {[7, 14, 30].map((range) => (
            <button key={range} type="button" aria-pressed={range === activeDays}
              disabled={windowPoints(all, range).length < 2}
              onClick={() => { setDays(range); setHover(null); }}>{range}D</button>
          ))}
        </div>
      </div>
      <div className="legend">
        <div><span className="key">Sellable-weighted</span><b>{level(current.level)}</b></div>
        <div><span className="key cap-key">Cap-weighted</span><b>{level(current.capLevel)}</b></div>
        <div className="gap-read"><span>{date} backtest gap</span><b>{gap}</b></div>
      </div>
      <div className="plot" tabIndex={0} role="slider" aria-label="Inspect daily closes"
        aria-valuemin={0} aria-valuemax={last} aria-valuenow={i}
        aria-valuetext={`${date}, sellable ${level(current.level)}, cap ${level(current.capLevel)}, gap ${gap}`}
        onPointerMove={(e) => {
          const bounds = e.currentTarget.getBoundingClientRect();
          setHover(nearestIndex(selected, (e.clientX - bounds.left) / bounds.width));
        }}
        onPointerDown={(e) => {
          const bounds = e.currentTarget.getBoundingClientRect();
          setHover(nearestIndex(selected, (e.clientX - bounds.left) / bounds.width));
        }}
        onPointerLeave={(e) => { if (e.pointerType === "mouse") setHover(null); }}
        onKeyDown={(e) => {
          const keys: Record<string, number> = { ArrowLeft: i - 1, ArrowDown: i - 1, ArrowRight: i + 1, ArrowUp: i + 1, Home: 0, End: last };
          if (!Object.hasOwn(keys, e.key)) return;
          e.preventDefault();
          setHover(Math.max(0, Math.min(last, keys[e.key])));
        }}>
        {(min === max ? [min] : [min, (min + max) / 2, max]).map((value) => (
          <span className="gridline" key={value} style={{ top: y(value) + "%" }}><span>{level(value)}</span></span>
        ))}
        <svg viewBox="0 0 720 200" preserveAspectRatio="none" aria-hidden="true">
          <path d={drawn.gap} className="chart-gap" />
          <path d={drawn.capLevel} className="chart-cap" fill="none" />
          <path d={drawn.level} className="chart-level" fill="none" />
        </svg>
        <span className="cursor" style={{ left: x + "%" }}>
          <i style={{ top: y(current.level) + "%" }} />
          <i style={{ top: y(current.capLevel) + "%" }} />
        </span>
        <div className="dates">
          {[0, 1, 2, 3, 4].map((part) => <span key={part}>{candleDate(selected[0].time + span * part / 4)}</span>)}
        </div>
      </div>
      <figcaption>{weights
        ? `Backtest: ${weights === "onchain" ? "today’s on-chain weights" : "the latest measured weights"} over ${selected.length} daily closes. Not the on-chain level history.`
        : `${selected.length} UTC closes with current weights. Past performance is simulated.`}</figcaption>
      <Attribution />
    </figure>
  );
}
