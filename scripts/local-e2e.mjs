#!/usr/bin/env node
// Depthmark end to end on a real local rollup, in rollup mode: fresh
// wallets and local airdrops, then the whole life of one index, every step
// followed by a check of Solana and of the rollup. Exit code 1 if any check
// fails. It refuses any endpoint that is not on this machine.
//
//   ID=$(solana-keygen pubkey <a throwaway keypair>)
//   DEPTHMARK_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/depthmark/Cargo.toml \
//     --features bpf-entrypoint --sbf-out-dir <dir>
//   pnpm run build:client
//   ../rollup-kit/scripts/local-rollup.sh "$ID=<dir>/depthmark.so" -- \
//     node scripts/local-e2e.mjs --program "$ID" --send
//
// local-rollup.sh starts a local Solana validator (127.0.0.1:8899, with
// MagicBlock's delegation, Hydra and ephemeral SPL programs) and a local
// MagicBlock rollup (127.0.0.1:7799, identity mAGicPQ...), runs the
// command and removes both. Without --send this script builds and prints
// every instruction with throwaway keys and sends nothing.
//
// Local services needed beyond those two validators:
//   * None for the checks that must pass.
//   * A Hydra cranker, for one optional check: that the crank ScheduleCrank
//     creates runs UpdateLevel by itself. If the level does not move within
//     20 s the script says so and takes the manual path: it sends
//     UpdateLevel itself, which anyone may do (a crank only saves the
//     transaction). --require-crank makes a crank that never runs a failure.
//   * Not the query filtering service on 6699 (nothing in Depthmark is
//     private) and not a VRF oracle (nothing is random).
//
// No post-commit action to retry by hand: Depthmark never commits. Its
// only delegated account is the fee payer and no instruction schedules a
// commit or an action, so the script checks the opposite: after all the
// rollup work, nothing derived from prices exists on Solana.
import { writeFileSync } from "node:fs";
import { address, generateKeyPairSigner, lamports } from "@solana/kit";
import { DELEGATION_PROGRAM_ID, topUp, topUpRentPoolPda, transferInstruction, ZERO_ADDRESS } from "rollup-kit-web";
import { accountBytes, banner, options, rpcFor, send } from "rollup-kit-web/scripts";

import * as dm from "../clients/depthmark/dist/index.js";

const LOCAL_VALIDATOR = "mAGicPQYBMvcYveUZA5F5UNNwyHvfYh5xkLS2Fr1mev";
const o = options({ program: process.env.DEPTHMARK_PROGRAM_ID ?? dm.PLACEHOLDER_PROGRAM_ID, out: "" });
// Only what is named on the command line: never an endpoint from the environment.
o.l1 = o.get("l1") ? o.l1 : "http://127.0.0.1:8899";
o.er = o.get("er") ? o.er : "http://127.0.0.1:7799";
o.validator ??= LOCAL_VALIDATOR;
const isLocal = (url) => /^https?:\/\/(127\.0\.0\.1|localhost)(:\d+)?(\/|$)/.test(url);
if (!isLocal(o.l1) || !isLocal(o.er)) throw new Error(`local-e2e runs against local validators only, not ${o.l1} and ${o.er}`);
banner(o, "depthmark end to end on a local rollup");
if (o.send && o.program === dm.PLACEHOLDER_PROGRAM_ID) throw new Error("--program <id>: the id the program was built and loaded with");

const program = address(o.program);
const validator = address(o.validator);
const [l1, er] = [rpcFor(o.l1), rpcFor(o.er)];
const requireCrank = o.has("require-crank");

const wait = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function until(what, probe, timeoutMs = 30_000) {
  const started = Date.now();
  for (;;) {
    const value = await probe().catch(() => null);
    if (value) return { value, ms: Date.now() - started };
    if (Date.now() - started > timeoutMs) return { value: null, ms: timeoutMs, timedOut: what };
    await wait(200);
  }
}

const results = [];
function check(name, pass, detail = "") {
  results.push({ check: name, pass: !!pass, detail: String(detail) });
  console.log(`${pass ? "PASS" : "FAIL"}  ${name}${detail ? `  (${detail})` : ""}`);
  return !!pass;
}
const steps = [];
async function step(name, rpc, instructions, payer, extra = []) {
  const where = rpc === l1 ? "L1" : "ER";
  const sent = await send(o, rpc, `${where} ${name}`, [instructions].flat(), payer, extra);
  if (sent) steps.push({ step: name, where, ...sent });
  return sent;
}
/** Sends what must be refused; returns the error text, or null if it landed. */
const refused = (name, rpc, instructions, payer) =>
  step(name, rpc, instructions, payer).then(
    () => null,
    (error) => String(error.message),
  );
