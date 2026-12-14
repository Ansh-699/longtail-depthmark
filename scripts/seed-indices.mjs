#!/usr/bin/env node
// Publishes the persistent sector indices: one CreateIndex on Solana per
// rule file, with the keypair as both payer and creator (so the same key
// can retire the index later and gets the rent back).
//
//   node scripts/seed-indices.mjs [--rules <dir>] [--names "<file stem>=<name>,..."] [--send]
//
// --rules defaults to docs/pinned-rules. Each *.json there is one canonical
// rule (the bytes stored on chain: indexmath::rules::Rule::canonical); a
// file that is not canonical, or that the service would refuse to measure,
// stops the script before anything is sent. The index's numbers (min_n,
// top_n, cap_bps, impact_bps) come from the rule, as Rule::params gives them.
//
// A rule is skipped when a spec that is not retired already holds the same
// bytes, so the script can be run again. A retired spec does not count: its
// level has stopped for good. CreateIndex is open to anyone, so the skip
// line prints who created and paid for the spec it found.
//
// Prints id, spec address and signature for each index made, then the line
// for PINNED_INDEX_IDS. A dry run prints the instructions and reads no key
// file; with the placeholder program id it reads nothing and assumes a
// fresh registry.
import { readdirSync, readFileSync } from "node:fs";
import { basename, join, resolve } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import { fileURLToPath } from "node:url";
import { accountBytes, devnetOnly } from "rollup-kit-web/scripts";

import { dm, setup } from "./lib.mjs";

const { o, program, signer, run, l1 } = await setup("seed the persistent indices", { rules: "", names: "" });
const base = l1();
await devnetOnly(o, base);

const NAMES = { "solana-meme-coins": "Solana meme coins", "xstocks-ecosystem": "xStocks", "ai-agents": "AI agents" };
for (const pair of o.names ? o.names.split(",") : []) {
  const at = pair.indexOf("=");
  if (at < 1 || at === pair.length - 1) throw new Error(`--names takes <file stem>=<name> pairs, not "${pair}"`);
  NAMES[pair.slice(0, at).trim()] = pair.slice(at + 1).trim();
}

const tidy = (list) => [...new Set(list ?? [])].sort();
/** The rule's canonical bytes: keys in the order of the Rust structs, lists sorted and deduplicated, empty parts left out. */
function canonical(rule) {
  const u = rule.universe ?? {};
  const f = rule.filter ?? {};
  const [categories, include, exclude, checks] = [tidy(u.categories), tidy(u.include), tidy(u.exclude), tidy(f.checks)];
  return JSON.stringify({
    v: rule.v,
    universe: {
      ...(categories.length ? { categories } : {}),
      ...(u.megafilter != null ? { megafilter: { age_h_max: u.megafilter.age_h_max } } : {}),
      ...(include.length ? { include } : {}),
      ...(exclude.length ? { exclude } : {}),
    },
    filter: { sellable_min: f.sellable_min, ...(f.fdv_min != null ? { fdv_min: f.fdv_min } : {}), pool_age_h_min: f.pool_age_h_min, ...(checks.length ? { checks } : {}) },
    select: { by: rule.select?.by, top: rule.select?.top },
    weight: { by: rule.weight?.by, cap_bps: rule.weight?.cap_bps },
    impact_bps: rule.impact_bps,
  });
}

