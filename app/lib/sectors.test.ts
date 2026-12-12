import { expect, it } from "vitest";
import type { Summary } from "./api";
import { sortSectors, type SectorColumn } from "./sectors";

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
