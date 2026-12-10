#!/usr/bin/env node
// Fetches every route of a running web app and checks what each must show.
// Exit code 1 if any check fails.
//
//   cargo run -p depthmarkd -- demo &                       # sample data on 127.0.0.1:8788/api
//   NEXT_PUBLIC_API_URL=http://127.0.0.1:8788 pnpm build:app
//   pnpm start:app -p 3100 &
//   node scripts/smoke-app.mjs --app http://127.0.0.1:3100 --api http://127.0.0.1:8788
//
// Every page that shows data must carry "Data by CoinGecko API" (linked to
// https://www.coingecko.com/en/api) and "On-chain data provided by
// GeckoTerminal" (linked to https://www.geckoterminal.com), and the embed
// must be markup only: no script at all.
const arg = (name, fallback) => {
  const i = process.argv.indexOf(`--${name}`);
  return i >= 0 ? process.argv[i + 1] : fallback;
};
const app = arg("app", "http://127.0.0.1:3100").replace(/\/$/, "");
const api = arg("api", "http://127.0.0.1:8788").replace(/\/$/, "");

const DATA_BY = '<a href="https://www.coingecko.com/en/api"';
const ONCHAIN_BY = '<a href="https://www.geckoterminal.com"';
let failed = 0;
const check = (name, pass, detail = "") => {
  console.log(`${pass ? "PASS" : "FAIL"}  ${name}${detail ? `  (${detail})` : ""}`);
  if (!pass) failed++;
};

const indices = await (await fetch(`${api}/api/indices`)).json();
const first = indices.indices?.[0];
check("the API serves an index", first?.slug, first?.slug);
const view = (await (await fetch(`${api}/api/index/${first.id}`)).json()).index;
const mint = view.snapshot.selection.constituents[0].mint;

const routes = [
  ["/", ["What a sector is worth", first.name]],
  [`/i/${first.slug}`, [first.name, "Constituents", "Sellable-weighted"]],
  [`/token/${mint}`, ["exit ratio"]],
  ["/create", ["Publish an index"]],
  ["/methodology", ["Sellable value"]],
  [`/embed/${first.id}`, [first.name, "<svg"]],
];
for (const [path, expected] of routes) {
  const response = await fetch(`${app}${path}`);
  const html = await response.text();
  check(`${path} answers 200`, response.status === 200, String(response.status));
  for (const text of expected) check(`${path} shows "${text.replace(/<.*/, "an svg")}"`, html.includes(text));
  check(`${path} credits the CoinGecko API, linked`, html.includes(DATA_BY) && html.includes("Data by CoinGecko API"));
  check(`${path} credits GeckoTerminal, linked`, html.includes(ONCHAIN_BY) && html.includes("On-chain data provided by GeckoTerminal"));
  if (path.startsWith("/embed/")) check(`${path} has no script`, !/<script/i.test(html));
}
const missing = await fetch(`${app}/embed/999999`);
check("an unknown embed is 404", missing.status === 404, String(missing.status));

console.log(failed ? `\n${failed} checks failed` : "\nall checks passed");
process.exit(failed ? 1 : 0);
