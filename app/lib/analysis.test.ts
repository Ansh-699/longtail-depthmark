import { describe, expect, it } from "vitest";
import type { Chosen, PoolRow, TokenRow } from "./api";
import { basketExit, compareWeights, scenario, shift, venues } from "./analysis";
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
