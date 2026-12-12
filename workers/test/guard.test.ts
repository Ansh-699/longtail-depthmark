import { describe, expect, it, vi } from "vitest";
import { writeNotes, type Env } from "../src/index.js";

import { factNumbers, numbersIn, unsupportedNumbers } from "../src/guard.js";
import { checkNote, parseNote, prompt, writeNote, MAX_BODY, MAX_HEADLINE, type NoteModel } from "../src/notes.js";

// The shape `GET /v1/index/{id}/week` answers with.
const facts = {
  index: "AI agents",
  id: 3,
  status: "active",
  level: 1042.5,
  capWeightedLevel: 1010,
  gapPct: 3.22,
  change7dPct: -1.84,
  capWeightedChange7dPct: null,
  constituents: 7,
  sellableUsd: 91028,
  marketCapUsd: 874000000,
  sellableSharePct: 0.0104,
  activeSharePct: 18.9,
  impactPct: 2,
  largestWeightGaps: [{ symbol: "CCC", sellableWeightPct: 14.97, capWeightPct: 25, exitRatioPct: 0.0075, sellableUsd: 9045 }],
  leftOut: [{ symbol: "DDD", reason: "below_sellable_min" }],
  source: "Data by CoinGecko API. On-chain data provided by GeckoTerminal.",
};

describe("the number guard", () => {
  it("reads numbers the way a note writes them", () => {
    const values = (text: string) => numbersIn(text).map(([, value]) => value);
    expect(values("The index closed at 1,042.5, 3.22% above its twin.")).toEqual([1042.5, 3.22]);
    expect(values("$874M of market cap, $91,028 sellable at 2% impact")).toEqual([874e6, 91028, 2]);
    expect(values("fell -1.84% (−1.84%) over 7 days")).toEqual([1.84, 1.84, 7]);
    expect(values("1.5k, 2K, 3b and 4 B")).toEqual([1500, 2000, 3e9, 4e9]);
    // A letter after the digits is a word, not a scale; a token name is not a number.
    expect(values("5 members, 3 buyers, token X2Y and v1")).toEqual([5, 3]);
    expect(values("no figures here")).toEqual([]);
    expect(numbersIn("up 25%")[0][0]).toBe("25%");
  });

  it("collects every number in the facts, wherever it is", () => {
    const known = factNumbers(facts);
    for (const value of [3, 1042.5, 1010, 3.22, 1.84, 7, 91028, 874e6, 0.0104, 18.9, 2, 14.97, 25, 0.0075, 9045]) expect(known, String(value)).toContain(value);
    expect(factNumbers({ week: "2026-12-07", nested: [{ deep: [42] }], nothing: null, flag: true })).toEqual([2026, 12, 7, 42]);
  });

  it("passes a note that only repeats the facts", () => {
    const note = "AI agents closed at 1,042.5, 3.22% above its cap-weighted twin at 1010. $91,028 of its $874M market cap could be sold at 2% impact. CCC holds 25% by market cap and 14.97% by sellable value.";
    expect(unsupportedNumbers(note, facts)).toEqual([]);
  });

  it("names every number that is not in the facts", () => {
    // Rounded, recomputed, invented.
    expect(unsupportedNumbers("closed at 1,043", facts)).toEqual(["1,043"]);
    expect(unsupportedNumbers("the gap is 32.5 points", facts)).toEqual(["32.5"]);
    expect(unsupportedNumbers("up 12% this week, with 9 constituents", facts)).toEqual(["12%", "9"]);
    expect(unsupportedNumbers("roughly $0.9B of market cap", facts)).toEqual(["$0.9B"]);
    // The right digits at the wrong scale are a different number.
    expect(unsupportedNumbers("$874k of market cap", facts)).toEqual(["$874k"]);
    expect(unsupportedNumbers("$874 of market cap", facts)).toEqual(["$874"]);
    // A null fact gives the model nothing to cite.
    expect(unsupportedNumbers("the twin moved 0.5%", facts)).toEqual(["0.5%"]);
    expect(unsupportedNumbers("anything 1", {})).toEqual(["1"]);
  });

  it("names a number written with a sign the facts do not have", () => {
    // change7dPct is -1.84; gapPct is 3.22.
    expect(unsupportedNumbers("up +1.84% this week", facts)).toEqual(["+1.84%"]);
    expect(unsupportedNumbers("a gap of -3.22% to its twin", facts)).toEqual(["-3.22%"]);
    expect(unsupportedNumbers("−$874M", facts)).toEqual(["−$874M"]);
    // The facts' own signs pass, and so does a sign left to the words.
    expect(unsupportedNumbers("down -1.84% (−1.84%), +3.22% against its twin; it fell 1.84%", facts)).toEqual([]);
    expect(unsupportedNumbers("−1.84% in the week of 2026-12-07", { change: "-1.84%", week: "2026-12-07" })).toEqual([]);
  });
});

