"use client";
import { useMemo, useState } from "react";

import type { Summary } from "../lib/api";
import { level, pct, signedPct } from "../lib/format";
import { sortSectors, type SectorColumn } from "../lib/sectors";

const COLUMNS: [SectorColumn, string][] = [
  ["name", "Index"],
  ["level", "Level"],
  ["change7d", "7D backtest"],
  ["sellableShare", "Sellable share"],
  ["gap", "Gap vs cap"],
  ["constituents", "Tokens"],
];

const colour = (value: number | null) => value === null ? "" : value < 0 ? "negative" : "positive";

export function Leaderboard({ rows }: { rows: Summary[] }) {
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<{ by: SectorColumn; down: boolean }>({ by: "sellableShare", down: true });
  const sorted = useMemo(() => sortSectors(rows, query, sort.by, sort.down), [rows, sort, query]);
  const changeSort = (by: SectorColumn) => setSort({ by, down: sort.by === by ? !sort.down : by !== "name" });
  if (!rows.length) return <p className="muted">No sector data is available. Try reloading or <a href="/create">preview a rule</a>.</p>;
  return (
    <section aria-label="Sector indices" className="sectors" id="sectors">
      <div className="headline">
        <h2>Sector indices</h2>
      {rows.length > 1 && <input className="search" type="search" value={query} onChange={(event) => setQuery(event.target.value)} aria-label="Find a sector" placeholder="Find a sector" />}
      </div>
      <div className="sector-sort">
        <label htmlFor="sector-sort">Sort by</label>
        <select id="sector-sort" value={sort.by} onChange={(event) => changeSort(event.target.value as SectorColumn)}>
          {COLUMNS.map(([column, label]) => <option key={column} value={column}>{label}</option>)}
        </select>
        <button type="button" className="secondary" onClick={() => changeSort(sort.by)}
          aria-label={sort.down ? "Descending order. Sort ascending" : "Ascending order. Sort descending"}>
          <span aria-hidden="true">{sort.down ? "↓" : "↑"}</span> {sort.down ? "Desc" : "Asc"}
        </button>
      </div>
      <div className="table-scroll">
        <table aria-label="Sector ranking">
          <thead>
            <tr>
              {COLUMNS.map(([column, label]) => (
                <th key={column} scope="col" aria-sort={sort.by === column ? (sort.down ? "descending" : "ascending") : "none"}>
                  <button type="button" onClick={() => changeSort(column)}>
                    {label} {sort.by === column && <span aria-hidden="true">{sort.down ? "↓" : "↑"}</span>}
                  </button>
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {sorted.map((row) => (
              <tr key={row.id}>
                <td className="sector-name">
                  <a href={`/i/${row.slug}`}>{row.name}</a> {row.status !== "active" && <span className="badge">{row.status}</span>}
                  {row.state && row.state !== "live" && <span className="badge warn">{row.state}</span>}
                </td>
                <td className="sector-level"><span>Level</span>{level(row.level)}</td>
                <td className={colour(row.change7d)}><span>7D backtest</span>{signedPct(row.change7d)}</td>
                <td className="sector-share"><span>Sellable share</span>{pct(row.sellableShare)}</td>
                <td className={colour(row.gap)}><span>Gap vs cap</span>{signedPct(row.gap)}</td>
                <td className="sector-count">{row.constituents ?? "–"}<span> {row.constituents === 1 ? "token" : "tokens"}</span></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {!sorted.length && <p className="muted" role="status">No matching sector. <button onClick={() => setQuery("")} className="text-button">Clear search</button></p>}
    </section>
  );
}
