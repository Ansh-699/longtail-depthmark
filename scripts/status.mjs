#!/usr/bin/env node
// What the program holds right now, read from both layers. Read only: it
// builds no instruction, loads no key and has no --send (so it takes its
// options straight from rollup-kit rather than through lib.mjs's setup(),
// which makes a signer).
//
//   DEPTHMARK_PROGRAM_ID=<id> node scripts/status.mjs [--l1 <rpc>] [--er <rpc>]
//
// Prints the registry, the payer and its balance in the rollup, the pages
// the payer keeps, every open spec, every level slot and every named board
// slot, then warnings: a board slot that is still priced although no open
// spec holds its mint, and a level slot whose spec is retired or closed
// (both wait for the service's sweep). Exits 1 only when the registry or
// the payer cannot be read.
import { address } from "@solana/kit";
import { accountBytes, options, rpcFor } from "rollup-kit-web/scripts";

import { dm } from "./lib.mjs";

const o = options({ program: process.env.DEPTHMARK_PROGRAM_ID ?? "" });
if (o.send) throw new Error("status.mjs only reads: it has no --send");
if (!o.program) throw new Error("--program <id> (or DEPTHMARK_PROGRAM_ID) is required");
const program = address(o.program);
const l1 = rpcFor(o.l1);
console.log(`status (read only)\n  L1 ${new URL(o.l1).origin}\n  ER ${new URL(o.er).origin}\n  program ${program}`);

const ZERO = "11111111111111111111111111111111";
const DELEGATION_PROGRAM = "DELeGGvXpWV2fqJUhqcF5ZSYMS4JTLjteaAMARRSaeSh";
// The invented mints scripts/devnet-e2e.mjs left in slots 100..104.
const MADE_UP = new Set(["4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi", "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR", "CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8", "GgBaCs3NCBuZN12kCJgAW63ydqohFkHEdfdEXBPzLHq", "LbUiWL3xVV8hTFYBVdbTNrpDo41NKS6o3LHHuDzjfcY"]);

const now = Date.now() / 1000;
const show = (key) => (key === ZERO ? "unset" : key);
const sol = (lamports) => `${lamports} lamports (${(Number(lamports) / 1e9).toFixed(6)} SOL)`;
/** Seconds since a unix time, as text. */
function ago(time) {
  const at = Number(time);
  if (!at) return "never";
  const s = Math.round(now - at);
  if (s < 0) return `${-s} s ahead`;
  return s < 120 ? `${s} s` : s < 7_200 ? `${(s / 60).toFixed(1)} min` : s < 172_800 ? `${(s / 3_600).toFixed(1)} h` : `${(s / 86_400).toFixed(1)} d`;
}
/** Bit flags by name, or "-". */
const flags = (value, names) => names.filter(([bit]) => value & bit).map(([, name]) => name).join(",") || "-";
/** A level (six decimals) as text. */
const level = (value) => `${value / dm.LEVEL_SCALE}.${(value % dm.LEVEL_SCALE).toString().padStart(6, "0")}`;
/** Accounts at `confirmed`, null where there is none. */
async function accounts(rpc, keys) {
  const out = [];
  for (let at = 0; at < keys.length; at += 100) {
    const { value } = await rpc.getMultipleAccounts(keys.slice(at, at + 100), { encoding: "base64", commitment: "confirmed" }).send();
    for (const account of value) out.push(account ? { owner: account.owner, lamports: BigInt(account.lamports), data: new Uint8Array(Buffer.from(account.data[0], "base64")) } : null);
  }
  return out;
}
const warnings = [];

// --- Registry (Solana) ---
const registryKey = await dm.registryPda(program);
const registryAccount = await accountBytes(l1, registryKey);
if (!registryAccount || registryAccount.owner !== program) {
  console.log(`\nno registry at ${registryKey} on ${new URL(o.l1).origin}: is the program id right?`);
  process.exit(1);
}
const registry = dm.decodeRegistry(registryAccount.data);
console.log(
  `\nregistry ${registryKey}\n  admin ${registry.admin}\n  guardian ${show(registry.guardian)}\n  reporters[0] ${show(registry.reporters[0])}\n  reporters[1] ${show(registry.reporters[1])}\n  validator ${registry.rollup ? registry.validator : "none (local mode)"}\n  pause ${registry.pause} (${flags(registry.pause, [[dm.PAUSE_CREATE, "create"], [dm.PAUSE_REPORTER, "reporter"]])})\n  maxPerCreator ${registry.maxPerCreator} (stored; the program does not enforce it)\n  indexCount ${registry.indexCount}`,
);
if (registry.reporters[0] === ZERO && registry.reporters[1] === ZERO) warnings.push("the registry names no reporter");
if (registry.reporters.includes(registry.admin)) warnings.push("the admin is also a reporter: a service running with that key would hold the admin role");

// --- Payer: delegated, so its state and balance are read where levels live ---
const live = registry.rollup ? rpcFor(o.er) : l1;
const where = registry.rollup ? "rollup" : "Solana (local mode)";
const payerKey = await dm.payerPda(program);
const [payerL1, payerLive] = await Promise.all([accountBytes(l1, payerKey), accountBytes(live, payerKey)]);
console.log(`\npayer ${payerKey}`);
console.log(`  on Solana     ${payerL1 ? `${sol(payerL1.lamports)}, owner ${payerL1.owner}${payerL1.owner === DELEGATION_PROGRAM ? " (delegated)" : ""}` : "no account"}`);
if (!payerLive) {
  console.log(`  in the ${where}: no account. Nothing else can be found without the payer's nonces.`);
  process.exit(1);
}
const payer = dm.decodePayer(payerLive.data);
if (registry.rollup) console.log(`  in the rollup ${sol(payerLive.lamports)}`);

