import { expect, it } from "vitest";

import { findCategory, matchCategories, parseCategories, unknownCategories } from "./categories";

const list = [
  { id: "ai-agents", name: "AI Agents" },
  { id: "artificial-intelligence", name: "Artificial Intelligence (AI)" },
  { id: "solana-meme-coins", name: "Solana Meme" },
  { id: "depin", name: "DePIN" },
  { id: "pain", name: "Pain" },
];

it("reads the category list and nothing else", () => {
  expect(parseCategories(list)).toEqual(list);
  expect(parseCategories({ categories: list })).toEqual(list);
  expect(parseCategories([{ id: "depin", name: "DePIN" }, { id: 3 }, null, { id: "", name: "x" }])).toEqual([{ id: "depin", name: "DePIN" }]);
  for (const body of [null, {}, [], { error: "down" }, "depin", [{ category_id: "depin", name: "DePIN" }]]) expect(parseCategories(body)).toBeNull();
});

it("accepts typed text only when it names a category", () => {
  expect(findCategory(list, " DePIN ")?.id).toBe("depin");
  expect(findCategory(list, "solana meme")?.id).toBe("solana-meme-coins");
  expect(findCategory(list, "AI-AGENTS")?.id).toBe("ai-agents");
  for (const text of ["", "  ", "solana-defi", "ai", "depin2"]) expect(findCategory(list, text)).toBeNull();
});

it("searches names and ids, leaves out what is chosen, and puts prefixes first", () => {
  expect(matchCategories(list, "ai", []).map((c) => c.id)).toEqual(["ai-agents", "artificial-intelligence", "pain"]);
  expect(matchCategories(list, "ai", ["ai-agents"]).map((c) => c.id)).toEqual(["artificial-intelligence", "pain"]);
  expect(matchCategories(list, "meme-coins", []).map((c) => c.id)).toEqual(["solana-meme-coins"]);
  expect(matchCategories(list, "a", [], 2)).toHaveLength(2);
  expect(matchCategories(list, " ", [])).toEqual([]);
  expect(matchCategories(list, "solana-defi", [])).toEqual([]);
});

it("names the chosen ids that are not categories", () => {
  expect(unknownCategories(list, ["depin", "solana-defi", " ai-agents ", ""])).toEqual(["solana-defi"]);
});
