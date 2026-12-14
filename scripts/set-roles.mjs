#!/usr/bin/env node
// Changes the registry's roles with one SetRoles on Solana, signed by the
// registry's admin.
//
//   node scripts/set-roles.mjs --reporter <addr> [--reporter2 <addr>] [--guardian <addr>] [--new-admin <addr>] [--send]
//
// SetRoles overwrites the guardian, both reporter slots and max_per_creator
// at once (programs/depthmark/src/registry.rs:128-130). So the script reads
// the registry first and sends back, unchanged, every field it was not asked
// to change; give at least one of the four options. `none` (or the zero
// address) for --reporter, --reporter2 or --guardian unsets that role.
// --new-admin hands the admin role on: the program cannot undo that for you.
//
// The registry is printed before and after. A dry run prints what it read
// and what SetRoles would write, and reads no key file; with the placeholder
// program id it reads nothing at all and assumes an empty registry.
import { address } from "@solana/kit";
import { ZERO_ADDRESS } from "rollup-kit-web";
import { accountBytes, devnetOnly } from "rollup-kit-web/scripts";
import { setTimeout as sleep } from "node:timers/promises";

import { dm, setup } from "./lib.mjs";

const { o, program, signer, run, l1 } = await setup("set roles", { reporter: "", reporter2: "", guardian: "", "new-admin": "" });
const base = l1();
await devnetOnly(o, base);

/** The address given as `--name`, the zero address for `none`, or undefined when the option is absent. */
function asked(name, unsettable = true) {
  if (!o.has(name)) return undefined;
  const text = o.get(name);
  if (!text) throw new Error(`--${name} needs an address${unsettable ? " (or none)" : ""}`);
  let key;
  try {
    key = text === "none" ? ZERO_ADDRESS : address(text);
  } catch {
    throw new Error(`--${name}: not an address: ${text}`);
  }
  if (key === ZERO_ADDRESS && !unsettable) throw new Error(`--${name} cannot be unset: leave the option out to keep the admin`);
  return key;
}
const want = { reporter: asked("reporter"), reporter2: asked("reporter2"), guardian: asked("guardian"), newAdmin: asked("new-admin", false) };
if (Object.values(want).every((value) => value === undefined)) throw new Error("nothing to change: give --reporter, --reporter2, --guardian or --new-admin");

const registryKey = await dm.registryPda(program);
async function read() {
  const account = await accountBytes(base, registryKey);
  if (!account) throw new Error(`no registry at ${registryKey} on ${new URL(o.l1).origin}: is the program id right?`);
  if (account.owner !== program) throw new Error(`${registryKey} is owned by ${account.owner}, not the program`);
  return dm.decodeRegistry(account.data);
}
const show = (key) => (key === ZERO_ADDRESS ? "unset" : key);
function print(title, r) {
  console.log(
    `\n${title} (${registryKey})\n  admin ${r.admin}\n  guardian ${show(r.guardian)}\n  reporters[0] ${show(r.reporters[0])}\n  reporters[1] ${show(r.reporters[1])}\n  maxPerCreator ${r.maxPerCreator}\n  indexCount ${r.indexCount}\n  pause ${r.pause}\n  validator ${r.rollup ? r.validator : "none (local mode)"}`,
  );
}

const placeholder = o.program === dm.PLACEHOLDER_PROGRAM_ID;
if (placeholder) console.log("\nplaceholder program id: nothing is read; assuming a registry with no roles set");
const before = placeholder ? { admin: signer.address, guardian: ZERO_ADDRESS, reporters: [ZERO_ADDRESS, ZERO_ADDRESS], maxPerCreator: 3, indexCount: 0, pause: 0, validator: ZERO_ADDRESS, rollup: false } : await read();
print("registry before", before);

// Every field SetRoles writes: the asked value, else what the registry holds now.
const after = {
  ...before,
  admin: want.newAdmin ?? before.admin,
  guardian: want.guardian ?? before.guardian,
  reporters: [want.reporter ?? before.reporters[0], want.reporter2 ?? before.reporters[1]],
};
const same = (a, b) => a.admin === b.admin && a.guardian === b.guardian && a.reporters[0] === b.reporters[0] && a.reporters[1] === b.reporters[1] && a.maxPerCreator === b.maxPerCreator;
// At the placeholder the registry above is assumed, so the instruction is shown whatever it holds.
if (same(before, after) && !placeholder) {
  console.log(`\nthe registry already holds these roles: nothing to send${o.send ? "" : "\ndry run: nothing was sent"}`);
  process.exit(0);
}
if (after.reporters[0] === ZERO_ADDRESS && after.reporters[1] === ZERO_ADDRESS) console.log("\nWARNING: no reporter would be left: nobody could post prices or weights");
if (after.reporters[0] !== ZERO_ADDRESS && after.reporters[0] === after.reporters[1]) console.log("\nWARNING: both reporter slots would hold the same key");
if (after.admin !== before.admin) console.log(`\nWARNING: the admin role moves to ${after.admin}. The current admin can then no longer set roles, pause, or retire and close indices.`);
if (o.send && signer.address !== before.admin) throw new Error(`the keypair is ${signer.address}, but only the registry's admin ${before.admin} can set roles`);

await run("l1", "SetRoles", await dm.setRoles(program, { admin: o.send ? signer.address : before.admin, newAdmin: want.newAdmin, guardian: after.guardian, reporters: after.reporters, maxPerCreator: after.maxPerCreator }));

if (!o.send) {
  print("registry after (what SetRoles would write)", after);
  console.log("\ndry run: nothing was sent");
} else {
  // A confirmed write can take a moment to reach the node that answers the read.
  let now = await read();
  for (let i = 0; i < 40 && !same(now, after); i++) {
    await sleep(500);
    now = await read();
  }
  print("registry after", now);
  if (!same(now, after)) throw new Error("the registry does not hold the roles that were sent");
  console.log("\nroles set");
}
