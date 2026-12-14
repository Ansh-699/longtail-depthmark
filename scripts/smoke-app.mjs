#!/usr/bin/env node
// Fetches every route of a running web app and checks what each must show.
// Exit code 1 if any check fails.
//
//   cargo run -p depthmarkd -- demo &                       # sample data on 127.0.0.1:8788/api
//   NEXT_PUBLIC_DEMO=1 NEXT_PUBLIC_API_URL=http://127.0.0.1:8788 pnpm build:app
//   pnpm start:app -p 3100 &
//   node scripts/smoke-app.mjs --demo --app http://127.0.0.1:3100 --api http://127.0.0.1:8788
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
const demo = process.argv.includes("--demo");

// What the token page prints for each way a pool's depth was found (app/lib/analysis.ts, `methodLabel`).
const methodLabel = ({ method, trades }) =>
  method === "composition" ? "Constant-product formula"
  : method === "walked" ? "Walked on chain (ticks/bins)"
  : method === "measured" ? `Measured from ${trades} trades`
  : method === "bounded" ? `Measured from ${trades} trades, capped at the quote-side bound`
  : method.replace(/^not counted:\s*/, "Not counted: ");
const methods = [...new Set(view.snapshot.tokens.find((token) => token.mint === mint).pools.map(methodLabel))];
check("the first constituent has measured pools", methods.length > 0, methods.join("; "));

const routes = [
  ["/", ["What a sector is worth", first.name, 'aria-label="Select a sector by sellable share"', "Sellable share of market cap"]],
  [`/i/${first.slug}`, [first.name, "Sellable-weighted",
    ...(demo ? ["Constituents", "Sample closing level", "Sample rule. No index was published on Solana."]
      : ["Weights on Solana devnet", "Computed on chain in a MagicBlock rollup", "Not the on-chain level history", "Tokens are mainnet tokens"])]],
  // The card names its figure an estimate where it stands, not only in the sentence above it.
  [`/token/${mint}`, ["Estimated exit ratio", "Pool measurements", ...methods, ...(demo ? [] : ["Solana mainnet mint", "(estimate)"])]],
  ["/create", [demo ? "Preview an index" : "Selection rule"]],
  // The cap's redistribution rule, when weights change, and that a price's freshness limit is the index's own.
  ["/methodology", ["Sellable value", "Constant-product formula", "Walked on chain", "Measured from trades",
    "16 of 20 tokens", "posted to a MagicBlock rollup once a minute", "It is not the on-chain level history",
    "is held at the cap", "in proportion to their own values", "if weights were set now", "set once a week", "a limit each index carries in its state"]],
  [`/embed/${first.id}`, [first.name, "<svg"]],
];
// The estimator mode and the drawn terrain are gone, and each build says which data it shows.
const absent = ["Market data", "Reserve estimate", "Read-only", "<canvas", ...(demo ? [] : ["Sample data", "Invented prices"])];
const footer = demo ? "Invented prices and pools. Signing is disabled." : "Levels computed on MagicBlock devnet. Depth figures are estimates";
for (const [path, expected] of routes) {
  const response = await fetch(`${app}${path}`);
  const html = await response.text();
  check(`${path} answers 200`, response.status === 200, String(response.status));
  for (const text of expected) check(`${path} shows "${text.replace(/^<.*/, "an svg")}"`, html.includes(text));
  for (const text of absent) check(`${path} has no "${text}"`, !html.includes(text));
  if (!path.startsWith("/embed/")) {
    check(`${path} says which data it shows`, html.includes(footer) && html.includes("Sample data") === demo);
    // Only a build with a relayer can publish: the sample build never offers to create an index.
    const creates = html.includes("Create index");
    check(`${path} names what /create does`, demo ? html.includes("Preview a rule") && !creates : html.includes("Preview a rule") !== creates);
    // /create publishes exactly where the header offers to create an index.
    if (path === "/create") check("/create is titled for what this build can do", html.includes("Publish an index") === creates && html.includes("Preview an index") !== creates);
    // Its first line says what the page is for in this build: comparing sample rules, publishing in three steps, or previewing only.
    if (path === "/create") check("/create opens with what the page is for", html.includes(demo ? "Pin a set of weights, then change the rule" : creates ? "Publish your own index on Solana devnet in three steps" : "This deployment does not publish"));
  }
  check(`${path} credits the CoinGecko API, linked`, html.includes(DATA_BY) && html.includes("Data by CoinGecko API"));
  check(`${path} credits GeckoTerminal, linked`, html.includes(ONCHAIN_BY) && html.includes("On-chain data provided by GeckoTerminal"));
  if (path.startsWith("/embed/")) check(`${path} has no script`, !/<script/i.test(html));
}
const missing = await fetch(`${app}/embed/999999`);
check("an unknown embed is 404", missing.status === 404, String(missing.status));
if (demo) {
  check("three sample sectors with independent measurements", indices.indices.length === 3 &&
    new Set(indices.indices.map(row => row.sellableShare)).size === 3);
  for (const row of indices.indices.slice(1)) {
    const detail = (await (await fetch(`${api}/api/index/${row.id}`)).json()).index;
    const html = await (await fetch(`${app}/i/${row.slug}`)).text();
    check(`${row.name} has its own table and backtest`, html.includes(row.name) &&
      detail.history.length === 30 && detail.history[29].level === row.level && detail.snapshot.selection.constituents.length === row.constituents);
    const embed = await (await fetch(`${app}/embed/${row.id}`)).text();
    check(`${row.name} has a script-free embed`, embed.includes(row.name) && embed.includes("<svg") && !/<script/i.test(embed));
  }
  const rule = JSON.parse(view.rule);
  rule.select.top = 5;
  const response = await fetch(`${app}/api/preview`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ rule }),
  });
  const preview = await response.json();
  check("same-origin fixture preview selects five constituents", response.ok && preview.snapshot.selection.constituents.length === 5);
  check("preview has a 30-day backtest", preview.history.length === 30);
}

console.log(failed ? `\n${failed} checks failed` : "\nall checks passed");
process.exit(failed ? 1 : 0);
