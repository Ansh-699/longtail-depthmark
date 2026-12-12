#!/usr/bin/env node
// End to end on a cluster: publish an index, give it weights, price its
// tokens, seed it, update the level and read it back the way a consumer
// would; then rebalance, retire and close.
//
//   node scripts/devnet-e2e.mjs [--validator <validator>] [--send]
//
// Use the reporter of a dedicated devnet deployment (scripts/init.mjs),
// with depthmarkd stopped. This rehearsal posts synthetic prices to slots
// 100..104 and uses one lifetime index ID. Dry runs make no RPC calls.
import { address } from "@solana/kit";
import { setTimeout as sleep } from "node:timers/promises";
import { newNonce, withFreshNonce } from "rollup-kit-web";

import { accountBytes, devnetOnly } from "rollup-kit-web/scripts";
import { dm, setup } from "./lib.mjs";

const { o, program, signer, rollup, run, l1, er } = await setup("devnet end to end");
const base = l1();
const live = rollup ? er() : base;
await devnetOnly(o, base);
const me = signer.address;
const layer = rollup ? "er" : "l1";
const now = () => Math.floor(Date.now() / 1000) - 2;
const check = (ok, what) => {
  if (!ok) throw new Error(`FAILED: ${what}`);
  console.log(`ok: ${what}`);
};

// The next index id comes from the registry, and the pages init.mjs made
// from the payer's nonces; a dry run assumes a fresh program and makes the
// nonces up.
let id = 1;
let payerState = { boards: [newNonce()], levels: [newNonce()] };
if (o.send) {
  const registry = await accountBytes(base, await dm.registryPda(program));
  check(registry, "the registry exists");
  const config = dm.decodeRegistry(registry.data);
  check(config.rollup === rollup && (!rollup || (config.validator === o.validator && (await live.getIdentity().send()).identity === o.validator)), "cluster mode and validator match the registry");
  check(config.reporters.includes(me) && !config.pause, "the reporter is authorized and the registry is unpaused");
  id = config.indexCount + 1;
  const payer = await accountBytes(live, await dm.payerPda(program));
  check(payer, "the payer exists");
  payerState = dm.decodePayer(payer.data);
  check(payerState.boards[0] && payerState.levels[dm.pageOf(id)], "token page 0 and this index's level page exist");
}
const page0 = [0, payerState.boards[0]];
// The state at a fresh nonce, which its level slot then keeps.
const nonces = { state: null, levels: payerState.levels[dm.pageOf(id)] };

// Five made-up mints (32 bytes of 1, of 2, ...), already in the byte order
// SetWeights wants, in slots 100..104 of page 0.
const mints = [
  "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi",
  "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR",
  "CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8",
  "GgBaCs3NCBuZN12kCJgAW63ydqohFkHEdfdEXBPzLHq",
  "LbUiWL3xVV8hTFYBVdbTNrpDo41NKS6o3LHHuDzjfcY",
].map((mint) => address(mint));
const slots = [100, 101, 102, 103, 104];
const refs = slots.map((slot) => [0, slot]);
const rule = '{"v":1,"universe":{"categories":["artificial-intelligence"]},"filter":{"sellable_min":5000,"pool_age_h_min":72},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}';
const USD = dm.PRICE_SCALE;
const specKey = await dm.specPda(program, id);
const levelKey = await dm.levelPagePda(program, id, nonces.levels);
if (o.send) {
  const board = await accountBytes(live, await dm.boardPda(program, ...page0));
  check(board?.owner === program, "the token board is present and owned by the program");
  const tokens = dm.decodeTokenBoard(board.data).slots;
  check(slots.every((i) => tokens[i].empty || ((tokens[i].flags & dm.TOKEN_RETIRED) && !tokens[i].refs)), "all five test slots are available before spending index rent");
  const levels = await accountBytes(live, levelKey);
  check(levels?.owner === program && !dm.decodeLevelBoard(levels.data).slots[dm.slotOf(id)].stateNonce, "the level slot is available");
}

// A confirmed L1 write can take several slots to reach the rollup.
async function waitForSpec(epoch, statusName) {
  if (!o.send) return;
  const deadline = Date.now() + 30_000;
  do {
    const account = await accountBytes(live, specKey);
    const spec = account && dm.decodeSpec(account.data);
    if (spec?.epoch === epoch && spec.statusName === statusName) return;
    await sleep(400);
  } while (Date.now() < deadline);
  throw new Error(`Timeout waiting for ${statusName} epoch ${epoch} on ${layer}`);
}