const UNAUTHORIZED = /"Custom":28673|custom program error: 0x7001/;

// Fresh wallets. The admin is also the reporter; the relayer pays for the
// creator's CreateIndex, as the Worker does; the outsider holds no role.
const [admin, relayer, creator, outsider] = await Promise.all([1, 2, 3, 4].map(() => generateKeyPairSigner()));
const id = 1;
const registry = await dm.registryPda(program);
const payer = await dm.payerPda(program);
const spec = await dm.specPda(program, id);
const board = await dm.boardPda(program, 0);
const state = await dm.statePda(program, id);
const levels = await dm.levelPagePda(program, id);

// Five made-up mints (32 bytes of 1, of 2, ...), in the byte order SetWeights wants, in slots 0..4 of page 0.
const mints = [
  "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi",
  "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR",
  "CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8",
  "GgBaCs3NCBuZN12kCJgAW63ydqohFkHEdfdEXBPzLHq",
  "LbUiWL3xVV8hTFYBVdbTNrpDo41NKS6o3LHHuDzjfcY",
].map((mint) => address(mint));
const slots = [0, 1, 2, 3, 4];
const refs = slots.map((slot) => [0, slot]);
const rule = '{"v":1,"universe":{"categories":["artificial-intelligence"]},"filter":{"sellable_min":5000,"pool_age_h_min":72},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}';
const USD = dm.PRICE_SCALE;
// A post must be newer than the last one on its slot, by a whole second.
let lastPublish = 0n;
async function stamp() {
  for (;;) {
    const t = BigInt(Math.floor(Date.now() / 1000) - 1);
    if (t > lastPublish || !o.send) return (lastPublish = t > lastPublish ? t : lastPublish);
    await wait(100);
  }
}
/** The second token's move: 0.4% of its $2. */
const UP = USD / 125n;
/** $1..$5, the second token up by `up` (in 1e-12 dollars), stamped now. */
const prices = async (up = 0n) => {
  const t = await stamp();
  return slots.map((slot, i) => [slot, USD * BigInt(i + 1) + (i === 1 ? up : 0n), 10, t]);
};
const sell = [2500, 2500, 2000, 2000, 1000];
const cap = [4000, 3000, 1500, 1000, 500];
const ephemeralRent = (size) => BigInt((size + 60) * 32);

const ix = {
  initRegistry: () => dm.initRegistry(program, { admin: admin.address, validator, guardian: ZERO_ADDRESS, reporters: [admin.address, ZERO_ADDRESS], maxPerCreator: 3 }),
  initPayer: () => dm.initPayer(program, { admin: admin.address, lamports: 10_000_000n, rollup: true }),
  createIndex: () => dm.createIndex(program, { payer: relayer.address, creator: creator.address, id, minN: 5, topN: 20, capBps: 2500, impactBps: 200, name: "e2e sector", rule }),
  setWeights: (epoch, weights, by = admin, emergency = false) => dm.setWeights(program, { reporter: by.address, id, epoch, emergency, weights }),
  initPage: (kind, n) => dm.initPage(program, { reporter: admin.address, kind, ...(kind === "indexState" ? { id: n } : { page: n }) }),
  setToken: (slot, mint) => dm.setToken(program, { reporter: admin.address, page: 0, slot, mint }),
  postPrices: (posts, by = admin) => dm.postPrices(program, { reporter: by.address, page: 0, posts }),
  reseed: () => dm.reseed(program, { reporter: admin.address, id, refs, pages: [0] }),
  updateLevel: () => dm.updateLevel(program, { id, pages: [0] }),
  scheduleCrank: () => dm.scheduleCrank(program, { reporter: admin.address, id, kind: "updateLevel", intervalSlots: 20n, remaining: 600n, nonce: 1, pages: [0] }),
  retire: () => dm.retireIndex(program, { signer: admin.address, id }),
  closeState: () => dm.closeState(program, { reporter: admin.address, id, pages: [0] }),
  closeIndex: () => dm.closeIndex(program, { signer: admin.address, id, rentTo: relayer.address }),
};
const weights1 = mints.map((mint, i) => [mint, sell[i], cap[i]]);
const weights2 = mints.map((mint) => [mint, 2000, 2000]);

