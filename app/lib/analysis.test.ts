import { describe, expect, it } from "vitest";
import type { Chosen, PoolRow, Snapshot, TokenRow } from "./api";
import { basketExit, compareWeights, holdings, methodLabel, reweighted, scenario, shift, totals, venues } from "./analysis";
import { nextPass, onDevnet, onMainnet, onRollup, utcDate, utcTime } from "./format";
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
    expect(bare[2]).toEqual({mint: "z", wSellBps: 0, wCapBps: 0, symbol: "", sellableUsd: null, marketCapUsd: null, exitRatio: null});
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
    expect(nextPass(noon - 14_400 + 61, noon, 14_400)).toBe("next pass in 2 min");
    expect(nextPass(noon - 14_400, noon, 14_400)).toBe("next pass due");
    expect(onDevnet("Spec")).toBe("https://explorer.solana.com/address/Spec?cluster=devnet");
    expect(onRollup("Page", "https://devnet-as.magicblock.app")).toBe("https://explorer.solana.com/address/Page?cluster=custom&customUrl=https%3A%2F%2Fdevnet-as.magicblock.app");
    expect(onMainnet("Mint")).toBe("https://explorer.solana.com/address/Mint");
  });
});
