// What the three scripts share. Everything is a dry run unless given
// --send: a dry run prints each instruction, reads no key file and makes
// no network call.
import { address, generateKeyPairSigner } from "@solana/kit";
import { banner, loadSigner, options, rpcFor, send } from "rollup-kit-web/scripts";

import * as dm from "../clients/depthmark/dist/index.js";

export { dm };

/**
 * Options, the program id, the signer and both RPCs. In a dry run the
 * signer is a throwaway key made on the spot, so the printed instructions
 * are complete without touching ~/.config/solana.
 */
export async function setup(what, spec = {}) {
  const o = options({ program: process.env.DEPTHMARK_PROGRAM_ID ?? dm.PLACEHOLDER_PROGRAM_ID, ...spec });
  banner(o, what);
  if (o.send && o.program === dm.PLACEHOLDER_PROGRAM_ID) throw new Error("--program <id> (or DEPTHMARK_PROGRAM_ID) is required with --send: the placeholder is not deployable");
  const signer = o.send ? await loadSigner(o.keypair) : await generateKeyPairSigner();
  const program = address(o.program);
  const rollup = Boolean(o.validator);
  /** One transaction on Solana (`l1`) or in the rollup (`er`), or its printout. */
  const run = (layer, label, instructions, extra = []) => send(o, rpcFor(layer === "l1" ? o.l1 : o.er), `${layer} ${label}`, [instructions].flat(), signer, extra);
  return { o, program, signer, rollup, run, l1: () => rpcFor(o.l1), er: () => rpcFor(o.er) };
}