/** One rule file as CreateIndex takes it. The bounds are Rule::checked's and the service's `published_rule`. */
function load(path) {
  const stem = basename(path, ".json");
  const text = readFileSync(path, "utf8").trim();
  const fail = (why) => {
    throw new Error(`${path}: ${why}`);
  };
  let rule;
  try {
    rule = JSON.parse(text);
  } catch (error) {
    fail(`not JSON: ${error.message}`);
  }
  if (!rule || typeof rule !== "object" || canonical(rule) !== text) fail("not canonical (minified, keys in struct order, lists sorted, no unknown keys)");
  const whole = (n, low, high) => Number.isSafeInteger(n) && n >= low && n <= high;
  const by = (value) => value === "sellable" || value === "market_cap";
  const [top, capBps, impactBps] = [rule.select.top, rule.weight.cap_bps, rule.impact_bps];
  const u = rule.universe;
  if (rule.v !== 1) fail("v must be 1");
  if (!u.categories?.length && !u.include?.length) fail("the universe needs a category or an included mint");
  if (u.megafilter || rule.filter.checks) fail("the service does not measure rules with a megafilter or checks (run.rs, published_rule)");
  const slug = (u.categories ?? []).find((c) => !/^[a-z0-9-]{1,64}$/.test(c));
  if (slug !== undefined) fail(`"${slug}" is not a category id`);
  const mint = [...(u.include ?? []), ...(u.exclude ?? [])].find((m) => !/^[1-9A-HJ-NP-Za-km-z]{32,44}$/.test(m));
  if (mint !== undefined) fail(`"${mint}" is not a token address`);
  if (!by(rule.select.by) || !by(rule.weight.by)) fail("select.by and weight.by are sellable or market_cap");
  if (!whole(top, 5, 25)) fail("select.top is 5 to 25");
  if (!whole(capBps, 1, 10_000) || capBps * top < 10_000) fail("weight.cap_bps must let select.top constituents reach 100%");
  if (!whole(impactBps, 50, 500)) fail("impact_bps is 50 to 500");
  if (!whole(rule.filter.sellable_min, 5_000, Number.MAX_SAFE_INTEGER)) fail("filter.sellable_min is at least 5000");
  if (!whole(rule.filter.pool_age_h_min, 72, 4_294_967_295)) fail("filter.pool_age_h_min is at least 72");
  if (new TextEncoder().encode(text).length > dm.MAX_RULE_LEN) fail(`longer than ${dm.MAX_RULE_LEN} bytes`);
  const name = NAMES[stem] ?? `${stem[0].toUpperCase()}${stem.slice(1).replaceAll("-", " ")}`;
  const length = new TextEncoder().encode(name).length;
  if (length < 1 || length > 32) fail(`the name "${name}" must be 1 to 32 bytes (--names ${stem}=<name>)`);
  return { stem, text, name, params: { minN: Math.max(5, Math.ceil(10_000 / capBps)), topN: top, capBps, impactBps } };
}

const dir = o.rules ? resolve(o.rules) : fileURLToPath(new URL("../docs/pinned-rules", import.meta.url));
const rules = readdirSync(dir)
  .filter((file) => file.endsWith(".json"))
  .sort()
  .map((file) => load(join(dir, file)));
if (!rules.length) throw new Error(`no *.json rule in ${dir}`);
const twice = rules.find((rule, i) => rules.findIndex((other) => other.text === rule.text) !== i);
if (twice) throw new Error(`${twice.stem}.json holds the same rule as another file in ${dir}`);
console.log(`\n${rules.length} rules in ${dir}`);

const registryKey = await dm.registryPda(program);
async function registry() {
  const account = await accountBytes(base, registryKey);
  if (!account || account.owner !== program) throw new Error(`no registry at ${registryKey} on ${new URL(o.l1).origin}: is the program id right?`);
  return dm.decodeRegistry(account.data);
}
/** Every spec that exists among ids 1..count, at `confirmed`. */
async function openSpecs(count) {
  const keys = await Promise.all(Array.from({ length: count }, (_, i) => dm.specPda(program, i + 1)));
  const out = [];
  for (let at = 0; at < keys.length; at += 100) {
    const { value } = await base.getMultipleAccounts(keys.slice(at, at + 100), { encoding: "base64", commitment: "confirmed" }).send();
    for (const [i, account] of value.entries()) {
      if (account?.owner !== program) continue;
      out.push({ ...dm.decodeSpec(new Uint8Array(Buffer.from(account.data[0], "base64"))), address: keys[at + i] });
    }
  }
  return out;
}

