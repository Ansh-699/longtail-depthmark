import { describe, expect, it } from "vitest";
import { measurement, type Chosen, type IndexView, type PoolRow, type Snapshot, type Summary, type TokenContext, type TokenRow } from "./api";
import { basketExit, compareWeights, holdings, methodLabel, reweighted, scenario, shift, totals, venues } from "./analysis";
import { nextMeasurement, onDevnet, onMainnet, onRollup, utcDate, utcTime } from "./format";
import { candleDate, nearestIndex, windowPoints } from "./chart";
import { canonical, DEFAULT_RULE, editableRule } from "./rule";

describe("index inspection", () => {
  it("uses dates, not ordinals, when a series is sparse", () => {
    const series = [1, 2, 3, 4, 7, 9].map((day) => ({time: 86400 * day, level: 1, capLevel: 1}));
    expect(windowPoints([...series].reverse(), 7)).toEqual(series.slice(2));
    expect(nearestIndex(series, 0.51)).toBe(3);
    expect(nearestIndex(series, 0.65)).toBe(4);
    expect(nearestIndex([], 0)).toBe(-1);
    expect(candleDate(0)).toBe("Jan 1");
  });

  it("holds other pools constant and cannot divide by zero", () => {
    const pool = (address: string, sellableUsd: number) => ({address, sellableUsd}) as PoolRow;
    const row = {marketCapUsd: 1000, pools: [pool("a", 75), pool("b", 25), pool("c", 0)]};
    expect(scenario(row, new Set(["a"]))).toMatchObject({base:100, available:25, lost:0.75, ratio:0.025});
    expect(scenario(row, new Set(["a", "b"]))).toMatchObject({available:0, lost:1, ratio:0});
    expect(scenario({marketCapUsd:null, pools:[]}, new Set())).toMatchObject({lost:null, ratio:null});
  });

  it("counts exits, entries and residual reweighting once", () => {
    const coin = (mint: string, wSellBps: number) => ({mint, wSellBps, wCapBps: 5000}) as Chosen;
    const first = [coin("a", 6000), coin("b", 4000)];
    expect(shift(first[0])).toBe(1000);
    expect(compareWeights(first, first).turnoverBps).toBe(0);
    expect(compareWeights(first, [coin("a", 5000), coin("c", 5000)])).toEqual({added:[coin("c", 5000)], removed:[coin("b", 4000)], turnoverBps:5000});
  });

  it("only restores rules whose exact bytes the editor can reproduce", () => {
    const form = {...DEFAULT_RULE, categories:["ai-agents"], top:7, fdvMin:1_000_000};
    expect(editableRule(canonical(form))).toEqual(form);
    expect(editableRule(canonical({...form, noHoneypot:true}))).toBeNull();
    expect(editableRule(canonical({...form, weightBy:"market_cap"}))).toBeNull();
    expect(editableRule(canonical({...form, top:4}))).toBeNull();
    expect(editableRule("invalid")).toBeNull();
    expect(editableRule(canonical(form).replace('"v":1','"v":2'))).toBeNull();
  });
});

it("groups the counted pools of current constituents only", () => {
  const pool = (dex: string, sellableUsd: number) => ({dex, sellableUsd}) as PoolRow;
  expect(venues([{mint:"a"}, {mint:"b"}], [
    {mint:"a", pools:[pool("first", 45), pool("second", 50), pool("inactive", 0)]},
    {mint:"b", pools:[pool("first", 25)]},
    {mint:"outside", pools:[pool("third", 700)]},
  ])).toEqual([["first", 70], ["second", 50]]);
});

it("limits a proportional sale at the first exhausted constituent even when total liquidity exceeds the order", () => {
  const rows = [{mint:"a",wSellBps:8000,wCapBps:5000},{mint:"b",wSellBps:2000,wCapBps:5000}] as Chosen[];
  const tokens = [{mint:"a",pools:[{dex:"X",sellableUsd:200}]},{mint:"b",pools:[{dex:"Y",sellableUsd:30}]}] as TokenRow[];
  expect(basketExit(rows,tokens,[],100,"wSellBps")).toMatchObject({capacity:150,shortfall:0,limited:0});
  expect(basketExit(rows,tokens,[],100,"wCapBps")).toMatchObject({capacity:60,shortfall:20,first:rows[1]});
  expect(basketExit(rows,tokens,["Y"],100,"wSellBps")).toMatchObject({capacity:0,shortfall:20,limited:1});
  expect(basketExit(rows,tokens,["Y","X"],100,"wSellBps")?.shortfall).toBe(100);
  expect(basketExit(rows,tokens.slice(1),[],100,"wSellBps")).toBeNull();
  expect(basketExit(rows.slice(1),tokens,[],100,"wSellBps")).toBeNull();
});

