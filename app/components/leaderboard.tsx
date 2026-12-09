"use client";
import { useMemo, useState } from "react";

import type { Summary } from "../lib/api";
import { level, pct, signedPct } from "../lib/format";

type Column = "name" | "level" | "change7d" | "sellableShare" | "gap" | "constituents";
const COLUMNS: [Column, string][] = [
  ["name", "Index"],
  ["level", "Level"],
  ["change7d", "7 days"],
  ["sellableShare", "Sellable share"],
  ["gap", "Gap to cap-weighted"],
  ["constituents", "Tokens"],
];

export function Leaderboard({ rows }: { rows: Summary[] }) {
  const [sort, setSort] = useState<{ by: Column; down: boolean }>({ by: "sellableShare", down: true });
  const sorted = useMemo(() => {
    const value = (row: Summary) => row[sort.by];
    return [...rows].sort((a, b) => {
      const [x, y] = [value(a), value(b)];
      // Rows without a value go last whichever way the column is sorted.
      if (x === null || y === null) return x === y ? 0 : x === null ? 1 : -1;
      const order = typeof x === "string" ? x.localeCompare(String(y)) : Number(x) - Number(y);
      return sort.down ? -order : order;
    });
  }, [rows, sort]);
  if (!rows.length) return <p className="muted">No index is live yet.</p>;
  return (
    <table>
      <thead>
        <tr>
          {COLUMNS.map(([column, label]) => (
            <th key={column} aria-sort={sort.by === column ? (sort.down ? "descending" : "ascending") : "none"}>
              <button type="button" onClick={() => setSort({ by: column, down: sort.by === column ? !sort.down : true })}>
                {label}
              </button>
            </th>
          ))}
        </tr>
      </thead>
      <tbody>
        {sorted.map((row) => (
          <tr key={row.id}>
            <td>
              <a href={`/i/${row.slug}`}>{row.name}</a> {row.status !== "active" && <span className="badge">{row.status}</span>}
              {row.state && row.state !== "live" && <span className="badge warn">{row.state}</span>}
            </td>
            <td className="num">{level(row.level)}</td>
            <td className="num">{signedPct(row.change7d)}</td>
            <td className="num">{pct(row.sellableShare)}</td>
            <td className="num">{signedPct(row.gap)}</td>
            <td className="num">{row.constituents ?? "–"}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}
