/**
 * The attribution CoinGecko's API terms ask for, wherever its data is
 * shown: this fails when the layout, a chart, a page that loads data, or
 * the embed lacks it.
 */
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join } from "node:path";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";

import { Attribution, COINGECKO_API_URL, DATA_BY, GECKOTERMINAL_URL, ONCHAIN_BY } from "../components/attribution";
import { embedHtml } from "./embed";

const APP = join(import.meta.dirname, "..");
const files = (dir: string): string[] =>
  readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? files(path) : [path];
  });
const source = (path: string) => readFileSync(path, "utf8");

describe("attribution", () => {
  it("links both sources", () => {
    const html = renderToStaticMarkup(createElement(Attribution));
    expect(html).toContain(`<a href="${COINGECKO_API_URL}">${DATA_BY}</a>`);
    expect(html).toContain(`<a href="${GECKOTERMINAL_URL}">${ONCHAIN_BY}</a>`);
    expect(COINGECKO_API_URL).toBe("https://www.coingecko.com/en/api");
    expect(GECKOTERMINAL_URL).toBe("https://www.geckoterminal.com");
    expect([DATA_BY, ONCHAIN_BY]).toEqual(["Data by CoinGecko API", "On-chain data provided by GeckoTerminal"]);
  });

  it("is on every page, through the layout, and on the chart", () => {
    expect(source(join(APP, "layout.tsx"))).toContain("<Attribution />");
    expect(source(join(APP, "components/index-chart.tsx"))).toContain("<Attribution />");
  });

  it("is on every page and card that loads data", () => {
    // A page that loads from the read API shows CoinGecko-derived figures.
    const loaders = /from "(\.\.\/)*(\.\/)?lib\/api"/;
    const pages = files(APP).filter((path) => /\.tsx$/.test(path) && loaders.test(source(path)) && !/import type \{[^}]*\} from "(\.\.\/)*(\.\/)?lib\/api"/.test(source(path)));
    expect(pages.length).toBeGreaterThanOrEqual(4);
    for (const page of pages) expect(source(page), page).toContain("<Attribution />");
  });

  it("is in the embed, which has no script", () => {
    const html = embedHtml({ name: "AI <agents>", slug: "ai-agents-1", level: { level: 1042.5, capLevel: 1010 }, history: [] }, "https://depthmark.example");
    expect(html).toContain(`<a href="${COINGECKO_API_URL}" target="_top">${DATA_BY}</a>`);
    expect(html).toContain(`<a href="${GECKOTERMINAL_URL}" target="_top">${ONCHAIN_BY}</a>`);
    expect(html).not.toMatch(/<script/i);
    expect(html).toContain("AI &#60;agents&#62;");
  });

  it("has no estimator mode, no drawn terrain and no creator limit", () => {
    // Spelled in pieces so that a search of app/ for these words finds only an offender.
    // The registry stores a per-creator maximum that the program does not enforce: never a limit on the site.
    const terrain = ["sur", "face"].join("");
    const banned = [["MARKET", "DATA"].join("_"), ["Reserve", "estimate"].join(" "), ["Read", "only"].join("-"), ["max", "PerCreator"].join(""), ["max", "per", "creator"].join("_"), terrain];
    for (const path of files(APP).filter((path) => /\.(tsx?|css)$/.test(path))) {
      for (const word of banned) expect(source(path).includes(word), `${path} has "${word}"`).toBe(false);
    }
    expect(files(APP).filter((path) => path.includes(terrain) || path.endsWith("market.tsx"))).toEqual([]);
  });
});
