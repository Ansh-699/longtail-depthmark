#!/usr/bin/env node
// Returns the rent of visitor indices to the relayer that paid it: on
// Solana, RetireIndex and then CloseIndex with the rent going to the spec's
// payer. Nothing is sent in the rollup: the service closes the state and
// cancels the crank of a retired or closed spec by itself.
//
//   node scripts/reclaim.mjs --relayer <addr> [--api <url>] [--ids 5,6] [--older-than-hours 48] [--send]
//
// What it may touch, each condition on its own enough to refuse:
//   * only a spec whose on-chain `payer` is --relayer. The persistent
//     indices are paid by the admin, so they can never match;
//   * with --api (the service, e.g. https://api.ansht.in/depthmark), no id
//     that GET <api>/status lists as pinned or served. If that answer does
//     not list them, the script stops rather than guess;
//   * only a spec created at least --older-than-hours ago (default 48, the
//     time a visitor's index is served). A spec that is already retired has
//     nothing left to lose and is closed whatever its age;
//   * with --ids, only those ids (the conditions above still apply).
//
// RetireIndex is final (programs/depthmark/src/spec.rs, retire_index): the
// index takes no weights again and its level stops. So the dry run prints
// every spec it would retire, with id, creator, payer, status and age; read
// that list before adding --send. The keypair must be the registry's admin
// (or the creator of every spec it touches). With --send it prints the
// lamports returned per index and the relayer's balance before and after.
import { address } from "@solana/kit";
import { setTimeout as sleep } from "node:timers/promises";
import { accountBytes, devnetOnly } from "rollup-kit-web/scripts";

import { dm, setup } from "./lib.mjs";

const { o, program, signer, run, l1 } = await setup("reclaim the rent of relayer-paid indices", { relayer: "", api: "", ids: "", "older-than-hours": "48" });
const base = l1();
await devnetOnly(o, base);

if (!o.relayer) throw new Error("--relayer <address> is required: only specs this address paid for are touched");
let relayer;
try {
  relayer = address(o.relayer);
} catch {
  throw new Error(`--relayer: not an address: ${o.relayer}`);
}
const hours = Number(o["older-than-hours"]);
if (!Number.isFinite(hours) || hours < 0) throw new Error("--older-than-hours takes a number of hours, 0 or more");
if (o.has("ids") && !o.ids) throw new Error("--ids takes a comma list of index ids");
const only = o.ids
  ? o.ids.split(",").map((text) => {
      const id = Number(text.trim());
      if (!Number.isInteger(id) || id < 1 || id > dm.MAX_INDEX_ID) throw new Error(`--ids: not an index id: ${text}`);
      return id;
    })
  : null;
if (o.has("api") && !o.api) throw new Error("--api takes the service's URL");

const retire = async (id, who) => run("l1", `RetireIndex ${id}`, await dm.retireIndex(program, { signer: who, id }));
const close = async (id, who, rentTo) => run("l1", `CloseIndex ${id}`, await dm.closeIndex(program, { signer: who, id, rentTo }));

if (o.program === dm.PLACEHOLDER_PROGRAM_ID) {
  // Nothing to read at the placeholder: show the pair one index takes.
  const id = only?.[0] ?? 1;
  console.log(`\nplaceholder program id: nothing is read. For one index (${id}) the pair would be:`);
  await retire(id, signer.address);
  await close(id, signer.address, relayer);
  console.log("\ndry run: nothing was sent");
  process.exit(0);
}

/**
 * The ids the service lists as pinned or served. `/status` may give them as
 * `pinned` / `served` lists (of ids or of `{id}`) or as `indices` entries
 * carrying `pinned` / `served` flags; anything else is refused.
 */
async function guardedIds(api) {
  const url = `${api.replace(/\/+$/, "")}/status`;
  const response = await fetch(url, { headers: { accept: "application/json" }, signal: AbortSignal.timeout(15_000) });
  if (!response.ok) throw new Error(`GET ${url} answered ${response.status}`);
  const status = await response.json();
  const ids = new Map();
  let listed = false;
  const add = (value, why) => {
    const id = Number(value !== null && typeof value === "object" ? value.id : value);
    if (!Number.isInteger(id)) throw new Error(`GET ${url}: an entry of ${why} is not an index id`);
    ids.set(id, ids.has(id) ? `${ids.get(id)} and ${why}` : why);
  };
  for (const why of ["pinned", "served"]) {
    if (!Array.isArray(status?.[why])) continue;
    listed = true;
    for (const entry of status[why]) add(entry, why);
  }
  if (Array.isArray(status?.indices) && status.indices.every((entry) => entry !== null && typeof entry === "object" && ("pinned" in entry || "served" in entry))) {
    listed = true;
    for (const entry of status.indices) for (const why of ["pinned", "served"]) if (entry[why]) add(entry, why);
  }
  if (!listed) throw new Error(`GET ${url} lists neither pinned nor served ids: refusing to act on an answer this script cannot read`);
  return ids;
}

const registryKey = await dm.registryPda(program);
const registryAccount = await accountBytes(base, registryKey);
if (!registryAccount || registryAccount.owner !== program) throw new Error(`no registry at ${registryKey} on ${new URL(o.l1).origin}: is the program id right?`);
const registry = dm.decodeRegistry(registryAccount.data);