if (!o.send) {
  console.log("(dry run: instructions are built for throwaway wallets)");
  await step("InitRegistry", l1, await ix.initRegistry(), admin);
  await step("InitPayer (delegates the payer)", l1, await ix.initPayer(), admin);
  await step("Fund the local rent pool", l1, transferInstruction(admin.address, await topUpRentPoolPda(), 50_000_000n), admin);
  await step("TopUp the payer", l1, await topUp(admin.address, payer, 100_000_000n), admin);
  await step("InitPage board 0 + levels 0", er, [await ix.initPage("tokenBoard", 0), await ix.initPage("levelBoard", 0)], admin);
  await step("CreateIndex (relayer pays, creator signs)", l1, await ix.createIndex(), relayer, [creator]);
  await step("SetWeights by an outsider (refused)", l1, await ix.setWeights(1, weights1, outsider), outsider);
  await step("SetWeights epoch 1", l1, await ix.setWeights(1, weights1), admin);
  await step("SetToken x5", er, await Promise.all(slots.map((slot, i) => ix.setToken(slot, mints[i]))), admin);
  await step("PostPrices by an outsider (refused)", er, await ix.postPrices(await prices(), outsider), outsider);
  await step("PostPrices + InitPage state", er, [await ix.postPrices(await prices()), await ix.initPage("indexState", id)], admin);
  await step("Reseed", er, await ix.reseed(), admin);
  await step("PostPrices (+0.4% on the second) + UpdateLevel", er, [await ix.postPrices(await prices(UP)), await ix.updateLevel()], admin);
  await step("ScheduleCrank UpdateLevel every 20 slots, 600 runs", er, await ix.scheduleCrank(), admin);
  await step("SetWeights epoch 2 (emergency)", l1, await ix.setWeights(2, weights2, admin, true), admin);
  await step("PostPrices + Reseed at the new weights", er, [await ix.postPrices(await prices(UP)), await ix.reseed()], admin);
  await step("RetireIndex", l1, await ix.retire(), admin);
  await step("CloseState", er, await ix.closeState(), admin);
  await step("CloseIndex (rent to the relayer)", l1, await ix.closeIndex(), admin);
  console.log("\ndry run: nothing was sent");
  process.exit(0);
}

const lamportsOf = async (rpc, account) => (await accountBytes(rpc, account))?.lamports ?? null;
const decoded = async (rpc, account, decode) => {
  const bytes = await accountBytes(rpc, account);
  return bytes ? { owner: bytes.owner, ...decode(bytes.data) } : null;
};
const levelOf = async () => {
  const page = await accountBytes(er, levels);
  return page ? dm.decodeLevelBoard(page.data).slots[dm.slotOf(id)] : null;
};

// 0. Wallets.
for (const [wallet, sol] of [[admin, 20n], [relayer, 2n], [outsider, 1n]]) {
  const signature = await l1.requestAirdrop(wallet.address, lamports(sol * 1_000_000_000n)).send();
  await until("the airdrop", async () => (await l1.getSignatureStatuses([signature]).send()).value[0]?.confirmationStatus);
}
if (await accountBytes(l1, registry)) throw new Error(`the program at ${program} is already initialised; this run wants a fresh one`);

// 1. Registry and payer on Solana; the payer is delegated on creation.
await step("InitRegistry", l1, await ix.initRegistry(), admin);
const reg = await decoded(l1, registry, dm.decodeRegistry);
check("registry on Solana in rollup mode", reg?.owner === program && reg.rollup && reg.validator === validator && reg.indexCount === 0);
await step("InitPayer (delegates the payer)", l1, await ix.initPayer(), admin);
check("payer is delegated on Solana", (await accountBytes(l1, payer))?.owner === DELEGATION_PROGRAM_ID);
const cloned = await until("the payer in the rollup", async () => (await accountBytes(er, payer))?.owner === program);
check("the rollup sees the payer as the program's", !cloned.timedOut, `${cloned.ms} ms`);

// 2. The payer's first top-up (07-rollup-findings rule 1).
const unfunded = await lamportsOf(er, payer);
await step("Fund the local rent pool", l1, transferInstruction(admin.address, await topUpRentPoolPda(), 50_000_000n), admin);
await step("TopUp the payer", l1, await topUp(admin.address, payer, 100_000_000n), admin);
const funded = await until("the top-up in the rollup", async () => (await lamportsOf(er, payer)) >= unfunded + 100_000_000n);
check("top-up from Solana reaches the payer in the rollup", !funded.timedOut, `${funded.ms} ms`);

