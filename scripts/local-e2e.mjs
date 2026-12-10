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
//   ../rollup-kit/scripts/local-rollup.sh "$ID=<dir>/depthmark.so@<authority keypair>" -- \
//     node scripts/local-e2e.mjs --program "$ID" --authority <authority keypair> --send
//
// InitRegistry takes only the program's upgrade authority, so the program is
// loaded as an upgradeable program whose authority is another throwaway
// keypair (`<id>=<so>@<file>`); the script signs as that key, the admin. A
// program loaded as `<id>=<so>` has upgrades disabled and refuses every init.
//
// local-rollup.sh starts a local Solana validator (127.0.0.1:8899, with
// MagicBlock's delegation, Hydra and ephemeral SPL programs) and a local
// MagicBlock rollup (127.0.0.1:7799, identity mAGicPQ...), runs the
// command and removes both. Without --send this script builds and prints
// every instruction with throwaway keys and sends nothing.
//
// Local services needed beyond those two validators:
//   * None for the checks that must pass.
//   * Hydra's cranker (LOCAL_ROLLUP_CRANKER=1), for the checks of what a
//     crank does once it exists: that it runs UpdateLevel by itself, once an
//     interval, and that the crank a rebalance replaced stops running. If
//     the level does not move within 20 s the script says so and takes the
//     manual path: it sends UpdateLevel itself, which anyone may do (a crank
//     only saves the transaction). --require-crank makes a crank that never
//     runs a failure. Creating and cancelling cranks is checked either way.
//   * Not the query filtering service on 6699 (nothing in Depthmark is
//     private) and not a VRF oracle (nothing is random).
//
// No post-commit action to retry by hand: Depthmark never commits. Its
// only delegated account is the fee payer and no instruction schedules a
// commit or an action, so the script checks the opposite: after all the
// rollup work, nothing derived from prices exists on Solana.
import { writeFileSync } from "node:fs";
import { address, generateKeyPairSigner, getAddressDecoder, lamports } from "@solana/kit";
import { DELEGATION_PROGRAM_ID, topUp, topUpRentPoolPda, transferInstruction, ZERO_ADDRESS } from "rollup-kit-web";
import { accountBytes, banner, loadSigner, options, rpcFor, send } from "rollup-kit-web/scripts";

import * as dm from "../clients/depthmark/dist/index.js";

const LOCAL_VALIDATOR = "mAGicPQYBMvcYveUZA5F5UNNwyHvfYh5xkLS2Fr1mev";
const o = options({ program: process.env.DEPTHMARK_PROGRAM_ID ?? dm.PLACEHOLDER_PROGRAM_ID, out: "", authority: "" });
// Only what is named on the command line: never an endpoint from the environment.
o.l1 = o.get("l1") ? o.l1 : "http://127.0.0.1:8899";
o.er = o.get("er") ? o.er : "http://127.0.0.1:7799";
o.validator ??= LOCAL_VALIDATOR;
const isLocal = (url) => /^https?:\/\/(127\.0\.0\.1|localhost)(:\d+)?(\/|$)/.test(url);
if (!isLocal(o.l1) || !isLocal(o.er)) throw new Error(`local-e2e runs against local validators only, not ${o.l1} and ${o.er}`);
banner(o, "depthmark end to end on a local rollup");
if (o.send && o.program === dm.PLACEHOLDER_PROGRAM_ID) throw new Error("--program <id>: the id the program was built and loaded with");
if (o.send && !o.authority) throw new Error("--authority <keypair file>: the upgrade authority the program was loaded with (<id>=<so>@<file>)");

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
/** Sends what must be refused; returns send()'s error (`code` the custom error, a number), or null if it landed. */
const refused = (name, rpc, instructions, payer) =>
  step(name, rpc, instructions, payer).then(
    () => null,
    (error) => error,
  );
const firstLine = (error) => (error ? String(error.message).split("\n")[0] : "it landed");
const UNAUTHORIZED = 0x7001;
const MISSING_PAGE = 0x7012;
/** rollup-kit's Unauthorized: require_upgrade_authority's answer to another key. */
const KIT_UNAUTHORIZED = 0x6b04;

