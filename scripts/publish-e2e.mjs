// Run with publish-e2e.sh. A local issuer replaces only Privy's login dialog.
import assert from "node:assert/strict";
import { generateKeyPairSync, randomBytes, sign } from "node:crypto";
import { spawn, execFileSync } from "node:child_process";
import { readFileSync, writeFileSync } from "node:fs";
import { setTimeout as sleep } from "node:timers/promises";
import { chromium } from "playwright";
import { accountBytes, rpcFor } from "rollup-kit-web/scripts";
import * as dm from "../clients/depthmark/dist/index.js";

const [cwd, daemon, wrangler] = process.argv.slice(2);
const { DEPTHMARK_PROGRAM_ID: program, NEXT_PUBLIC_SITE_URL: site, NEXT_PUBLIC_API_URL: api, NEXT_PUBLIC_RELAYER: relayer } = process.env;
const l1 = "http://127.0.0.1:8899", er = "http://127.0.0.1:7799";
assert.equal(site, "http://127.0.0.1:18173");
assert.equal(api, "http://127.0.0.1:18172");
assert.equal(process.env.NEXT_PUBLIC_L1_RPC_URL, l1);
assert.equal(process.env.NEXT_PUBLIC_ER_RPC_URL, er);
assert(!process.env.L1_SEND_URL);
const validator = "mAGicPQYBMvcYveUZA5F5UNNwyHvfYh5xkLS2Fr1mev";
assert.equal((await rpcFor(er).getIdentity().send()).identity, validator);
const children = [];
function cleanup() {
  for (const child of children.splice(0).reverse()) if (child.pid) {
    try { process.kill(-child.pid, "SIGTERM"); } catch (e) { if (e.code !== "ESRCH") throw e; }
  }
}
process.on("exit", cleanup);
for (const signal of ["SIGTERM", "SIGINT"]) process.on(signal, () => process.exit(1));
function run(cmd, args, env = {}) {
  const child = spawn(cmd, args, { cwd, env: { ...process.env, ...env }, stdio: "inherit", detached: true });
  children.push(child);
}
async function ready(url) {
  for (let i = 0; i < 90; i++) {
    if (children.some(child => child.exitCode !== null)) throw new Error("Service exited during startup");
    if (await fetch(url).then(r => r.ok, () => false)) return;
    await sleep(500);
  }
  throw new Error("Unavailable " + url);
}
const read = path => readFileSync(cwd + "/" + path, "utf8").trim();
const {publicKey, privateKey} = generateKeyPairSync("ec", { namedCurve: "P-256" });
const encode = obj => Buffer.from(JSON.stringify(obj)).toString("base64url");
const app = "local-only";
const message = encode({alg:"ES256"}) + "." + encode({sub:"creator", iss:"privy.io", aud:app, exp:Math.floor(Date.now()/1000)+900});
const token = message + "." + sign("sha256", Buffer.from(message), {key:privateKey, dsaEncoding:"ieee-p1363"}).toString("base64url");
const service = randomBytes(32).toString("hex");
const bind = "127.0.0.1:18171";
writeFileSync(cwd + "/local.json", JSON.stringify({
  name: "depthmark-e2e", main:"workers/src/index.ts", compatibility_date:"2026-09-22", compatibility_flags:["nodejs_compat"],
  d1_databases:[{binding:"DB",database_id:"local",database_name:"depthmark"}],
  kv_namespaces:[{binding:"NOTES",id:"local"}],
  vars:{DEPTHMARK_PROGRAM_ID:program, L1_RPC_URL:l1, DEPTHMARK_API_URL:"http://" + bind, PRIVY_APP_ID:app,
    PRIVY_VERIFICATION_KEY:publicKey.export({type:"spki",format:"pem"}), RELAYER_KEYPAIR_JSON:read("relayer.json"), SERVICE_TOKEN:service}
}), {mode:0o600});
for (const user of [cwd + "/admin.json", relayer]) execFileSync("solana", ["airdrop","3",user,"-u",l1]);
execFileSync("node", ["scripts/init.mjs", "--l1",l1, "--er",er, "--keypair",cwd+"/admin.json","--validator",validator,"--send"], {stdio:"inherit"});
execFileSync(wrangler, ["d1","execute","depthmark","--local","--config","local.json","--file","workers/migrations/0001_init.sql"], {cwd,stdio:"inherit"});
let browser;
try {
  run(daemon, ["run"], {REPORTER_KEYPAIR_JSON:read("admin.json"), SERVICE_TOKEN:service, COINGECKO_API_KEY:read("key"),
    L1_RPC_URL:l1, ER_RPC_URL:er, HTTP_BIND:bind, PRICE_EVERY_S:"35"});
  await ready("http://" + bind + "/status");
  run(wrangler, ["dev","--local","--config","local.json","--port","18172","--log-level","error"]);
  await ready(api + "/api/indices");
  run("node_modules/.bin/next", ["start","--hostname","127.0.0.1","--port","18173"]);
  await ready(site + "/create");
  browser = await chromium.launch({channel:"chrome"});
  const page = await browser.newPage();
  await page.exposeFunction("localIdentity", () => token);
  page.on("pageerror", e => console.error(e.message));
  assert.equal((await fetch(site + "/api/relay", {method:"POST"})).status, 401);
  await page.goto(site + "/create");
  await page.getByPlaceholder("AI agents").fill("Solana market");
  await page.getByLabel("solana-meme-coins").check();
  await page.getByLabel("artificial-intelligence").uncheck();
  console.time("Live preview");
  const response = page.waitForResponse(site + "/api/preview", {timeout:240_000});
  await page.getByRole("button",{name:"Preview rule"}).click();
  const preview = await response;
  console.timeEnd("Live preview");
  if (!preview.ok()) throw new Error("Preview HTTP " + preview.status());
  const {canonicalRule, snapshot} = await preview.json();
  assert(snapshot.selection.active, "Insufficient eligible liquidity for a real index");
  console.log("Live preview passed for",snapshot.selection.constituents.length,"constituents");
  const posted = page.waitForResponse(site + "/api/relay");
  await page.getByRole("button",{name:"Publish",exact:true}).click();
  const result = await posted;
  const {signature, spec, error} = await result.json();
  assert(result.ok() && signature, error);
  await page.getByText("Confirmed on Solana as index 1.",{exact:false}).waitFor();
  console.log("Confirmed", signature);
  const replay = await page.request.post(site + "/api/relay", {headers:{authorization:"Bearer "+token},data:result.request().postDataJSON()});
  assert.equal(replay.status(), 200);
  assert.equal((await replay.json()).signature, signature);
  console.log("Relay replay passed");
  await page.getByRole("link",{name:"Open live index"}).click({timeout:180_000});
  await page.locator(".level").getByText(/fresh at update/).waitFor();
  const base = rpcFor(l1), rollup = rpcFor(er);
  assert.equal(spec, await dm.specPda(program, 1));
  const index = dm.decodeSpec((await accountBytes(base, spec)).data);
  assert.equal(index.statusName,"active");
  assert.equal(index.rule,canonicalRule);
  assert.equal(index.payer,relayer);
  assert.equal(index.n,snapshot.selection.constituents.length);
  const payer = dm.decodePayer((await accountBytes(rollup,await dm.payerPda(program))).data);
  const levelKey = await dm.levelPagePda(program,1,payer.levels[0]);
  assert.equal(await accountBytes(base,levelKey),null);
  const seq = async () => dm.decodeLevelBoard((await accountBytes(rollup,levelKey)).data).slots[dm.slotOf(1)].seq;
  const before = await seq();
  assert(before > 0n);
  for (let i=0; i<60 && await seq()===before; i++) await sleep(1000);
  assert(await seq()>before, "Level did not advance");
  assert((await fetch("http://"+bind+"/healthz")).ok);
  console.log("PASS authorized publish, idempotent retry, live service, rule readback, rollup-only level and unattended update");
} finally {
  await browser?.close();
  cleanup();
}
