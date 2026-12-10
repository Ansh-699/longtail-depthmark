#!/usr/bin/env node
// Builds the program with its real id and deploys it.
//
//   node scripts/deploy.mjs --program-keypair <file>            # prints the commands
//   node scripts/deploy.mjs --program-keypair <file> --send     # runs them
//
// Never run in this repository's first round: there was no key to deploy with.
import { execFileSync } from "node:child_process";
import { options } from "rollup-kit-web/scripts";

const o = options({ "program-keypair": "<program keypair file>" });
const keypair = o["program-keypair"];
const run = (command, args, env = {}) => {
  console.log(`${o.send ? "$" : "[dry-run]"} ${Object.entries(env).map(([k, v]) => `${k}=${v} `).join("")}${command} ${args.join(" ")}`);
  return o.send ? execFileSync(command, args, { encoding: "utf8", env: { ...process.env, ...env }, stdio: ["inherit", "pipe", "inherit"] }).trim() : "<program id>";
};

if (o.send && keypair.startsWith("<")) throw new Error("--program-keypair <file> is required with --send");
// The id is compiled into the program (build.rs), so it is built for the key it will be deployed at.
const id = run("solana-keygen", ["pubkey", keypair]);
run("cargo", ["build-sbf", "--manifest-path", "programs/depthmark/Cargo.toml", "--features", "bpf-entrypoint", "--sbf-out-dir", "target/deploy"], { DEPTHMARK_PROGRAM_ID: id });
run("solana", ["program", "deploy", "--url", o.l1, "--keypair", o.keypair, "--program-id", keypair, "target/deploy/depthmark.so"]);
console.log(`\nNext: DEPTHMARK_PROGRAM_ID=${id} node scripts/init.mjs --validator <validator> --reporter <address> --send`);
console.log("InitRegistry takes only the program's upgrade authority: the --keypair that deployed it, unless it was changed.");
