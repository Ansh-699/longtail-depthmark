#!/usr/bin/env node
// Initialises a deployed program: the registry and the payer on Solana,
// the payer's first top-up, then the first token board page and level page
// in the rollup, each at a fresh nonce the payer keeps (an address someone
// funded is refused with AddressTaken and the next nonce is tried).
//
//   node scripts/init.mjs --validator <validator> --reporter <address> [--guardian <address>] [--send]
//
// Without --validator the program is initialised in local mode (a test
// validator, no rollup). The keypair is the admin and must be the program's
// upgrade authority (InitRegistry checks the ProgramData account, which the
// client passes); for the pages it must also be a reporter: pass its own
// address as --reporter for a first run.
//
// In rollup mode the delegated payer sponsors every rollup-only page and
// crank. A delegated account holding little more than its rent cannot pay
// (a commit from such a payer fails with InsufficientFundsForRent on a real
// local rollup), so the script tops it up from the admin's wallet with
// MagicBlock's delegated lamports transfer before the first page, and
// waits for the lamports to arrive in the rollup. depthmarkd keeps it
// funded after that (PAYER_MIN_SOL, PAYER_TOPUP_SOL).
import { address } from "@solana/kit";
import { fetchAccounts, topUp, topUpRentPoolPda, transferInstruction, withFreshNonce, ZERO_ADDRESS } from "rollup-kit-web";

import { dm, setup } from "./lib.mjs";

const { o, program, signer, rollup, run, l1, er } = await setup("init", { reporter: "", guardian: "", "payer-lamports": "100000000", "topup-lamports": "100000000" });
const admin = signer.address;
const reporter = o.reporter ? address(o.reporter) : admin;
const roles = { guardian: o.guardian ? address(o.guardian) : ZERO_ADDRESS, reporters: [reporter, ZERO_ADDRESS], maxPerCreator: 3 };
const payer = await dm.payerPda(program);
// A fresh local validator starts with the ephemeral SPL program's rent pool empty.
const local = /127\.0\.0\.1|localhost/.test(o.l1);

await run("l1", "InitRegistry", await dm.initRegistry(program, { admin, validator: rollup ? address(o.validator) : undefined, ...roles }));
// What the payer takes into the rollup to sponsor pages and cranks.
await run("l1", "InitPayer", await dm.initPayer(program, { admin, lamports: o["payer-lamports"], rollup }));
if (rollup) {
  const amount = BigInt(o["topup-lamports"]);
  const before = o.send ? ((await fetchAccounts(er(), [payer]))[0]?.lamports ?? 0n) : 0n;
  if (local) await run("l1", "Fund the local rent pool", transferInstruction(admin, await topUpRentPoolPda(), 50_000_000n));
  await run("l1", `TopUp the payer with ${amount} lamports`, await topUp(admin, payer, amount));
  if (o.send) {
    const started = Date.now();
    for (;;) {
      const [account] = await fetchAccounts(er(), [payer]);
      if ((account?.lamports ?? 0n) >= before + amount) break;
      if (Date.now() - started > 60_000) throw new Error("the top-up did not reach the payer in the rollup within 60 s");
      await new Promise((resolve) => setTimeout(resolve, 250));
    }
    console.log(`payer holds ${(await fetchAccounts(er(), [payer]))[0].lamports} lamports in the rollup`);
  }
}
// The pages are created where levels live: the rollup, or Solana itself in local mode.
const layer = rollup ? "er" : "l1";
const board = await withFreshNonce(async (nonce) => (await run(layer, "InitPage board 0", await dm.initPage(program, { reporter: admin, kind: "tokenBoard", page: 0, nonce })), nonce));
const levels = await withFreshNonce(async (nonce) => (await run(layer, "InitPage levels 0", await dm.initPage(program, { reporter: admin, kind: "levelBoard", page: 0, nonce })), nonce));
// Every reader finds the pages through the payer's nonces; this reads them back.
const kept = o.send ? dm.decodePayer((await fetchAccounts(rollup ? er() : l1(), [payer]))[0].data) : { boards: [board], levels: [levels] };
console.log(`\nregistry ${await dm.registryPda(program)}\npayer    ${payer}\nboard 0  ${await dm.boardPda(program, 0, kept.boards[0])}\nlevels 0 ${await dm.levelsPda(program, 0, kept.levels[0])}`);
