import type { Summary } from "./api";

export type SectorColumn = "name" | "level" | "change7d" | "sellableShare" | "gap" | "constituents";

export function sortSectors(rows: Summary[], query: string, by: SectorColumn, down: boolean) {
  const term = query.trim().toLowerCase();
  return rows.filter((row) => row.name.toLowerCase().includes(term)).sort((a, b) => {
    const x = a[by], y = b[by];
    // Keep unmeasured indices last in both directions.
    if (x === null || y === null) return x === y ? 0 : x === null ? 1 : -1;
    const order = typeof x === "string" ? x.localeCompare(String(y)) : x - Number(y);
    return down ? -order : order;
  });
}