/** Every spec that exists among `ids`, at `confirmed`, with the lamports it holds. */
async function openSpecs(ids) {
  const keys = await Promise.all(ids.map((id) => dm.specPda(program, id)));
  const out = [];
  for (let at = 0; at < keys.length; at += 100) {
    const { value } = await base.getMultipleAccounts(keys.slice(at, at + 100), { encoding: "base64", commitment: "confirmed" }).send();
    for (const [i, account] of value.entries()) {
      if (account?.owner !== program) continue;
      out.push({ ...dm.decodeSpec(new Uint8Array(Buffer.from(account.data[0], "base64"))), address: keys[at + i], lamports: BigInt(account.lamports) });
    }
  }
  return out;
}
const beyond = (only ?? []).filter((id) => id > registry.indexCount);
if (beyond.length) console.log(`\n--ids ${beyond.join(",")}: beyond the registry's indexCount ${registry.indexCount}`);
const specs = await openSpecs(only ? only.filter((id) => id <= registry.indexCount) : Array.from({ length: registry.indexCount }, (_, i) => i + 1));
for (const id of only ?? []) if (id <= registry.indexCount && !specs.some((spec) => spec.id === id)) console.log(`index ${id}: no spec (never made, or already closed)`);

const guarded = o.api ? await guardedIds(o.api) : null;
const now = Date.now() / 1000;
const age = (spec) => (now - Number(spec.createdAt)) / 3600;
const line = (spec) => `index ${spec.id} "${spec.name}"\n    status ${spec.statusName}, epoch ${spec.epoch}, n ${spec.n}, age ${age(spec).toFixed(1)} h\n    creator ${spec.creator}\n    payer   ${spec.payer}\n    spec    ${spec.address} (${spec.lamports} lamports)`;

console.log(`\nregistry ${registryKey}: indexCount ${registry.indexCount}, admin ${registry.admin}`);
console.log(`relayer ${relayer}; ${specs.length} open specs read; older than ${hours} h${guarded ? `; the service lists ${guarded.size ? [...guarded.keys()].sort((a, b) => a - b).join(",") : "no id"} as pinned or served` : "; no --api: the service was not asked what it serves"}`);

const todo = [];
for (const spec of specs) {
  // Why this spec is left alone, if it is.
  let refusal = null;
  if (spec.payer !== relayer) refusal = "its payer is not the relayer";
  else if (guarded?.has(spec.id)) refusal = `the service lists it as ${guarded.get(spec.id)}`;
  else if (spec.statusName !== "retired" && age(spec) < hours) refusal = `it is ${age(spec).toFixed(1)} h old, under ${hours} h`;
  else if (o.send && signer.address !== registry.admin && signer.address !== spec.creator) refusal = `the keypair ${signer.address} is neither the registry's admin nor its creator`;
  if (!refusal) todo.push(spec);
  // Specs of other payers are only worth a line when they were asked for by id.
  else if (spec.payer === relayer || only) console.log(`\nleft alone: ${line(spec)}\n    because ${refusal}`);
}

if (!todo.length) {
  console.log(`\nnothing to reclaim${o.send ? "" : "\ndry run: nothing was sent"}`);
  process.exit(0);
}

const balance = async (key) => (await base.getBalance(key, { commitment: "confirmed" }).send()).value;
/** Waits for the spec to read as `want(spec or null)` and returns it. */
async function until(spec, want, what) {
  for (let i = 0; i < 60; i++) {
    const account = await accountBytes(base, spec.address);
    const read = account?.owner === program ? { ...dm.decodeSpec(account.data), lamports: BigInt(account.lamports) } : null;
    if (want(read)) return read;
    await sleep(500);
  }
  throw new Error(`index ${spec.id}: ${what} did not show within 30 s; run the script again to see where it stands`);
}

const before = o.send ? await balance(relayer) : null;
if (o.send) console.log(`\nrelayer balance before: ${before} lamports`);
else console.log(`\nthe admin ${registry.admin} (or each spec's creator) must sign; RetireIndex cannot be undone`);

let total = 0n;
for (const spec of todo) {
  const retired = spec.statusName === "retired";
  console.log(`\n${o.send ? "" : "would "}${retired ? "close (already retired)" : "RETIRE and close"}: ${line(spec)}`);
  // In a dry run the signer shown is the one that would be accepted.
  const who = o.send ? signer.address : registry.admin;
  let lamports = spec.lamports;
  if (!retired) {
    await retire(spec.id, who);
    if (o.send) lamports = (await until(spec, (read) => read?.statusName === "retired", "the retirement")).lamports;
  }
  await close(spec.id, who, spec.payer);
  if (!o.send) continue;
  await until(spec, (read) => read === null, "the close");
  total += lamports;
  console.log(`index ${spec.id}: ${lamports} lamports returned to ${spec.payer}`);
}

if (o.send) {
  const after = await balance(relayer);
  console.log(`\nrelayer balance before: ${before} lamports\nrelayer balance after:  ${after} lamports (${after - before >= 0n ? "+" : ""}${after - before}; ${total} returned from ${todo.length} indices)`);
} else {
  console.log(`\n${todo.length} indices would be reclaimed, ${todo.reduce((sum, spec) => sum + spec.lamports, 0n)} lamports back to the relayer\ndry run: nothing was sent`);
}