describe("what the chain holds", () => {
  it("prints the weights on chain, joined to the measurement where it has the token", () => {
    const chosen = (mint: string, wSellBps: number) => ({mint, symbol: mint.toUpperCase(), wSellBps, wCapBps: 5000, sellableUsd: 10, marketCapUsd: 1000, exitRatio: 0.01}) as Chosen;
    const snapshot = {
      selection: {constituents: [chosen("a", 6000), chosen("c", 4000)]},
      tokens: [{mint: "b", symbol: "B", sellableUsd: 30, marketCapUsd: 600}, {mint: "c", symbol: "ignored", sellableUsd: 1, marketCapUsd: 1}],
    } as Snapshot;
    const stored = [{mint: "a", wSellBps: 7000, wCapBps: 5000}, {mint: "b", wSellBps: 3000, wCapBps: 5000}];
    const rows = holdings(stored, snapshot);
    // The weights are the chain's, never the measurement's.
    expect(rows.map((row) => [row.mint, row.symbol, row.wSellBps, row.sellableUsd, row.exitRatio])).toEqual([["a", "A", 7000, 10, 0.01], ["b", "B", 3000, 30, 0.05]]);
    expect(reweighted(stored, snapshot.selection.constituents)).toBe(true);
    expect(reweighted(stored, [...stored].reverse())).toBe(false);
    expect(reweighted(stored, [stored[0], {...stored[1], wCapBps: 4999}])).toBe(true);
    expect(reweighted(stored, [stored[0]])).toBe(true);
    expect(totals(rows)).toEqual({sellableUsd: 40, marketCapUsd: 1600, sellableShare: 0.025, activeShare: 0.2});
    // Without a measurement the weights still print, and no partial sum is offered as the whole.
    const bare = holdings([...stored, {mint: "z", wSellBps: 0, wCapBps: 0}], null);
    expect(bare[2]).toEqual({mint: "z", wSellBps: 0, wCapBps: 0, symbol: "", sellableUsd: null, marketCapUsd: null, exitRatio: null, latestSellBps: null});
    expect(totals(bare)).toBeNull();
    expect(totals([])).toBeNull();
  });

  it("names each depth method and keeps the reason a pool is not counted", () => {
    const label = (method: string, trades = 0) => methodLabel({method, trades});
    expect(label("composition")).toBe("Constant-product formula");
    expect(label("walked")).toBe("Walked on chain (ticks/bins)");
    expect(label("measured", 212)).toBe("Measured from 212 trades");
    expect(label("bounded", 299)).toBe("Measured from 299 trades, capped at the quote-side bound");
    expect(label("not counted: too young")).toBe("Not counted: too young");
    expect(label("something new")).toBe("something new");
  });

  it("says when depth was measured and links each account to the cluster that holds it", () => {
    const noon = Date.UTC(2026, 11, 14, 12, 0, 0) / 1000;
    expect(utcTime(noon - 3600 * 4 + 2, noon)).toBe("08:00:02 UTC");
    expect(utcTime(noon - 86_400, noon)).toBe("13 Dec 2026 12:00:00 UTC");
    expect(utcDate(noon)).toBe("14 Dec 2026");
    expect(onDevnet("Spec")).toBe("https://explorer.solana.com/address/Spec?cluster=devnet");
    expect(onRollup("Page", "https://devnet-as.magicblock.app")).toBe("https://explorer.solana.com/address/Page?cluster=custom&customUrl=https%3A%2F%2Fdevnet-as.magicblock.app");
    expect(onMainnet("Mint")).toBe("https://explorer.solana.com/address/Mint");
  });

  it("prints the next measurement only from the time the service names, and never works one out", () => {
    const noon = Date.UTC(2026, 11, 14, 12, 0, 0) / 1000;
    expect(nextMeasurement(noon + 36_375, noon)).toBe("next measurement planned 22:06:15 UTC");
    expect(nextMeasurement(noon + 86_400, noon)).toBe("next measurement planned 15 Dec 2026 12:00:00 UTC");
    // A service that names no time, and a time that has passed: nothing is printed. On 14 Dec 2026 the page
    // assumed a pass every 4 hours where the service planned one every 12, and read "next pass due" for hours.
    for (const none of [undefined, null, 0, noon, noon - 1, Number.NaN]) expect(nextMeasurement(none, noon)).toBe("");

    const measured = noon - 7_200;
    const row = (id: number, more: Partial<Summary>) => ({ id, served: true, pinned: true, asOf: measured, ...more }) as Summary;
    const view = (more: Partial<IndexView>) => ({ id: 2, snapshot: { asOf: measured }, ...more }) as IndexView;
    // An index page and a token page take their own index's plan.
    expect(measurement({ index: view({ nextDepthAt: noon + 600 }) })).toEqual({ asOf: measured, next: noon + 600 });
    expect(measurement({ index: view({}) })).toEqual({ asOf: measured, next: null });
    expect(measurement({ index: view({ nextDepthAt: null, pinned: false }) })).toEqual({ asOf: measured, next: null });
    expect(measurement({ token: { asOf: measured, nextDepthAt: noon + 600 } as TokenContext })).toEqual({ asOf: measured, next: noon + 600 });
    expect(measurement({ token: { asOf: measured, pinned: true } as TokenContext })).toEqual({ asOf: measured, next: null });
    // The home page: the oldest measurement of the scheduled indices, and the earliest plan among the served ones.
    const rows = [row(2, { nextDepthAt: noon + 900 }), row(3, { asOf: measured - 60, nextDepthAt: noon + 600 }), row(9, { pinned: false, nextDepthAt: null }), row(7, { served: false, nextDepthAt: noon + 1 })];
    expect(measurement({ indices: rows, views: [] })).toEqual({ asOf: measured - 60, next: noon + 600 });
    // The service as deployed on 14 Dec 2026 sends no plan: the line then ends after its source.
    expect(measurement({ indices: [row(2, {}), row(3, {})], views: [] })).toEqual({ asOf: measured, next: null });
  });

  it("shows beside each stored weight what the latest measurement would give that token", () => {
    // The weights of index 2 (AI agents) as its SetWeights of 14 Dec 2026, 09:09:01 UTC, wrote them to Solana devnet
    // (transaction 22qXiaX5…YceAiqA): three tokens on the 25% cap and two sharing the rest. The measurement below is
    // invented, in the shape of the one that followed it: it ranks the first token last, and the page read as a
    // contradiction because nothing in the row said the stored weight came from an earlier measurement.
    const stored = [
      { mint: "CLAUDIA", wSellBps: 1250, wCapBps: 2091 }, { mint: "VIRTUAL", wSellBps: 2500, wCapBps: 2500 },
      { mint: "ARC", wSellBps: 2500, wCapBps: 2500 }, { mint: "SWARMS", wSellBps: 1250, wCapBps: 1169 }, { mint: "PIPPIN", wSellBps: 2500, wCapBps: 1740 },
    ];
    const chosen = (mint: string, sellableUsd: number, wSellBps: number) => ({ mint, symbol: mint, sellableUsd, wSellBps, wCapBps: 2000, marketCapUsd: 1e6, exitRatio: sellableUsd / 1e6 }) as Chosen;
    const latest = [chosen("CLAUDIA", 6000, 2110), chosen("VIRTUAL", 3000, 1055), chosen("ARC", 11000, 2500), chosen("SWARMS", 5215, 1835), chosen("PIPPIN", 11100, 2500)];
    const snapshot = { selection: { active: true, constituents: latest }, tokens: [] } as unknown as Snapshot;
    const rows = holdings(stored, snapshot);
    // The stored weights are printed as stored, row by row, each on its own mint...
    expect(rows.map((row) => [row.mint, row.wSellBps, row.wCapBps])).toEqual(stored.map((w) => [w.mint, w.wSellBps, w.wCapBps]));
    // ...and the measurement's own weight stands beside each, so the least sellable token's 25% is explained in its row.
    expect(Object.fromEntries(rows.map((row) => [row.mint, [row.sellableUsd, row.latestSellBps]]))).toEqual({
      CLAUDIA: [6000, 2110], VIRTUAL: [3000, 1055], ARC: [11000, 2500], SWARMS: [5215, 1835], PIPPIN: [11100, 2500],
    });
    expect(reweighted(stored, latest)).toBe(true);
    // A token the measurement leaves out would get no weight; without an active selection nothing is claimed.
    const without = { selection: { active: true, constituents: latest.slice(1) }, tokens: [] } as unknown as Snapshot;
    expect(holdings(stored, without)[0].latestSellBps).toBe(0);
    const inactive = { selection: { active: false, constituents: latest }, tokens: [] } as unknown as Snapshot;
    expect(holdings(stored, inactive).map((row) => row.latestSellBps)).toEqual([null, null, null, null, null]);
    expect(holdings(stored, null)[1].latestSellBps).toBeNull();
  });
});
