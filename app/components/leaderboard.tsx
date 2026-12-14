"use client";
import { useMemo, useState } from "react";

import type { Summary } from "../lib/api";
import { DEMO } from "../lib/mode";
import { level, pct, signedPct } from "../lib/format";
import { sortSectors, type SectorColumn } from "../lib/sectors";

// The fixture demo has no chain: its level is a sample close.
const LEVEL = DEMO ? "Level" : "On-chain level (devnet)";
// The chart above the table has a gap of its own, a backtest's: this one is the on-chain level against its twin.
const GAP = DEMO ? "Gap vs cap" : "On-chain gap vs cap";
// A sellable figure says that it is an estimate where it stands. The sample figures are invented.
const SHARE = DEMO ? "Sellable share" : "Sellable share (estimate)";
const COLUMNS: [SectorColumn, string][] = [
  ["name", "Index"],
  ["level", LEVEL],
  ["change7d", "7D backtest"],
  ["sellableShare", SHARE],
  ["gap", GAP],
  ["constituents", "Tokens"],
];

const colour = (value: number | null) => value === null ? "" : value < 0 ? "negative" : "positive";

const HINTS: Partial<Record<SectorColumn, string>> = DEMO ? {} : {
  level: "The level the program computed in the MagicBlock rollup, as the service last read it. An index page reads it live.",
  change7d: "Seven-day change of a backtest over daily closes. Not the on-chain level history.",
  sellableShare: "Estimate from the latest depth measurement.",
};

const waits = (row: Summary) => row.status === "draft" ? "draft" : row.status === "suspended" ? "suspended" : row.status === "retired" ? "retired" : "not served";

/** `all` is every index on chain; the table holds the ones the service prices. */
export function Leaderboard({ rows: all }: { rows: Summary[] }) {
  const rows = useMemo(() => all.filter((row) => row.served !== false), [all]);
  const others = all.filter((row) => row.served === false);
  const [query, setQuery] = useState("");
  const [sort, setSort] = useState<{ by: SectorColumn; down: boolean }>({ by: "sellableShare", down: true });
  const sorted = useMemo(() => sortSectors(rows, query, sort.by, sort.down), [rows, sort, query]);
  const changeSort = (by: SectorColumn) => setSort({ by, down: sort.by === by ? !sort.down : by !== "name" });
  const rest = others.length > 0 && (
    <details>
      <summary>Other indices on chain ({others.length})</summary>
      <p className="muted">On Solana, but the service is not pricing them: drafts, suspended and retired indices.</p>
      <ul>{others.map((row) => (
        <li key={row.id}><a href={`/i/${row.slug}`}>{row.name || `Index ${row.id}`}</a> <span className="badge">{waits(row)}</span></li>
      ))}</ul>
    </details>
  );
  if (!rows.length) return <>
    <p className="muted" id="sectors">{DEMO ? "No sector data is available." : "No index is being priced right now."} Try reloading or <a href="/create">preview a rule</a>.</p>
    {rest}
  </>;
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
                <th key={column} scope="col" title={HINTS[column]} aria-sort={sort.by === column ? (sort.down ? "descending" : "ascending") : "none"}>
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
                <td className="sector-level"><span>{LEVEL}</span>{level(row.level)}</td>
                <td className={colour(row.change7d)}><span>7D backtest</span>{signedPct(row.change7d)}</td>
                <td className="sector-share"><span>{SHARE}</span>{pct(row.sellableShare)}</td>
                <td className={colour(row.gap)}><span>{GAP}</span>{signedPct(row.gap)}</td>
                <td className="sector-count">{row.constituents ?? "–"}<span> {row.constituents === 1 ? "token" : "tokens"}</span></td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {!sorted.length && <p className="muted" role="status">No matching sector. <button onClick={() => setQuery("")} className="text-button">Clear search</button></p>}
      {rest}
    </section>
  );
}