// The second token gained 20 bps at a 25% sellable and a 30% cap
// weight. Both levels stay exactly continuous on an unchanged-price reseed.
async function checkLevel(epoch) {
  if (!o.send) return;
  const page = await accountBytes(live, levelKey);
  const read = dm.readLevel(dm.decodeLevelBoard(page.data), id, Date.now() / 1000, 30, 200);
  if ("refused" in read) throw new Error(`consumer refused the level: ${read.refused}`);
  const level = read.level;
  check(level.live === 5 && level.epoch === epoch && level.seq >= BigInt(epoch + 1) && level.publishTime === BigInt(lastPost), `all five prices reached epoch ${epoch}`);
  check(level.level === 1_000_500_000n && level.capLevel === 1_000_600_000n, "sellable level 1,000.5 and cap level 1,000.6");
}

// Posts must be at least one whole second apart. A 20 bp step on the
// second token stays within the move limit even on the fastest rollup.
let lastPost = 0;
async function post(step) {
  if (o.send && now() <= lastPost) await sleep(1_000);
  const stamp = now();
  if (o.send && stamp <= lastPost) throw new Error("The clock did not advance since the previous price post");
  lastPost = o.send ? stamp : Math.max(stamp, lastPost + 1);
  const posts = slots.map((slot, i) => [slot, USD * BigInt(i + 1) + (i === 1 ? USD * step / 250n : 0n), 10, lastPost]);
  await run(layer, "PostPrices", await dm.postPrices(program, { reporter: me, page: page0, posts }));
}

await run("l1", "CreateIndex", await dm.createIndex(program, { payer: me, creator: me, id, minN: 5, topN: 20, capBps: 2500, impactBps: 200, name: "e2e", rule }));
await run("l1", "SetWeights epoch 1", await dm.setWeights(program, { reporter: me, id, epoch: 1, weights: mints.map((mint, i) => [mint, [2500, 2500, 2000, 2000, 1000][i], [4000, 3000, 1500, 1000, 500][i]]) }));
for (const [i, mint] of mints.entries()) await run(layer, `SetToken slot ${slots[i]}`, await dm.setToken(program, { reporter: me, page: page0, slot: slots[i], mint }));
await waitForSpec(1, "active");
nonces.state = await withFreshNonce(async (nonce) => (await run(layer, "InitPage state", await dm.initPage(program, { reporter: me, kind: "indexState", id, nonce, levels: nonces.levels })), nonce));
await post(0n);
await run(layer, "Reseed", await dm.reseed(program, { reporter: me, id, nonces, refs, pages: [page0] }));
await post(1n);
await run(layer, "UpdateLevel", await dm.updateLevel(program, { id, nonces, pages: [page0] }));
await checkLevel(1);
if (o.send && rollup) check(!(await accountBytes(base, levelKey)), "the level page does not exist on Solana");
const crankNonce = rollup ? await withFreshNonce(async (nonce) => (await run(layer, "ScheduleCrank UpdateLevel every 40 slots", await dm.scheduleCrank(program, { reporter: me, id, nonces, kind: "updateLevel", intervalSlots: 40, remaining: 100, nonce, pages: [page0] })), nonce)) : null;

// A rebalance is refused inside six days unless flagged as an emergency.
await run("l1", "SetWeights epoch 2 (emergency)", await dm.setWeights(program, { reporter: me, id, epoch: 2, emergency: true, weights: mints.map((mint) => [mint, 2000, 2000]) }));
await waitForSpec(2, "active");
await post(1n);
await run(layer, "Reseed at the new weights", await dm.reseed(program, { reporter: me, id, nonces, refs, pages: [page0] }));
await checkLevel(2);
await run("l1", "RetireIndex", await dm.retireIndex(program, { signer: me, id }));
await waitForSpec(2, "retired");
// A crank left behind fails until the cranker parks it and keeps its rent.
if (rollup) {
  await run(layer, "CancelCrank", await dm.cancelCrank(program, { reporter: me, id, kind: "updateLevel", nonce: crankNonce }));
  if (o.send) check(!(await accountBytes(live, await dm.crankAddress(program, dm.CRANK_KIND.updateLevel, id, crankNonce))), "the crank closed");
}
await run(layer, "CloseState", await dm.closeState(program, { reporter: me, id, nonces, pages: [page0] }));
for (const slot of slots) await run(layer, `SetToken slot ${slot} (retire)`, await dm.setToken(program, { reporter: me, page: page0, slot }));
await run("l1", "CloseIndex", await dm.closeIndex(program, { signer: me, id, rentTo: me }));
if (o.send) {
  check(!(await accountBytes(base, specKey)), "the spec closed on Solana");
  check(!(await accountBytes(live, await dm.statePda(program, id, nonces.state))), "the state closed");
  const page = await accountBytes(live, levelKey);
  check(!dm.decodeLevelBoard(page.data).slots[dm.slotOf(id)].stateNonce, "the level slot cleared");
}
console.log(o.send ? "\nend to end: passed" : "\ndry run: nothing was sent");
