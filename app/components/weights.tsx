"use client";
import { useState } from "react";
import type { Holding } from "../lib/api";
import { DEMO } from "../lib/mode";
import { shift } from "../lib/analysis";
import { bps, onMainnet, pct, short, usd } from "../lib/format";

type Numeric = "wSellBps" | "wCapBps" | "sellableUsd" | "marketCapUsd" | "exitRatio";
const labels: Array<[Numeric, string]> = [
  ["wSellBps", "Sellable weight"], ["wCapBps", "Cap weight"], ["sellableUsd", "Sellable"],
  ["marketCapUsd", "Market cap"], ["exitRatio", "Exit ratio"],
];

/** A weights table. With `indexId` the rows are an index's constituents and link to their tokens. */
export function Weights({ rows, indexId, pools }: { rows: Holding[]; indexId?: number; pools?: Record<string, number> }) {
  const [order, setOrder] = useState<{ col: Numeric; down: boolean }>({ col: "wSellBps", down: true });
  // A constituent the measurement did not see has no figure: keep it last either way.
  const sorted = [...rows].sort((a, b) => {
    const x = a[order.col], y = b[order.col];
    if (x === null || y === null) return x === y ? 0 : x === null ? 1 : -1;
    return (y - x) * (order.down ? 1 : -1);
  });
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
          {indexId && <><th>Shift (pp)</th><th>Pools</th>{!DEMO && <th>Solana mainnet mint</th>}</>}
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
                {!DEMO && <td><a href={onMainnet(c.mint)} title={c.mint}>{short(c.mint)}</a></td>}
              </>}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
