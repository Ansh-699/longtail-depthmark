// Checks a running Worker against what it is meant to serve:
//
//   node verify.mjs [origin] [--read-only]
//
// origin defaults to a local `wrangler dev` on port 8923. --read-only is for
// a deployment without the relayer's key: the relay must then say that
// publishing is closed, and everything else must hold. Previews may be open
// or closed in either mode; a closed preview must say so.
import assert from "node:assert/strict";
import { chromium } from "playwright";

const args = process.argv.slice(2);
const readOnly = args.includes("--read-only");
const origin = (args.find((arg) => !arg.startsWith("--")) || "http://127.0.0.1:8923").replace(/\/$/, "");
const RPCS = ["https://api.devnet.solana.com", "https://devnet-as.magicblock.app"];
const BASE58 = /^[1-9A-HJ-NP-Za-km-z]{32,44}$/;
const FORBIDDEN = /sample|invented|read-only|reserve estimate/i;
const now = () => Date.now() / 1000;

/** One read from Solana devnet, where the IndexSpecs live. */
async function solana(method, params) {
  const response = await fetch(RPCS[0], { method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }) });
  const answer = await response.json();
  assert(answer.result !== undefined && answer.result !== null, `${method}: ${answer.error?.message ?? "no result"}`);
  return answer.result;
}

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
// A preview that is not JSON: refused for that when previews are open, and nothing is measured or counted.
const probe = await get("/api/preview", { method: "POST", headers: { "content-type": "text/plain" }, body: "{}" });
if (probe.status === 503) assert.equal(probe.body?.error, "Previews are not open yet.", "POST /api/preview");
else assert.equal(probe.status, 415, "POST /api/preview: " + (probe.body?.error ?? probe.status));
console.log("PASS previews are", probe.status === 503 ? "closed, and say so" : "open");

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
  // What a publish takes: the rent this cluster charges for an IndexSpec as large as one that exists, and two signatures.
  const { value: account } = await solana("getAccountInfo", [views[0].accounts.spec, { commitment: "confirmed", encoding: "base64", dataSlice: { offset: 0, length: 0 } }]);
  assert(account && Number.isInteger(account.space) && account.space > 0, "the IndexSpec of index " + views[0].id + " is not on Solana devnet");
  const rent = await solana("getMinimumBalanceForRentExemption", [account.space, { commitment: "confirmed" }]);
  assert.equal(sponsor.body.perPublishLamports, rent + 10_000, `GET /api/relay: perPublishLamports is not the rent of ${account.space} bytes plus two signatures`);
  // The service's places for visitors' indices, which /create prints before any wallet is asked to sign.
  const { visitorPlaces: places, visitorPlacesFree: free } = sponsor.body;
  assert(Number.isInteger(places) && Number.isInteger(free) && free >= 0 && free <= places, "GET /api/relay: no count of the visitor places (" + places + ", " + free + ")");
  console.log("PASS relay:", sponsor.body.relayer, "holds", sponsor.body.lamports, "lamports,", sponsor.body.remainingToday, "publishes left today,", sponsor.body.perPublishLamports, "lamports each;", free, "of", places, "visitor places free");
}
// The next measurement a page announces is the service's own plan, where it names one.
const planned = served.some((row) => typeof row.nextDepthAt === "number" && row.nextDepthAt > now() + 60);

// Speed Brain can decline speculative requests for pages marked no-store.
const refusedPrefetch = (r) => r.status() === 503 && r.headers()["cf-speculation-refused"] !== undefined && r.request().headers()["sec-purpose"] === "prefetch";
const first = views[0];
const pages = ["/", "/create", "/methodology", "/docs", "/i/" + first.id, `/token/${first.weights[0].mint}?index=${first.id}`];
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
    // No page works out a next pass from an interval it assumes.
    assert.doesNotMatch(text, /next pass/i, path);
    if (path === "/") assert.equal(/next measurement planned \S+/.test(text), planned, "/: the next measurement on the page and the service's plan disagree");
    if (path === "/create" && !readOnly) assert.match(text, /visitor places? (is|are) (free|taken)/, "/create does not say whether a visitor place is free");
    assert.deepEqual(errors, [], path);
    await page.close();
    console.log("PASS page", path);
  }
} finally {
  await browser.close();
}
