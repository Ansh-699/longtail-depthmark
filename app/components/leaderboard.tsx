"use client";
import { useMemo, useState } from "react";

import type { Summary } from "../lib/api";
import { level, pct, signedPct } from "../lib/format";

type Column = "name" | "level" | "change7d" | "sellableShare" | "gap" | "constituents";
const COLUMNS: [Column, string][] = [
  ["name", "Index"],
  ["level", "Level"],
  ["change7d", "7D backtest"],
  ["sellableShare", "Sellable share"],
  ["gap", "Gap vs cap"],
  ["constituents", "Tokens"],
];

export function Leaderboard({ rows }: { rows: Summary[] }) {
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<{ by: Column; down: boolean }>({ by: "sellableShare", down: true });
  const sorted = useMemo(() => {
    const value = (row: Summary) => row[sort.by];
    return rows.filter((row) => row.name.toLowerCase().includes(query.trim().toLowerCase())).sort((a, b) => {
      const [x, y] = [value(a), value(b)];
      // Rows without a value go last whichever way the column is sorted.
      if (x === null || y === null) return x === y ? 0 : x === null ? 1 : -1;
      const order = typeof x === "string" ? x.localeCompare(String(y)) : Number(x) - Number(y);
      return sort.down ? -order : order;
    });
  }, [rows, sort, query]);
  if (!rows.length) return <p className="muted">No sector data is available. Try reloading or <a href="/create">preview a rule</a>.</p>;
  return (
    <>
    {rows.length > 1 && <input className="search" type="search" value={query} onChange={(event) => setQuery(event.target.value)} aria-label="Find a sector" placeholder="Find a sector" />}
    <div className="table-scroll" tabIndex={0} role="region" aria-label="Sector indices"><table>
      <thead>
        <tr>
          {COLUMNS.map(([column, label]) => (
            <th key={column} aria-sort={sort.by === column ? (sort.down ? "descending" : "ascending") : "none"}>
              <button type="button" onClick={() => setSort({ by: column, down: sort.by === column ? !sort.down : true })}>
                {label} {sort.by === column && <span aria-hidden="true">{sort.down ? "↓" : "↑"}</span>}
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
            <td className={row.change7d === null ? "num" : row.change7d < 0 ? "num negative" : "num positive"}>{signedPct(row.change7d)}</td>
            <td className="num">{pct(row.sellableShare)}</td>
            <td className={row.gap === null ? "num" : row.gap < 0 ? "num negative" : "num positive"}>{signedPct(row.gap)}</td>
            <td className="num">{row.constituents ?? "–"}</td>
          </tr>
        ))}
      </tbody>
    </table></div>
    {!sorted.length && <p className="muted" role="status">No matching sector. <button onClick={() => setQuery("")} className="text-button">Clear search</button></p>}
    </>
  );
}
