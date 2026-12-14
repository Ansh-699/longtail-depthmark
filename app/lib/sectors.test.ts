import { expect, it } from "vitest";
import type { Summary } from "./api";
import { sortSectors, withHeld, type SectorColumn } from "./sectors";

const row = (name: string, id: number, value: number | null): Summary => ({
  id, name, slug: "sector-" + id, status: value === null ? "draft" : "active",
  level: value, capLevel: null, state: null, gap: value, change7d: value, sellableShare: value,
  impactBps: null, activeShare: null, constituents: value,
});
const rows = [row("Beta", 1, null), row("Alpha", 2, 2), row("Alpha II", 3, 10)];

it.each<SectorColumn>(["level", "sellableShare", "gap", "change7d", "constituents"])("ranks %s numerically with missing values last", (by) => {
  expect(sortSectors(rows, "", by, true).map(r => r.id)).toEqual([3, 2, 1]);
  expect(sortSectors(rows, "", by, false).map(r => r.id)).toEqual([2, 3, 1]);
});

it("sorts names within the search without reordering the source", () => {
  expect(sortSectors(rows, " aLPha ", "name", true).map(r => r.id)).toEqual([3, 2]);
  expect(sortSectors(rows, "", "name", false).map(r => r.id)).toEqual([2, 3, 1]);
  expect(sortSectors(rows, "missing", "name", true)).toEqual([]);
  expect(rows.map(r => r.id)).toEqual([1, 2, 3]);
});

it("prints the count and share of the weights an index holds, not those of a later measurement", () => {
  // Index 3 holds 19 tokens; the latest measurement would pick 20. Index 1 has no loaded page.
  const table = withHeld([row("Meme", 3, 20), row("Other", 1, 7)], [{ id: 3, count: 19, sellableShare: 0.00024 }]);
  expect(table.map((r) => [r.id, r.constituents, r.sellableShare])).toEqual([[3, 19, 0.00024], [1, 7, 7]]);
  expect(table[0].level).toBe(20);
});
