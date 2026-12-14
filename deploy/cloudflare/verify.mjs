// Checks a running Worker against what it is meant to serve:
//
//   node verify.mjs [origin] [--read-only]
//
// origin defaults to a local `wrangler dev` on port 8923. --read-only is for
// a deployment without the D1 database and the relayer's key: the relay
// must then say that publishing is closed, and everything else must hold.
import assert from "node:assert/strict";
import { chromium } from "playwright";

const args = process.argv.slice(2);
const readOnly = args.includes("--read-only");
const origin = (args.find((arg) => !arg.startsWith("--")) || "http://127.0.0.1:8923").replace(/\/$/, "");
const RPCS = ["https://api.devnet.solana.com", "https://devnet-as.magicblock.app"];
const BASE58 = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
const FORBIDDEN = /sample|invented|read-only|reserve estimate/i;
const now = () => Date.now() / 1000;

async function get(path, init) {
  const response = await fetch(origin + path, init);
  const text = await response.text();
  let body = null;
  try { body = JSON.parse(text); } catch {}
  return { status: response.status, headers: response.headers, body, text };
}

// Every index the service serves is on chain and its level is moving.
const list = await get("/api/indices");
assert.equal(list.status, 200, "/api/indices");
assert.equal(list.headers.get("cache-control"), "public, max-age=5");
const served = list.body.indices.filter((row) => row.served);
assert(served.length > 0, "the service serves no index");
const views = [];
for (const { id, name } of served) {
  const one = await get("/api/index/" + id);
  assert.equal(one.status, 200, `/api/index/${id}`);
  const { index } = one.body;
  assert.equal(index.id, id);
  assert(Array.isArray(index.weights) && index.weights.length > 0, `index ${id}: no on-chain weights`);
  for (const weight of index.weights) {
    assert.match(weight.mint, BASE58, `index ${id}: weight without a mint`);
    assert(Number.isInteger(weight.wSellBps) && Number.isInteger(weight.wCapBps), `index ${id}: weight without basis points`);
  }
  assert.match(index.accounts?.spec ?? "", BASE58, `index ${id}: no IndexSpec address`);
  assert(index.level && Number.isFinite(index.level.level) && index.level.level > 0, `index ${id}: no level`);
  const age = now() - index.level.updatedAt;
  assert(age <= 120 && age >= -60, `index ${id}: level updated ${Math.round(age)} s ago`);
  const history = await get(`/api/index/${id}/history`);
  assert.equal(history.status, 200, `/api/index/${id}/history`);
  views.push(index);
  console.log("PASS", `index ${id} (${name}):`, index.weights.length, "weights on", index.accounts.spec + ",", "level", index.level.level, "updated", Math.round(age), "s ago");
}

const categories = await get("/api/categories");
assert.equal(categories.status, 200, "/api/categories");
assert.equal(categories.headers.get("cache-control"), "public, max-age=3600");
const token = await get("/api/token/" + views[0].weights[0].mint);
assert([200, 404].includes(token.status), "/api/token answered " + token.status);

// What the Worker no longer serves or never did.
assert.equal((await get("/embed/" + served[0].id)).status, 404);
assert.equal((await get("/worker.mjs")).status, 404);
assert.equal((await get("/api/index/" + served[0].id + "/week")).status, 404);
assert.equal((await get("/api/indices", { method: "POST" })).status, 405);
assert.equal((await get("/api/preview", { method: "POST", headers: { "content-type": "text/plain" }, body: "{}" })).status, readOnly ? 503 : 415);

// The sponsor.
const sponsor = await get("/api/relay");
if (readOnly) {
  assert.equal(sponsor.status, 503, "GET /api/relay on a read-only deployment");
  assert(typeof sponsor.body?.error === "string" && sponsor.body.error.length > 0);
  const refused = await get("/api/relay", { method: "POST", headers: { "content-type": "application/json" }, body: "{}" });
  assert.equal(refused.status, 503, "POST /api/relay on a read-only deployment");
  assert(typeof refused.body?.error === "string" && refused.body.error.length > 0);
  console.log("PASS read-only: the relay answers 503,", JSON.stringify(sponsor.body.error));
} else {
  assert.equal(sponsor.status, 200, "GET /api/relay: " + (sponsor.body?.error ?? sponsor.status));
  assert.match(sponsor.body.relayer, BASE58, "GET /api/relay: no relayer address");
  assert(Number.isSafeInteger(sponsor.body.lamports) && sponsor.body.lamports >= 0);
  assert(Number.isInteger(sponsor.body.remainingToday) && sponsor.body.remainingToday >= 0);
  assert(Number.isInteger(sponsor.body.perWallet) && sponsor.body.perWallet > 0);
  assert.equal(sponsor.body.perPublishLamports, 11_758_480);
  console.log("PASS relay:", sponsor.body.relayer, "holds", sponsor.body.lamports, "lamports,", sponsor.body.remainingToday, "publishes left today");
}

// Speed Brain can decline speculative requests for pages marked no-store.
const refusedPrefetch = (r) => r.status() === 503 && r.headers()["cf-speculation-refused"] !== undefined && r.request().headers()["sec-purpose"] === "prefetch";
const first = views[0];
const pages = ["/", "/create", "/methodology", "/i/" + first.id, `/token/${first.weights[0].mint}?index=${first.id}`];
const browser = await chromium.launch({ channel: "chrome" });
try {
  for (const path of pages) {
    const shell = await get(path);
    assert.equal(shell.status, 200, path);
    assert(shell.text.includes("Data by CoinGecko API"), path + ": the shell has no attribution");
    const policy = shell.headers.get("content-security-policy") ?? "";
    assert.match(policy, /frame-ancestors 'none'/, path);
    assert.match(policy, /connect-src 'self' https:\/\/api\.devnet\.solana\.com https:\/\/devnet-as\.magicblock\.app;/, path);
    assert.doesNotMatch(policy, /privy/i, path);
    assert.equal((await get(path, { headers: { RSC: "1" } })).headers.get("content-type").split(";")[0], "text/x-component", path);

    const page = await browser.newPage();
    const errors = [];
    page.setDefaultTimeout(60_000);
    page.on("pageerror", (error) => errors.push(error.message));
    // The site's own failures only: a public RPC may throttle a poll.
    page.on("response", (r) => { if (r.status() >= 400 && new URL(r.url()).origin === origin && !refusedPrefetch(r)) errors.push(r.status() + " " + r.url()); });
    page.on("request", (r) => { if (/^https?:/.test(r.url()) && ![origin, ...RPCS].includes(new URL(r.url()).origin)) errors.push("request to " + r.url()); });
    await page.goto(origin + path, { waitUntil: "networkidle" });
    await page.getByText("Data by CoinGecko API").first().waitFor();
    const text = await page.locator("body").innerText();
    const found = FORBIDDEN.exec(text);
    assert(!found, `${path}: the page says "${found?.[0]}"`);
    assert.deepEqual(errors, [], path);
    await page.close();
    console.log("PASS page", path);
  }
} finally {
  await browser.close();
}
