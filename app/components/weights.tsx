"use client";
import { useState } from "react";
import type { Chosen } from "../lib/api";
import { shift } from "../lib/analysis";
import { bps, pct, short, usd } from "../lib/format";

type Numeric = "wSellBps" | "wCapBps" | "sellableUsd" | "marketCapUsd" | "exitRatio";
const labels: Array<[Numeric, string]> = [
  ["wSellBps", "Sellable weight"], ["wCapBps", "Cap weight"], ["sellableUsd", "Sellable"],
  ["marketCapUsd", "Market cap"], ["exitRatio", "Exit ratio"],
];

export function Weights({ rows, indexId, pools }: { rows: Chosen[]; indexId?: number; pools?: Record<string, number> }) {
  const [order, setOrder] = useState<{ col: Numeric; down: boolean }>({ col: "wSellBps", down: true });
  const sorted = [...rows].sort((a, b) => (b[order.col] - a[order.col]) * (order.down ? 1 : -1));
  const high = Math.max(1, ...rows.flatMap(row => [row.wCapBps, row.wSellBps]));
  const shown = indexId ? labels : labels.slice(0, 3);
  return (
    <div className="table-scroll" role="region" tabIndex={0} aria-label={indexId ? "Constituents" : "Proposed weights"}>
      <table>
        <thead><tr>
          <th>Token</th>
          {shown.map(([col, label]) => (
            <th key={col} aria-sort={col === order.col ? order.down ? "descending" : "ascending" : "none"}>
              <button type="button" onClick={() => setOrder({ col, down: col !== order.col || !order.down })}>
                {label} {col === order.col && <span aria-hidden="true">{order.down ? "↓" : "↑"}</span>}
              </button>
            </th>
          ))}
          {indexId && <><th>Shift (pp)</th><th>Pools</th></>}
        </tr></thead>
        <tbody>
          {sorted.map((c) => (
            <tr key={c.mint}>
              <td>{indexId ? <a href={`/token/${c.mint}?index=${indexId}`}>{c.symbol || short(c.mint)}</a> : c.symbol || short(c.mint)}</td>
              <td className="num"><span className="weight-bar"><i aria-hidden="true" style={{width: (c.wSellBps / high * 100) + "%"}} /></span>{bps(c.wSellBps)}</td>
              <td className="num"><span className="weight-bar twin"><i aria-hidden="true" style={{width: (c.wCapBps / high * 100) + "%"}} /></span>{bps(c.wCapBps)}</td>
              <td className="num">{usd(c.sellableUsd)}</td>
              {indexId && <>
                <td className="num">{usd(c.marketCapUsd)}</td>
                <td className="num">{pct(c.exitRatio)}</td>
                <td className={shift(c) > 0 ? "num positive" : shift(c) < 0 ? "num negative" : "num"}>{shift(c) > 0 && "+"}{(shift(c) / 100).toFixed(2)}</td>
                <td className="num">{pools?.[c.mint] ?? 0}</td>
              </>}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
