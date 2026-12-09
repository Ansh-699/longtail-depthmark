/** The program's addresses. */
import { type Address } from "@solana/kit";
import { addressBytes, pda } from "rollup-kit-web";

import { HYDRA_PROGRAM_ID, MAX_INDEX_ID, SLOTS_PER_PAGE } from "./constants.js";

const le = (value: number, size: number) => {
  if (!Number.isInteger(value) || value < 0 || value >= 2 ** (8 * size)) throw new RangeError(`out of u${8 * size} range: ${value}`);
  return Uint8Array.from({ length: size }, (_, i) => Math.floor(value / 2 ** (8 * i)) % 256);
};

export const registryPda = (program: Address) => pda(program, ["registry"]);
export const payerPda = (program: Address) => pda(program, ["payer"]);
export const specPda = (program: Address, id: number) => pda(program, ["index", le(id, 4)]);
export const boardPda = (program: Address, page: number) => pda(program, ["board", le(page, 1)]);
export const statePda = (program: Address, id: number) => pda(program, ["state", le(id, 4)]);
export const levelsPda = (program: Address, page: number) => pda(program, ["levels", le(page, 2)]);

/** The level page an index lives in, and its slot there. */
export const pageOf = (id: number) => Math.floor(id / SLOTS_PER_PAGE);
export const slotOf = (id: number) => id % SLOTS_PER_PAGE;
export function levelPagePda(program: Address, id: number) {
  if (!Number.isInteger(id) || id < 1 || id > MAX_INDEX_ID) throw new RangeError(`not an index id: ${id}`);
  return levelsPda(program, pageOf(id));
}

/** The seed of the crank of `kind` for index `id`; a fresh `nonce` gives a fresh crank. */
export function crankSeed(kind: number, id: number, nonce: number): Uint8Array {
  const seed = new Uint8Array(32);
  seed.set(new TextEncoder().encode("depthmark"), 0);
  seed[9] = le(kind, 1)[0];
  seed.set(le(id, 4), 10);
  seed.set(le(nonce, 4), 14);
  return seed;
}

/** The Hydra crank `ScheduleCrank` creates: `["crank", payer, seed]` under Hydra. */
export async function crankPda(program: Address, kind: number, id: number, nonce: number) {
  return pda(HYDRA_PROGRAM_ID, ["crank", addressBytes(await payerPda(program)), crankSeed(kind, id, nonce)]);
}