// 3. Rollup-only pages, sponsored by the payer.
const beforePages = await lamportsOf(er, payer);
await step("InitPage board 0 + levels 0", er, [await ix.initPage("tokenBoard", 0), await ix.initPage("levelBoard", 0)], admin);
check("board and level pages exist in the rollup", (await accountBytes(er, board))?.owner === program && (await accountBytes(er, levels))?.owner === program);
check("neither exists on Solana", (await accountBytes(l1, board)) === null && (await accountBytes(l1, levels)) === null);
const rent = ephemeralRent(dm.LAYOUT.TokenBoard.size) + ephemeralRent(dm.LAYOUT.LevelBoard.size);
const paid = beforePages - (await lamportsOf(er, payer));
check("the payer paid exactly the ephemeral rent of both pages", paid === rent, `${paid} lamports, (len + 60) * 32 says ${rent}`);

// 4. A creator publishes a rule; the relayer pays.
await step("CreateIndex (relayer pays, creator signs)", l1, await ix.createIndex(), relayer, [creator]);
let s = await decoded(l1, spec, dm.decodeSpec);
check("IndexSpec on Solana: a draft by the creator, paid by the relayer", s?.statusName === "draft" && s.creator === creator.address && s.payer === relayer.address && s.rule === rule && s.epoch === 0);
check("registry counts it", (await decoded(l1, registry, dm.decodeRegistry))?.indexCount === 1);

// 5. A refusal on Solana: weights from a wallet that is not a reporter.
const noRole = await refused("SetWeights by an outsider", l1, await ix.setWeights(1, weights1, outsider), outsider);
check("SetWeights from a non-reporter is refused (Unauthorized)", noRole && UNAUTHORIZED.test(noRole), noRole?.split("\n")[0] ?? "it landed");
s = await decoded(l1, spec, dm.decodeSpec);
check("the refused weights changed nothing", s?.statusName === "draft" && s.epoch === 0 && s.n === 0);

// 6. Weights on Solana.
await step("SetWeights epoch 1", l1, await ix.setWeights(1, weights1), admin);
s = await decoded(l1, spec, dm.decodeSpec);
check("spec active at epoch 1 with both weight columns", s?.statusName === "active" && s.epoch === 1 && s.constituents.every((c, i) => c.mint === mints[i] && c.wSellBps === sell[i] && c.wCapBps === cap[i]));

// 7. Prices, state and the first level in the rollup.
await step("SetToken x5", er, await Promise.all(slots.map((slot, i) => ix.setToken(slot, mints[i]))), admin);
const noPost = await refused("PostPrices by an outsider", er, await ix.postPrices(await prices(), outsider), outsider);
check("PostPrices from a non-reporter is refused in the rollup (Unauthorized)", noPost && UNAUTHORIZED.test(noPost), noPost?.split("\n")[0] ?? "it landed");
const named = dm.decodeTokenBoard((await accountBytes(er, board)).data).slots.slice(0, 5);
check("the refused post priced nothing", named.every((slot, i) => slot.mint === mints[i] && slot.price === 0n && slot.seq === 0n));
const seen = await until("the active spec in the rollup", async () => (await decoded(er, spec, dm.decodeSpec))?.epoch === 1);
check("the rollup reads the IndexSpec from Solana", !seen.timedOut, `${seen.ms} ms`);
await step("PostPrices + InitPage state", er, [await ix.postPrices(await prices()), await ix.initPage("indexState", id)], admin);
await step("Reseed", er, await ix.reseed(), admin);
let st = await decoded(er, state, dm.decodeIndexState);
check("state in the rollup at epoch 1, weights summing to 1e9 each", st?.epoch === 1 && st.n === 5 && st.constituents.reduce((a, c) => a + c.dwSell, 0) === 1e9 && st.constituents.reduce((a, c) => a + c.dwCap, 0) === 1e9);
let level = await levelOf();
check("a new index starts at 1,000 on both weightings", level?.level === dm.BASE_LEVEL && level.capLevel === dm.BASE_LEVEL, `${level?.level} / ${level?.capLevel}`);

// 8. A price moves; the level is arithmetic on the board.
await step("PostPrices (+0.4% on the second) + UpdateLevel", er, [await ix.postPrices(await prices(UP)), await ix.updateLevel()], admin);
level = await levelOf();
// 1,000 * (1 + 25% * 0.4%) and 1,000 * (1 + 30% * 0.4%), to the atom.
check("sellable level 1,001.000000, cap-weighted 1,001.200000", level?.level === 1_001_000_000n && level.capLevel === 1_001_200_000n, `${level?.level} / ${level?.capLevel}`);
const read = dm.readLevel(dm.decodeLevelBoard((await accountBytes(er, levels)).data), id, BigInt(Math.floor(Date.now() / 1000)), 30, 200);
check("a consumer's read passes its checks", !("refused" in read), "refused" in read ? read.refused : "");

