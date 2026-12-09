#!/usr/bin/env node
// Initialises a deployed program: the registry and the payer on Solana,
// then the first token board page and level page in the rollup.
//
//   node scripts/init.mjs --validator <validator> --reporter <address> [--guardian <address>] [--send]
//
// Without --validator the program is initialised in local mode (a test
// validator, no rollup). The keypair is the admin and, for the pages, must
// also be a reporter: pass its own address as --reporter for a first run.
import { address } from "@solana/kit";
import { ZERO_ADDRESS } from "rollup-kit-web";

import { dm, setup } from "./lib.mjs";

const { o, program, signer, rollup, run } = await setup("init", { reporter: "", guardian: "", "payer-lamports": "100000000" });
const admin = signer.address;
const reporter = o.reporter ? address(o.reporter) : admin;
const roles = { guardian: o.guardian ? address(o.guardian) : ZERO_ADDRESS, reporters: [reporter, ZERO_ADDRESS], maxPerCreator: 3 };

await run("l1", "InitRegistry", await dm.initRegistry(program, { admin, validator: rollup ? address(o.validator) : undefined, ...roles }));
// What the payer takes into the rollup to sponsor pages and cranks.
await run("l1", "InitPayer", await dm.initPayer(program, { admin, lamports: o["payer-lamports"], rollup }));
// The pages are created where levels live: the rollup, or Solana itself in local mode.
const layer = rollup ? "er" : "l1";
await run(layer, "InitPage board 0", await dm.initPage(program, { reporter: admin, kind: "tokenBoard", page: 0 }));
await run(layer, "InitPage levels 0", await dm.initPage(program, { reporter: admin, kind: "levelBoard", page: 0 }));
console.log(`\nregistry ${await dm.registryPda(program)}\npayer    ${await dm.payerPda(program)}\nboard 0  ${await dm.boardPda(program, 0)}\nlevels 0 ${await dm.levelsPda(program, 0)}`);