describe("the weekly note", () => {
  it("checks Claude output for 50 indices, rejects bad facts and respects the original measurement time", async () => {
    const now = Math.floor(Date.now() / 1000);
    const indices = Array.from({ length: 52 }, (_, i) => ({ id: i + 1, status: "active" }));
    const saved = new Map<string, number>();
    const removed: string[] = [];
    const env = {
      ANTHROPIC_API_KEY: "mock", DEPTHMARK_API_URL: "https://service.invalid",
      NOTES: {
        put: async (key: string, _text: string, options: { expirationTtl: number }) => saved.set(key, options.expirationTtl),
        delete: async (key: string) => removed.push(key),
      },
    } as unknown as Env;
    let asked = 0;
    vi.stubGlobal("fetch", async (url: string, options: RequestInit) => {
      if (url.endsWith("/indices")) return Response.json({ indices });
      if (url.endsWith("/week")) {
        const id = Number(url.split("/").at(-2));
        if (id === 51) return new Response(null, { status: 503 });
        return Response.json({ ...facts, id, asOf: now - (id === 52 ? 86_400 : 3_600), level: 1000 + id });
      }
      expect(url).toBe("https://api.anthropic.com/v1/messages");
      const request = JSON.parse(String(options.body));
      expect(request.output_config.format.type).toBe("json_schema");
      const { level } = JSON.parse(request.messages[0].content);
      asked++;
      const text = JSON.stringify({ headline: "Weekly close", body: `The index closed at ${level}.`, figures: [] });
      return Response.json({ content: [{ type: "text", text }] });
    });
    try {
      expect(await writeNotes(env)).toEqual({ written: 50, rejected: 2 });
      expect(asked).toBe(50);
      expect(saved.size).toBe(50);
      expect(Math.max(...saved.values())).toBeLessThanOrEqual(86_400 - 3_600);
      expect(removed).toEqual(["note:51", "note:52"]);
    } finally {
      vi.unstubAllGlobals();
    }
  });
  const good = JSON.stringify({
    headline: "AI agents: 3.22% above its twin",
    body: "The index closed at 1042.5 against 1010 for the cap-weighted version. Of $874M in market cap, $91,028 could be sold at 2% impact.",
    figures: ["18.9% active share", "7 constituents"],
  });

  it("accepts a well-formed note whose numbers are all facts", () => {
    const result = checkNote(good, facts);
    expect(result).toHaveProperty("note.headline", "AI agents: 3.22% above its twin");
    // A code fence around the JSON is tolerated.
    expect(checkNote("```json\n" + good + "\n```", facts)).toHaveProperty("note");
  });

  it("rejects a note with an invented number, wherever it hides", () => {
    const edit = (change: (note: { headline: string; body: string; figures: string[] }) => void) => {
      const note = JSON.parse(good);
      change(note);
      return checkNote(JSON.stringify(note), facts);
    };
    expect(edit((n) => (n.headline = "AI agents: 4% above its twin"))).toEqual({ rejected: "numbers that are not in the facts", unsupported: ["4%"] });
    expect(edit((n) => (n.body += " That is 32.5 points."))).toMatchObject({ unsupported: ["32.5"] });
    expect(edit((n) => n.figures.push("up 11% in a month"))).toMatchObject({ unsupported: ["11%"] });
  });

  it("rejects anything that is not the note's shape", () => {
    expect(parseNote("Sure! Here is your note.")).toEqual({ error: "not JSON" });
    expect(parseNote("[]")).toEqual({ error: "not an object" });
    expect(parseNote(JSON.stringify({ headline: "h", body: "b" }))).toHaveProperty("error");
    expect(parseNote(JSON.stringify({ headline: "", body: "b", figures: [] }))).toHaveProperty("error");
    expect(parseNote(JSON.stringify({ headline: "h".repeat(MAX_HEADLINE + 1), body: "b", figures: [] }))).toHaveProperty("error");
    expect(parseNote(JSON.stringify({ headline: "h", body: "b".repeat(MAX_BODY + 1), figures: [] }))).toHaveProperty("error");
    expect(parseNote(JSON.stringify({ headline: "h", body: "b", figures: ["1", "2", "3", "4", "5"] }))).toHaveProperty("error");
    expect(parseNote(JSON.stringify({ headline: "h", body: "b", figures: [7] }))).toHaveProperty("error");
    expect(parseNote(JSON.stringify({ headline: "h", body: "b", figures: [], advice: "buy" }))).toEqual({ error: "unexpected keys: advice" });
    expect(parseNote(JSON.stringify({ headline: " h ", body: " b ", figures: [" f "] }))).toEqual({ note: { headline: "h", body: "b", figures: ["f"] } });
  });

  it("asks the model again once, then gives up without a note", async () => {
    const answers = (list: (string | Error)[]): NoteModel & { asked: number } => {
      const model = (async () => {
        const next = list[model.asked++];
        if (next instanceof Error) throw next;
        return next;
      }) as unknown as NoteModel & { asked: number };
      model.asked = 0;
      return model;
    };
    const wrong = good.replace("3.22%", "3.5%");

    const first = answers([good]);
    expect(await writeNote(facts, first)).toHaveProperty("note");
    expect(first.asked).toBe(1);

    const second = answers([wrong, good]);
    expect(await writeNote(facts, second)).toHaveProperty("note");
    expect(second.asked).toBe(2);

    const never = answers([wrong, "not json", good]);
    expect(await writeNote(facts, never)).toEqual({ rejected: "not JSON" });
    expect(never.asked).toBe(2);

    const down = answers([new Error("model unavailable"), new Error("model unavailable")]);
    expect(await writeNote(facts, down)).toEqual({ rejected: "the model failed: model unavailable" });
  });

  it("gives the model the facts and nothing else", () => {
    const { system, user } = prompt(facts);
    expect(JSON.parse(user)).toEqual(facts);
    expect(system).toContain("Every number you write must appear in that JSON");
  });
});