// --- Pages the payer keeps a nonce for ---
const boardPages = payer.boards.flatMap((nonce, page) => (nonce ? [{ page, nonce }] : []));
const levelPages = payer.levels.flatMap((nonce, page) => (nonce ? [{ page, nonce }] : []));
for (const entry of boardPages) entry.key = await dm.boardPda(program, entry.page, entry.nonce);
for (const entry of levelPages) entry.key = await dm.levelsPda(program, entry.page, entry.nonce);
const pageAccounts = await accounts(live, [...boardPages, ...levelPages].map((entry) => entry.key));
const decoded = (entry, account, decode) => {
  if (account?.owner !== program) {
    warnings.push(`page ${entry.key} is in the payer's nonces but ${account ? `is owned by ${account.owner}` : `does not exist in the ${where}`}`);
    return null;
  }
  return decode(account.data);
};
for (const [i, entry] of boardPages.entries()) entry.board = decoded(entry, pageAccounts[i], dm.decodeTokenBoard);
for (const [i, entry] of levelPages.entries()) entry.board = decoded(entry, pageAccounts[boardPages.length + i], dm.decodeLevelBoard);
console.log(`\npages (${where})`);
for (const entry of boardPages) console.log(`  token board ${entry.page}  ${entry.key}  ${entry.board ? `${entry.board.slots.filter((slot) => !slot.empty).length} of ${dm.TOKENS_PER_PAGE} slots named` : "MISSING"}`);
for (const entry of levelPages) console.log(`  level board ${entry.page}  ${entry.key}  ${entry.board ? `${entry.board.slots.filter((slot) => slot.stateNonce).length} of ${dm.SLOTS_PER_PAGE} slots with a state` : "MISSING"}`);
if (!boardPages.length && !levelPages.length) console.log("  none");

// --- Open specs (Solana): every id up to indexCount whose account exists ---
const specKeys = await Promise.all(Array.from({ length: registry.indexCount }, (_, i) => dm.specPda(program, i + 1)));
const specs = (await accounts(l1, specKeys)).flatMap((account, i) => (account?.owner === program ? [{ ...dm.decodeSpec(account.data), address: specKeys[i], lamports: account.lamports }] : []));
console.log(`\nopen specs (Solana): ${specs.length} of ${registry.indexCount} ids ever used`);
for (const spec of specs) {
  console.log(`  id ${spec.id}  ${spec.statusName}  epoch ${spec.epoch}  n ${spec.n}  "${spec.name}"  created ${ago(spec.createdAt)} ago\n    spec    ${spec.address}\n    creator ${spec.creator}\n    payer   ${spec.payer}`);
}
const byId = new Map(specs.map((spec) => [spec.id, spec]));
const held = new Set(specs.flatMap((spec) => spec.constituents.map((constituent) => constituent.mint)));

// --- Level slots ---
console.log(`\nlevel slots (${where})`);
let levels = 0;
for (const entry of levelPages) {
  for (const [i, slot] of (entry.board?.slots ?? []).entries()) {
    if (!slot.indexId && !slot.stateNonce && slot.seq === 0n) continue;
    levels += 1;
    const id = slot.indexId || entry.page * dm.SLOTS_PER_PAGE + i;
    console.log(`  id ${id}  level ${level(slot.level)}  seq ${slot.seq}  age ${ago(slot.updatedAt)}  epoch ${slot.epoch}  live ${slot.live}/${slot.n}  flags ${flags(slot.flags, [[dm.FLAG_DEGRADED, "degraded"], [dm.FLAG_HALTED, "halted"]])}  state ${slot.stateNonce ? "yes" : "no"}`);
    const spec = byId.get(id);
    if (slot.stateNonce && (!spec || spec.statusName === "retired")) warnings.push(`level slot of index ${id} still has a state, but its spec is ${spec ? "retired" : "closed"}: the service's sweep (CancelCrank, CloseState) has not run for it`);
  }
}
if (!levels) console.log("  none");

// --- Board slots ---
console.log(`\nboard slots (${where}): page.slot, mint, price in dollars, age of the price, refs, flags`);
let named = 0;
const madeUp = [];
for (const entry of boardPages) {
  for (const [i, slot] of (entry.board?.slots ?? []).entries()) {
    if (slot.empty) continue;
    named += 1;
    const at = `${entry.page}.${i}`;
    const retired = Boolean(slot.flags & dm.TOKEN_RETIRED);
    console.log(`  ${at.padEnd(6)} ${slot.mint.padEnd(44)}  ${slot.price ? (Number(slot.price) / Number(dm.PRICE_SCALE)).toPrecision(6) : "no price"}  age ${ago(slot.publishTime)}  refs ${slot.refs}  flags ${flags(slot.flags, [[dm.TOKEN_RETIRED, "retired"], [dm.TOKEN_REJECTED, "rejected"]])}`);
    if (MADE_UP.has(slot.mint)) madeUp.push(at);
    if (!retired && !held.has(slot.mint)) warnings.push(`board slot ${at} (${slot.mint}) is not retired, but no open spec holds that mint (refs ${slot.refs})`);
  }
}
if (!named) console.log("  none");
console.log(madeUp.length ? `  made-up mints of the e2e rehearsal still on the board: ${madeUp.length} (slots ${madeUp.join(", ")})` : "  no made-up mint of the e2e rehearsal is left on the board");

console.log(warnings.length ? `\nWARNINGS (${warnings.length})\n${warnings.map((warning) => `  ! ${warning}`).join("\n")}` : "\nno warnings");