// 9. The crank (optional) or the manual path.
const seqBefore = (await levelOf()).seq;
await step("ScheduleCrank UpdateLevel every 20 slots, 600 runs", er, await ix.scheduleCrank(), admin);
const crank = await until("a crank run", async () => (await levelOf()).seq > seqBefore, 20_000);
if (crank.timedOut) {
  console.log("NOTE  no crank ran UpdateLevel within 20 s: no Hydra cranker on this stack? Taking the manual path.");
  if (requireCrank) check("the Hydra crank ran UpdateLevel by itself", false, "--require-crank");
  await step("UpdateLevel by hand (the manual path)", er, await ix.updateLevel(), admin);
  check("UpdateLevel by hand moves the level's sequence", (await levelOf()).seq > seqBefore);
} else {
  check("the Hydra crank ran UpdateLevel by itself", true, `${crank.ms} ms`);
}

// 10. A rebalance: the level does not move, to the atom.
await step("PostPrices (unchanged) + UpdateLevel", er, [await ix.postPrices(await prices(UP)), await ix.updateLevel()], admin);
const before = await levelOf();
await step("SetWeights epoch 2 (emergency)", l1, await ix.setWeights(2, weights2, admin, true), admin);
check("spec at epoch 2 on Solana", (await decoded(l1, spec, dm.decodeSpec))?.epoch === 2);
const seen2 = await until("epoch 2 in the rollup", async () => (await decoded(er, spec, dm.decodeSpec))?.epoch === 2);
check("the rollup sees the new weights", !seen2.timedOut, `${seen2.ms} ms`);
await step("PostPrices (unchanged) + Reseed at the new weights", er, [await ix.postPrices(await prices(UP)), await ix.reseed()], admin);
const after = await levelOf();
check("continuous across the rebalance: level and twin unchanged", after?.level === before.level && after.capLevel === before.capLevel && after.epoch === 2, `${before.level} -> ${after?.level}, ${before.capLevel} -> ${after?.capLevel}`);
st = await decoded(er, state, dm.decodeIndexState);
check("state carries the new weights", st?.epoch === 2 && st.constituents.every((c) => c.dwSell === 200_000_000 && c.dwCap === 200_000_000));

// 11. Nothing derived from prices reaches Solana.
check("no board, state or level page on Solana", (await accountBytes(l1, board)) === null && (await accountBytes(l1, state)) === null && (await accountBytes(l1, levels)) === null);
check("payer still delegated: nothing was committed or handed back", (await accountBytes(l1, payer))?.owner === DELEGATION_PROGRAM_ID);

// 12. End of life: retire on Solana, close the state in the rollup, close the spec.
await step("RetireIndex", l1, await ix.retire(), admin);
check("spec retired on Solana", (await decoded(l1, spec, dm.decodeSpec))?.statusName === "retired");
const retired = await until("the retirement in the rollup", async () => (await decoded(er, spec, dm.decodeSpec))?.statusName === "retired");
check("the rollup sees the retirement", !retired.timedOut, `${retired.ms} ms`);
await step("CloseState", er, await ix.closeState(), admin);
check("state closed in the rollup", (await accountBytes(er, state)) === null);
check("level slot cleared: readers find no level", (await levelOf())?.seq === 0n);
const relayerBefore = await lamportsOf(l1, relayer.address);
const specRent = await lamportsOf(l1, spec);
await step("CloseIndex (rent to the relayer)", l1, await ix.closeIndex(), admin);
check("spec closed on Solana", (await accountBytes(l1, spec)) === null);
check("its rent went back to the relayer that paid it", (await lamportsOf(l1, relayer.address)) === relayerBefore + specRent, `${specRent} lamports`);
check("registry still counts one index ever published", (await decoded(l1, registry, dm.decodeRegistry))?.indexCount === 1);

const failed = results.filter((x) => !x.pass);
if (o.out) writeFileSync(o.out, JSON.stringify({ l1: o.l1, er: o.er, program, validator, steps, results }, (_, v) => (typeof v === "bigint" ? v.toString() : v), 2));
console.log(`\n${results.length - failed.length} of ${results.length} checks passed`);
process.exit(failed.length ? 1 : 0);
