import type { Summary } from "./api";

export type SectorColumn = "name" | "level" | "change7d" | "sellableShare" | "gap" | "constituents";

/** The table's token count and sellable share for an index whose page was loaded: those of the weights it holds,
 * as the panel above the table and its own page print them. The service's row gives the latest measurement's. */
export function withHeld(rows: Summary[], held: { id: number; count: number; sellableShare: number | null }[]): Summary[] {
  const byId = new Map(held.map((sector) => [sector.id, sector]));
  return rows.map((row) => {
    const sector = byId.get(row.id);
    return sector ? { ...row, constituents: sector.count, sellableShare: sector.sellableShare } : row;
  });
}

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
