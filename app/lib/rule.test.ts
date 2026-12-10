import { describe, expect, it } from "vitest";

import { idOf } from "./api.js";
import { chart } from "./chart.js";
import { embedHtml } from "./embed.js";
import { ago, bps, level, pct, short, signedPct, usd } from "./format.js";
import { canonical, DEFAULT_RULE, minConstituents, params, problems, type RuleForm } from "./rule.js";

// The two canonical strings in crates/indexmath/src/rules.rs.
const SHORT = '{"v":1,"universe":{"categories":["artificial-intelligence"]},"filter":{"sellable_min":5000,"pool_age_h_min":72},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}';
const FULL =
  '{"v":1,"universe":{"categories":["artificial-intelligence"],"megafilter":{"age_h_max":720}},"filter":{"sellable_min":5000,"fdv_min":1000000,"pool_age_h_min":72,"checks":["no_honeypot"]},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}';
const MINT_A = "DezXAZ8z7PnrnRJjz3wXBoRgixCa6xjnB7YaB1pPB263";
const MINT_B = "EKpQGSJtjMFqKZ9KQanSqYXRcF8fBopzLHYxdM65zcjm";
const base: RuleForm = { ...DEFAULT_RULE, categories: ["artificial-intelligence"] };

describe("the rule form", () => {
  it("writes the bytes the Rust rule language writes", () => {
    expect(canonical(base)).toBe(SHORT);
    expect(canonical({ ...base, megafilterAgeHMax: 720, fdvMin: 1_000_000, noHoneypot: true })).toBe(FULL);
    // Lists are sorted and deduplicated, blanks dropped: the same rule from any typing order.
    const shuffled = canonical({ ...base, categories: ["solana-meme-coins", " artificial-intelligence ", "solana-meme-coins", ""], exclude: [MINT_B, MINT_A, MINT_B] });
    expect(shuffled).toBe(
      `{"v":1,"universe":{"categories":["artificial-intelligence","solana-meme-coins"],"exclude":["${MINT_A}","${MINT_B}"]},"filter":{"sellable_min":5000,"pool_age_h_min":72},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}`,
    );
  });

  it("derives the program's parameters the way the service does", () => {
    expect(params(base)).toEqual({ minN: 5, topN: 20, capBps: 2500, impactBps: 200 });
    // The cases in rules.rs: the minimum follows the cap.
    for (const [cap, min] of [[10_000, 5], [2_500, 5], [1_500, 7], [1_000, 10], [400, 25]] as const) expect(minConstituents(cap), String(cap)).toBe(min);
  });

  it("names every bound the service would refuse at", () => {
    expect(problems(base)).toEqual([]);
    const refused = (change: Partial<RuleForm>) => problems({ ...base, ...change }).length > 0;
    expect(refused({ categories: [] })).toBe(true);
    expect(refused({ categories: [], include: [MINT_A] })).toBe(false);
    expect(refused({ categories: [], megafilterAgeHMax: 720 })).toBe(false);
    expect(refused({ categories: ["AI Agents"] })).toBe(true);
    expect(refused({ include: ["not-a-mint"] })).toBe(true);
    expect(refused({ include: [MINT_A], exclude: [MINT_A] })).toBe(true);
    for (const top of [0, 4, 26, 5.5]) expect(refused({ top }), String(top)).toBe(true);
    expect(refused({ capBps: 499 })).toBe(true);
    expect(refused({ capBps: 500 })).toBe(false);
    expect(refused({ capBps: 10_001 })).toBe(true);
    for (const impactBps of [49, 501]) expect(refused({ impactBps })).toBe(true);
    for (const impactBps of [50, 500]) expect(refused({ impactBps })).toBe(false);
    expect(refused({ sellableMin: 4_999 })).toBe(true);
    expect(refused({ poolAgeHMin: 71 })).toBe(true);
    expect(refused({ fdvMin: -1 })).toBe(true);
    // Nine excluded mints do not fit the account; six do.
    const mints = Array.from({ length: 9 }, (_, i) => `${i + 1}${MINT_A.slice(1)}`);
    expect(refused({ exclude: mints.slice(0, 6) })).toBe(false);
    expect(problems({ ...base, exclude: mints }).join(" ")).toContain("510 fit on chain");
  });
});

