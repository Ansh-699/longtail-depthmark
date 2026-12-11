#!/usr/bin/env node
// End to end on a cluster: publish an index, give it weights, price its
// tokens, seed it, update the level and read it back the way a consumer
// would; then rebalance, retire and close.
//
//   node scripts/devnet-e2e.mjs [--validator <validator>] [--send]
//
// The keypair must be the admin and a reporter of an initialised program
// (scripts/init.mjs). A dry run prints every instruction and stops short
// of the reads. NEVER RUN WITH --send IN THIS ROUND: there were no keys.
import { address } from "@solana/kit";
import { fetchAccounts, newNonce, withFreshNonce } from "rollup-kit-web";

import { dm, setup } from "./lib.mjs";

const { o, program, signer, rollup, run, l1, er } = await setup("devnet end to end");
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
  const [registry] = await fetchAccounts(l1(), [await dm.registryPda(program)]);
  check(registry, "the registry exists");
  id = dm.decodeRegistry(registry.data).indexCount + 1;
  const [payer] = await fetchAccounts(rollup ? er() : l1(), [await dm.payerPda(program)]);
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
const USD = 1_000_000_000_000n;
const prices = (bump = 0n) => slots.map((slot, i) => [slot, USD * BigInt(i + 1) + bump * BigInt(i), 10, now()]);

await run("l1", "CreateIndex", await dm.createIndex(program, { payer: me, creator: me, id, minN: 5, topN: 20, capBps: 2500, impactBps: 200, name: "e2e", rule }));
await run("l1", "SetWeights epoch 1", await dm.setWeights(program, { reporter: me, id, epoch: 1, weights: mints.map((mint, i) => [mint, [2500, 2500, 2000, 2000, 1000][i], [4000, 3000, 1500, 1000, 500][i]]) }));
for (const [i, mint] of mints.entries()) await run(layer, `SetToken slot ${slots[i]}`, await dm.setToken(program, { reporter: me, page: page0, slot: slots[i], mint }));
await run(layer, "PostPrices", await dm.postPrices(program, { reporter: me, page: page0, posts: prices() }));
nonces.state = await withFreshNonce(async (nonce) => (await run(layer, "InitPage state", await dm.initPage(program, { reporter: me, kind: "indexState", id, nonce, levels: nonces.levels })), nonce));
await run(layer, "Reseed", await dm.reseed(program, { reporter: me, id, nonces, refs, pages: [page0] }));
await run(layer, "PostPrices (+1% on the second token)", await dm.postPrices(program, { reporter: me, page: page0, posts: prices(USD / 50n) }));
await run(layer, "UpdateLevel", await dm.updateLevel(program, { id, nonces, pages: [page0] }));
const crankNonce = rollup ? await withFreshNonce(async (nonce) => (await run(layer, "ScheduleCrank UpdateLevel every 40 slots", await dm.scheduleCrank(program, { reporter: me, id, nonces, kind: "updateLevel", intervalSlots: 40, nonce, pages: [page0] })), nonce)) : null;

if (o.send) {
  const [page] = await fetchAccounts(rollup ? er() : l1(), [await dm.levelPagePda(program, id, nonces.levels)]);
  check(page, "the level page exists");
  const read = dm.readLevel(dm.decodeLevelBoard(page.data), id, Date.now() / 1000, 30, 200);
  check(!("refused" in read), `a consumer's read passes${"refused" in read ? ` (refused: ${read.refused})` : ""}`);
  check(read.level.level > dm.BASE_LEVEL && read.level.seq >= 2n, `the level moved above 1,000: ${Number(read.level.level) / 1e6}`);
  check(read.level.level !== read.level.capLevel, "the two weightings differ");
  if (rollup) {
    // Nothing derived from prices may exist on Solana.
    const [onSolana] = await fetchAccounts(l1(), [await dm.levelPagePda(program, id, nonces.levels)]);
    check(!onSolana, "the level page does not exist on Solana");
  }
}

// A rebalance is refused inside six days unless flagged as an emergency.
await run("l1", "SetWeights epoch 2 (emergency)", await dm.setWeights(program, { reporter: me, id, epoch: 2, emergency: true, weights: mints.map((mint) => [mint, 2000, 2000]) }));
await run(layer, "PostPrices", await dm.postPrices(program, { reporter: me, page: page0, posts: prices(USD / 25n) }));
await run(layer, "Reseed at the new weights", await dm.reseed(program, { reporter: me, id, nonces, refs, pages: [page0] }));
await run("l1", "RetireIndex", await dm.retireIndex(program, { signer: me, id }));
// A crank left behind fails until the cranker parks it and keeps its rent.
if (rollup) await run(layer, "CancelCrank", await dm.cancelCrank(program, { reporter: me, id, kind: "updateLevel", nonce: crankNonce }));
await run(layer, "CloseState", await dm.closeState(program, { reporter: me, id, nonces, pages: [page0] }));
for (const slot of slots) await run(layer, `SetToken slot ${slot} (retire)`, await dm.setToken(program, { reporter: me, page: page0, slot }));
await run("l1", "CloseIndex", await dm.closeIndex(program, { signer: me, id, rentTo: me }));
console.log(o.send ? "\nend to end: passed" : "\ndry run: nothing was sent");