// Fresh wallets. The admin is the program's upgrade authority (a throwaway
// file in a run, a fresh key in a dry run) and also the reporter; the
// relayer pays for the creator's CreateIndex, as the Worker does; the
// outsider holds no role.
const admin = o.send ? await loadSigner(o.authority) : await generateKeyPairSigner();
const [relayer, creator, outsider] = await Promise.all([1, 2, 3].map(() => generateKeyPairSigner()));
const id = 1;
const registry = await dm.registryPda(program);
const payer = await dm.payerPda(program);
const spec = await dm.specPda(program, id);
const board = await dm.boardPda(program, 0);
const board1 = await dm.boardPda(program, 1);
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
// Where the constituents are: page 0 until the rebalance, page 1 after it.
const refs = (page) => slots.map((slot) => [page, slot]);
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
/** The service's crank periods (services/depthmarkd/src/run.rs): Roll a day and an hour of 50 ms slots. */
const ROLL_EVERY_SLOTS = ((86_400 + 3_600) * 1_000) / 50;
/** How often the service looks at the payer's balance and tops it up (run.rs TOPUP_EVERY). */
const TOPUP_EVERY_MS = 60_000;

const ix = {
  initRegistry: (by = admin) => dm.initRegistry(program, { admin: by.address, validator, guardian: ZERO_ADDRESS, reporters: [admin.address, ZERO_ADDRESS], maxPerCreator: 3 }),
  initPayer: () => dm.initPayer(program, { admin: admin.address, lamports: 10_000_000n, rollup: true }),
  createIndex: () => dm.createIndex(program, { payer: relayer.address, creator: creator.address, id, minN: 5, topN: 20, capBps: 2500, impactBps: 200, name: "e2e sector", rule }),
  setWeights: (epoch, weights, by = admin, emergency = false) => dm.setWeights(program, { reporter: by.address, id, epoch, emergency, weights }),
  initPage: (kind, n) => dm.initPage(program, { reporter: admin.address, kind, ...(kind === "indexState" ? { id: n } : { page: n }) }),
  setToken: (slot, mint, page = 0) => dm.setToken(program, { reporter: admin.address, page, slot, mint }),
  postPrices: (posts, by = admin, page = 0) => dm.postPrices(program, { reporter: by.address, page, posts }),
  reseed: (page, pages) => dm.reseed(program, { reporter: admin.address, id, refs: refs(page), pages }),
  updateLevel: (pages = [0]) => dm.updateLevel(program, { id, pages }),
  scheduleCrank: (kind, intervalSlots, remaining, nonce, pages) => dm.scheduleCrank(program, { reporter: admin.address, id, kind, intervalSlots, remaining, nonce, pages }),
  cancelCrank: (kind, nonce) => dm.cancelCrank(program, { reporter: admin.address, id, kind, nonce }),
  retire: () => dm.retireIndex(program, { signer: admin.address, id }),
  closeState: (pages) => dm.closeState(program, { reporter: admin.address, id, pages }),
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
  await step("Reseed", er, await ix.reseed(0, [0]), admin);
  await step("PostPrices (+0.4% on the second) + UpdateLevel", er, [await ix.postPrices(await prices(UP)), await ix.updateLevel()], admin);
  await step("ScheduleCrank UpdateLevel every 20 slots, 600 runs", er, await ix.scheduleCrank("updateLevel", 20n, 600n, 1, [0]), admin);
  await step("InitPage board 1 + SetToken x5 on page 1", er, [await ix.initPage("tokenBoard", 1), ...(await Promise.all(slots.map((slot, i) => ix.setToken(slot, mints[i], 1))))], admin);
  await step("SetWeights epoch 2 (emergency)", l1, await ix.setWeights(2, weights2, admin, true), admin);
  await step("PostPrices on pages 0 and 1 + Reseed onto page 1", er, [await ix.postPrices(await prices(UP)), await ix.postPrices(await prices(UP), admin, 1), await ix.reseed(1, [1, 0])], admin);
  await step("UpdateLevel over the old crank's pages (refused)", er, await ix.updateLevel([0]), admin);
  await step("ScheduleCrank UpdateLevel on page 1 + Roll", er, [await ix.scheduleCrank("updateLevel", 20n, 600n, 2, [1]), await ix.scheduleCrank("roll", BigInt(ROLL_EVERY_SLOTS), 0n, 2, [1])], admin);
  await step("CancelCrank the replaced crank", er, await ix.cancelCrank("updateLevel", 1), admin);
  await step("RetireIndex", l1, await ix.retire(), admin);
  await step("CancelCrank both cranks of the retired index", er, [await ix.cancelCrank("updateLevel", 2), await ix.cancelCrank("roll", 2)], admin);
  await step("CloseState", er, await ix.closeState([1]), admin);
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
const slotNow = async () => Number(await er.getSlot({ commitment: "confirmed" }).send());
/** The rollup slot a transaction landed in. */
const slotOfTx = async (signature) => Number((await er.getTransaction(signature, { commitment: "confirmed", maxSupportedTransactionVersion: 0 }).send())?.slot ?? -1);
const u64 = (data, offset) => Number(new DataView(data.buffer, data.byteOffset, data.byteLength).getBigUint64(offset, true));
/** A Hydra crank's header (hydra-api 0.2.2 `state::Crank`). */
async function crankOf(crank) {
  const a = await accountBytes(er, crank);
  if (!a) return null;
  return { owner: a.owner, size: a.data.length, authority: getAddressDecoder().decode(a.data.slice(0, 32)), nextExec: u64(a.data, 64), interval: u64(a.data, 72), executed: u64(a.data, 96) };
}
/** What Hydra's cranker says about the cranks it holds back after repeated failures. */
const crankerHealth = () =>
  fetch("http://127.0.0.1:9797/healthz")
    .then((response) => response.json())
    .catch(() => null);

// 0. Wallets.
for (const [wallet, sol] of [[admin, 20n], [relayer, 2n], [outsider, 1n]]) {
  const signature = await l1.requestAirdrop(wallet.address, lamports(sol * 1_000_000_000n)).send();
  await until("the airdrop", async () => (await l1.getSignatureStatuses([signature]).send()).value[0]?.confirmationStatus);
}
if (await accountBytes(l1, registry)) throw new Error(`the program at ${program} is already initialised; this run wants a fresh one`);
const clock = { slot: await slotNow(), at: Date.now() };

// 1. Registry and payer on Solana; the payer is delegated on creation.
// Only the upgrade authority inits: a fresh deploy cannot be taken first.
const squatted = await refused("InitRegistry by a wallet that is not the upgrade authority", l1, await ix.initRegistry(outsider), outsider);
check("InitRegistry by anyone but the upgrade authority is refused (rollup-kit Unauthorized, 0x6b04)", squatted?.code === KIT_UNAUTHORIZED, firstLine(squatted));
check("the refused InitRegistry created nothing", (await accountBytes(l1, registry)) === null);
await step("InitRegistry", l1, await ix.initRegistry(), admin);
const reg = await decoded(l1, registry, dm.decodeRegistry);
check("registry on Solana in rollup mode", reg?.owner === program && reg.rollup && reg.validator === validator && reg.indexCount === 0);
await step("InitPayer (delegates the payer)", l1, await ix.initPayer(), admin);
check("payer is delegated on Solana", (await accountBytes(l1, payer))?.owner === DELEGATION_PROGRAM_ID);
const cloned = await until("the payer in the rollup", async () => (await accountBytes(er, payer))?.owner === program);
check("the rollup sees the payer as the program's", !cloned.timedOut, `${cloned.ms} ms`);

// 2. The payer's first top-up (07-rollup-findings rule 1). The service
// looks at the payer once a minute and sends another top-up when it is
// still low, so one that has not landed by then is sent twice.
const unfunded = await lamportsOf(er, payer);
await step("Fund the local rent pool", l1, transferInstruction(admin.address, await topUpRentPoolPda(), 50_000_000n), admin);
const sentAt = Date.now();
const topped = await step("TopUp the payer", l1, await topUp(admin.address, payer, 100_000_000n), admin);
const funded = await until("the top-up in the rollup", async () => (await lamportsOf(er, payer)) >= unfunded + 100_000_000n);
check("top-up from Solana reaches the payer in the rollup", !funded.timedOut, `${funded.ms} ms`);
const landed = Date.now() - sentAt;
check("the top-up lands before the service's next look at the payer, so it is not sent twice", !funded.timedOut && landed < TOPUP_EVERY_MS, `${landed} ms from send (${topped.ms} ms to confirm on Solana), the service looks every ${TOPUP_EVERY_MS / 1000} s`);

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
check("SetWeights from a non-reporter is refused (Unauthorized)", noRole?.code === UNAUTHORIZED, firstLine(noRole));
s = await decoded(l1, spec, dm.decodeSpec);
check("the refused weights changed nothing", s?.statusName === "draft" && s.epoch === 0 && s.n === 0);

// 6. Weights on Solana.
await step("SetWeights epoch 1", l1, await ix.setWeights(1, weights1), admin);
s = await decoded(l1, spec, dm.decodeSpec);
check("spec active at epoch 1 with both weight columns", s?.statusName === "active" && s.epoch === 1 && s.constituents.every((c, i) => c.mint === mints[i] && c.wSellBps === sell[i] && c.wCapBps === cap[i]));

// 7. Prices, state and the first level in the rollup.
await step("SetToken x5", er, await Promise.all(slots.map((slot, i) => ix.setToken(slot, mints[i]))), admin);
const noPost = await refused("PostPrices by an outsider", er, await ix.postPrices(await prices(), outsider), outsider);
check("PostPrices from a non-reporter is refused in the rollup (Unauthorized)", noPost?.code === UNAUTHORIZED, firstLine(noPost));
const named = dm.decodeTokenBoard((await accountBytes(er, board)).data).slots.slice(0, 5);
check("the refused post priced nothing", named.every((slot, i) => slot.mint === mints[i] && slot.price === 0n && slot.seq === 0n));
const seen = await until("the active spec in the rollup", async () => (await decoded(er, spec, dm.decodeSpec))?.epoch === 1);
check("the rollup reads the IndexSpec from Solana", !seen.timedOut, `${seen.ms} ms`);
const beforeState = await lamportsOf(er, payer);
await step("PostPrices + InitPage state", er, [await ix.postPrices(await prices()), await ix.initPage("indexState", id)], admin);
const statePaid = beforeState - (await lamportsOf(er, payer));
check("the payer paid exactly the state's ephemeral rent", statePaid === ephemeralRent(dm.LAYOUT.IndexState.size), `${statePaid} lamports`);
await step("Reseed", er, await ix.reseed(0, [0]), admin);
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

// 9. The crank: an ephemeral account under Hydra, paid by the payer, its
// first run one interval after it is made (or the manual path).
const crank1 = await dm.crankPda(program, dm.CRANK_KIND.updateLevel, id, 1);
const seqBefore = (await levelOf()).seq;
const beforeCrank = await lamportsOf(er, payer);
const scheduled = await step("ScheduleCrank UpdateLevel every 20 slots, 600 runs", er, await ix.scheduleCrank("updateLevel", 20n, 600n, 1, [0]), admin);
const scheduledAt = await slotOfTx(scheduled.signature);
const c1 = await crankOf(crank1);
check("the crank is in the rollup, Hydra's, with the payer as its authority", c1?.owner === dm.HYDRA_PROGRAM_ID && c1.authority === payer, `${c1?.size} bytes, authority ${c1?.authority}`);
const crankRent = ephemeralRent(c1?.size ?? 0);
check("the payer paid exactly the crank's ephemeral rent", beforeCrank - (await lamportsOf(er, payer)) === crankRent, `${beforeCrank - (await lamportsOf(er, payer))} lamports, (len + 60) * 32 says ${crankRent}`);
check("its first run is one interval after the slot it was made in", c1?.nextExec === scheduledAt + 20 && c1.executed === 0, `made in slot ${scheduledAt}, first run at ${c1?.nextExec}`);
const crank = await until("a crank run", async () => (await levelOf()).seq > seqBefore, 20_000);
const cranked = !crank.timedOut;
if (!cranked) {
  console.log("NOTE  no crank ran UpdateLevel within 20 s: no Hydra cranker on this stack? Taking the manual path.");
  if (requireCrank) check("the Hydra crank ran UpdateLevel by itself", false, "--require-crank");
  await step("UpdateLevel by hand (the manual path)", er, await ix.updateLevel(), admin);
  check("UpdateLevel by hand moves the level's sequence", (await levelOf()).seq > seqBefore);
} else {
  check("the Hydra crank ran UpdateLevel by itself", true, `${crank.ms} ms`);
  await wait(3_000);
  const [ran, at] = [await crankOf(crank1), await slotNow()];
  // Due at the first run and every 20 slots after it, never more often.
  const due = Math.floor((at - (scheduledAt + 20)) / 20) + 1;
  check("it runs once an interval, not once a slot", ran.executed >= 1 && ran.executed <= due, `${ran.executed} runs by slot ${at}, ${due} due`);
}

// 10. A rebalance that moves the index to another board page: the level
// does not move, to the atom, and the old crank cannot follow it.
await step("InitPage board 1 + SetToken x5 on page 1", er, [await ix.initPage("tokenBoard", 1), ...(await Promise.all(slots.map((slot, i) => ix.setToken(slot, mints[i], 1))))], admin);
await step("PostPrices (unchanged) + UpdateLevel", er, [await ix.postPrices(await prices(UP)), await ix.updateLevel()], admin);
const before = await levelOf();
await step("SetWeights epoch 2 (emergency)", l1, await ix.setWeights(2, weights2, admin, true), admin);
check("spec at epoch 2 on Solana", (await decoded(l1, spec, dm.decodeSpec))?.epoch === 2);
const seen2 = await until("epoch 2 in the rollup", async () => (await decoded(er, spec, dm.decodeSpec))?.epoch === 2);
check("the rollup sees the new weights", !seen2.timedOut, `${seen2.ms} ms`);
await step("PostPrices on pages 0 and 1 + Reseed onto page 1", er, [await ix.postPrices(await prices(UP)), await ix.postPrices(await prices(UP), admin, 1), await ix.reseed(1, [1, 0])], admin);
const after = await levelOf();
check("continuous across the rebalance: level and twin unchanged", after?.level === before.level && after.capLevel === before.capLevel && after.epoch === 2, `${before.level} -> ${after?.level}, ${before.capLevel} -> ${after?.capLevel}`);
st = await decoded(er, state, dm.decodeIndexState);
check("state carries the new weights", st?.epoch === 2 && st.constituents.every((c) => c.dwSell === 200_000_000 && c.dwCap === 200_000_000));
check("and draws from page 1 now", st?.constituents.every((c) => c.page === 1));
const stale = await refused("UpdateLevel over the old crank's pages", er, await ix.updateLevel([0]), admin);
check("UpdateLevel over the replaced crank's pages is refused (MissingPage)", stale?.code === MISSING_PAGE, firstLine(stale));
if (cranked) {
  const [was, wasAt] = [await crankOf(crank1), await slotNow()];
  await wait(3_000);
  const [now, nowAt] = [await crankOf(crank1), await slotNow()];
  check("the replaced crank stopped running: Hydra keeps it due and it fails", now.executed === was.executed && now.nextExec < nowAt, `${now.executed} runs, due since slot ${now.nextExec}, slots ${wasAt} to ${nowAt}`);
}
const crank2 = await dm.crankPda(program, dm.CRANK_KIND.updateLevel, id, 2);
const roll2 = await dm.crankPda(program, dm.CRANK_KIND.roll, id, 2);
const seqOnPage1 = (await levelOf()).seq;
const rescheduled = await step("ScheduleCrank UpdateLevel on page 1 + Roll", er, [await ix.scheduleCrank("updateLevel", 20n, 600n, 2, [1]), await ix.scheduleCrank("roll", BigInt(ROLL_EVERY_SLOTS), 0n, 2, [1])], admin);
const rescheduledAt = await slotOfTx(rescheduled.signature);
const r2 = await crankOf(roll2);
check("a Roll crank's first run is a day and an hour of slots away (Roll refuses less than a day)", r2?.owner === dm.HYDRA_PROGRAM_ID && r2.nextExec === rescheduledAt + ROLL_EVERY_SLOTS && r2.authority === payer, `first run at slot ${r2?.nextExec}`);
if (cranked) {
  const moved = await until("the new crank's run", async () => (await levelOf()).seq > seqOnPage1, 20_000);
  check("the new crank runs UpdateLevel over page 1", !moved.timedOut, `${moved.ms} ms`);
}
const health = await crankerHealth();
if (health) console.log(`NOTE  Hydra's cranker holds back ${health.parked_now} crank(s) after repeated failures (/healthz parked_now)`);
const beforeCancel = await lamportsOf(er, payer);
await step("CancelCrank the replaced crank", er, await ix.cancelCrank("updateLevel", 1), admin);
check("the replaced crank is gone", (await accountBytes(er, crank1)) === null);
check("its rent went back to the payer", (await lamportsOf(er, payer)) - beforeCancel === crankRent, `${(await lamportsOf(er, payer)) - beforeCancel} lamports`);

// 11. Nothing derived from prices reaches Solana.
check("no board, state or level page on Solana", (await accountBytes(l1, board)) === null && (await accountBytes(l1, board1)) === null && (await accountBytes(l1, state)) === null && (await accountBytes(l1, levels)) === null);
check("payer still delegated: nothing was committed or handed back", (await accountBytes(l1, payer))?.owner === DELEGATION_PROGRAM_ID);

// 12. End of life: retire on Solana, cancel the index's cranks and close
// its state in the rollup, close the spec.
await step("RetireIndex", l1, await ix.retire(), admin);
check("spec retired on Solana", (await decoded(l1, spec, dm.decodeSpec))?.statusName === "retired");
const retired = await until("the retirement in the rollup", async () => (await decoded(er, spec, dm.decodeSpec))?.statusName === "retired");
check("the rollup sees the retirement", !retired.timedOut, `${retired.ms} ms`);
const cranksRent = ephemeralRent((await crankOf(crank2)).size) + ephemeralRent(r2.size);
const beforeRetiredCancel = await lamportsOf(er, payer);
await step("CancelCrank both cranks of the retired index", er, [await ix.cancelCrank("updateLevel", 2), await ix.cancelCrank("roll", 2)], admin);
check("the retired index's cranks are gone, their rent back with the payer", (await accountBytes(er, crank2)) === null && (await accountBytes(er, roll2)) === null && (await lamportsOf(er, payer)) - beforeRetiredCancel === cranksRent, `${(await lamportsOf(er, payer)) - beforeRetiredCancel} lamports`);
const beforeClose = await lamportsOf(er, payer);
await step("CloseState", er, await ix.closeState([1]), admin);
check("state closed in the rollup", (await accountBytes(er, state)) === null);
check("its rent went back to the payer as well", (await lamportsOf(er, payer)) - beforeClose === ephemeralRent(dm.LAYOUT.IndexState.size), `${(await lamportsOf(er, payer)) - beforeClose} lamports`);
check("level slot cleared: readers find no level", (await levelOf())?.seq === 0n);
const relayerBefore = await lamportsOf(l1, relayer.address);
const specRent = await lamportsOf(l1, spec);
await step("CloseIndex (rent to the relayer)", l1, await ix.closeIndex(), admin);
check("spec closed on Solana", (await accountBytes(l1, spec)) === null);
check("its rent went back to the relayer that paid it", (await lamportsOf(l1, relayer.address)) === relayerBefore + specRent, `${specRent} lamports`);
check("registry still counts one index ever published", (await decoded(l1, registry, dm.decodeRegistry))?.indexCount === 1);

const slotMs = (Date.now() - clock.at) / ((await slotNow()) - clock.slot);
console.log(`NOTE  rollup slot time over the run: ${slotMs.toFixed(2)} ms`);
const failed = results.filter((x) => !x.pass);
if (o.out) writeFileSync(o.out, JSON.stringify({ l1: o.l1, er: o.er, program, validator, slotMs, steps, results }, (_, v) => (typeof v === "bigint" ? v.toString() : v), 2));
console.log(`\n${results.length - failed.length} of ${results.length} checks passed`);
process.exit(failed.length ? 1 : 0);