const placeholder = o.program === dm.PLACEHOLDER_PROGRAM_ID;
if (placeholder) console.log("placeholder program id: nothing is read; assuming a fresh registry with no index");
const config = placeholder ? { indexCount: 0, pause: 0 } : await registry();
const specs = placeholder ? [] : await openSpecs(config.indexCount);
if (!placeholder) console.log(`registry ${registryKey}: indexCount ${config.indexCount}, ${specs.length} open specs`);

const todo = [];
const pinned = [];
for (const rule of rules) {
  const holders = specs.filter((spec) => spec.rule === rule.text);
  const holder = holders.find((spec) => spec.statusName !== "retired");
  for (const spec of holders) if (spec !== holder && spec.statusName === "retired") console.log(`${rule.stem}: index ${spec.id} held this rule but is retired; it does not count`);
  if (!holder) {
    todo.push(rule);
    continue;
  }
  pinned.push(holder.id);
  console.log(`${rule.stem}: skipped, index ${holder.id} "${holder.name}" (${holder.statusName}) already holds this rule\n  spec ${holder.address}\n  creator ${holder.creator}\n  payer ${holder.payer}`);
  if (o.send && holder.creator !== signer.address) console.log(`  WARNING: its creator is not this keypair (${signer.address}): check it is the index you mean to pin`);
}

if (o.send && todo.length) {
  if (config.pause & dm.PAUSE_CREATE) throw new Error("the registry has creating indices paused");
  const rent = await base.getMinimumBalanceForRentExemption(BigInt(dm.LAYOUT.IndexSpec.size)).send();
  const { value: balance } = await base.getBalance(signer.address, { commitment: "confirmed" }).send();
  const needed = BigInt(todo.length) * (rent + 5_000n);
  console.log(`\n${signer.address} holds ${balance} lamports; ${todo.length} specs need ${needed} (rent ${rent} each, returned at CloseIndex)`);
  if (balance < needed) throw new Error("the keypair holds too little for the rent: nothing was sent");
}

let count = config.indexCount;
for (const rule of todo) {
  // Someone else may have published since the last read.
  if (o.send) count = Math.max(count, (await registry()).indexCount);
  const id = count + 1;
  if (id > dm.MAX_INDEX_ID) throw new Error("the registry has no index id left");
  const specKey = await dm.specPda(program, id);
  console.log(`\n${rule.stem}: index ${id} "${rule.name}", spec ${specKey}\n  minN ${rule.params.minN}, topN ${rule.params.topN}, capBps ${rule.params.capBps}, impactBps ${rule.params.impactBps}\n  rule ${rule.text}`);
  const sent = await run("l1", `CreateIndex ${id} (${rule.stem})`, await dm.createIndex(program, { payer: signer.address, creator: signer.address, id, ...rule.params, name: rule.name, rule: rule.text }));
  count = id;
  pinned.push(id);
  if (!sent) continue;
  // Read the spec back: it must be the one this script paid for.
  let spec = null;
  for (let i = 0; i < 40 && !spec; i++) {
    const account = await accountBytes(base, specKey);
    if (account?.owner === program) spec = dm.decodeSpec(account.data);
    else await sleep(500);
  }
  if (!spec || spec.rule !== rule.text || spec.creator !== signer.address || spec.payer !== signer.address) throw new Error(`index ${id}: the spec at ${specKey} is not what was sent`);
  console.log(`created: id ${id}, spec ${specKey}, signature ${sent.signature}`);
}

pinned.sort((a, b) => a - b);
// At the placeholder the ids above are those of a fresh registry, not of any deployment.
if (!placeholder) console.log(`\n${o.send ? "" : "after --send (if nobody else publishes first): "}PINNED_INDEX_IDS=${pinned.join(",")}`);
console.log(o.send ? (todo.length ? `${todo.length} created` : "nothing to create") : "dry run: nothing was sent");