describe("formatting", () => {
  it("prints dollars, percentages and levels", () => {
    expect([usd(874e6), usd(91_028), usd(62), usd(1.5e9), usd(12_345_678), usd(null), usd(NaN)]).toEqual(["$874M", "$91.0k", "$62", "$1.50B", "$12.3M", "–", "–"]);
    expect([pct(0.0322), pct(0.25, 0), pct(0.000104), pct(0), pct(undefined)]).toEqual(["3.22%", "25%", "0.010%", "0.00%", "–"]);
    expect([signedPct(0.0322), signedPct(-0.0184), signedPct(0), signedPct(null)]).toEqual(["+3.22%", "−1.84%", "0.00%", "–"]);
    expect([level(1042.5), level(1000), level(null)]).toEqual(["1,042.50", "1,000.00", "–"]);
    expect([bps(2500), bps(1497), bps(1)]).toEqual(["25%", "14.97%", "0.01%"]);
    expect(short(MINT_A)).toBe("DezX…B263");
    expect([ago(100, 112), ago(100, 340), ago(100, 100 + 3 * 3600), ago(200, 100)]).toEqual(["12 s", "4 min", "3 h", "0 s"]);
  });
});

describe("the chart", () => {
  const points = [
    { time: 30, level: 1100, capLevel: 1050 },
    { time: 10, level: 1000, capLevel: 1000 },
    { time: 20, level: 900, capLevel: 1000 },
  ];

  it("draws both lines and the area between them inside the box", () => {
    const drawn = chart(points, 200, 100, 0)!;
    // Sorted by time; the lowest value on the bottom edge, the highest on top.
    expect(drawn.level).toBe("M0 50 L100 100 L200 0");
    expect(drawn.capLevel).toBe("M0 50 L100 50 L200 25");
    expect(drawn.gap).toBe("M0 50 L100 100 L200 0 L200 25 L100 50 L0 50 Z");
    expect([drawn.min, drawn.max]).toEqual([900, 1100]);
    // With padding nothing touches the edge.
    const padded = chart(points, 200, 100, 10)!;
    const numbers = padded.gap.match(/-?\d+(\.\d+)?/g)!.map(Number);
    expect(Math.min(...numbers)).toBeGreaterThanOrEqual(10);
    expect(Math.max(...numbers)).toBeLessThanOrEqual(190);
  });

  it("has nothing to draw without two usable points", () => {
    expect(chart([])).toBeNull();
    expect(chart(points.slice(0, 1))).toBeNull();
    expect(chart([points[0], { time: 5, level: NaN, capLevel: 1 }])).toBeNull();
    // A flat series is a line through the middle, not a division by zero.
    const flat = chart([{ time: 1, level: 5, capLevel: 5 }, { time: 2, level: 5, capLevel: 5 }], 100, 40, 0)!;
    expect(flat.level).toBe("M0 20 L100 20");
  });
});

describe("the embed", () => {
  const view = {
    name: "AI <agents> & \"friends\"",
    slug: "ai-agents-3",
    level: { level: 1042.5, capLevel: 1010 },
    history: [
      { time: 1, level: 1000, capLevel: 1000 },
      { time: 2, level: 1042.5, capLevel: 1010 },
    ],
  };

  it("is markup only: a chart, the level and the attribution", () => {
    const html = embedHtml(view, "https://depthmark.example");
    expect(html).not.toMatch(/<script|javascript:|onload=|onclick=/i);
    expect(html).toContain("<svg");
    expect(html).toContain("1,042.50");
    expect(html).toContain("+3.22%");
    expect(html).toContain("Data by CoinGecko API");
    expect(html).toContain("On-chain data provided by GeckoTerminal");
    expect(html).toContain('href="https://depthmark.example/i/ai-agents-3"');
    // A name is text, never markup.
    expect(html).not.toContain("<agents>");
    expect(html).toContain("AI &#60;agents&#62; &#38; &#34;friends&#34;");
  });

  it("says so when there is no level or no history yet", () => {
    const html = embedHtml({ ...view, level: null, history: [] }, "");
    expect(html).toContain("no level yet");
    expect(html).not.toContain("<svg");
    expect(html).toContain("Data by CoinGecko API");
    expect(html).toContain("On-chain data provided by GeckoTerminal");
  });

  it("finds the index id at the end of a slug", () => {
    expect([idOf("ai-agents-3"), idOf("3"), idOf("solana-meme-coins-12"), idOf("x2-7")]).toEqual([3, 3, 12, 7]);
    expect([idOf("ai-agents"), idOf(""), idOf("ai-agents-0"), idOf("3-agents"), idOf("ai3")]).toEqual([null, null, null, null, null]);
  });
});
