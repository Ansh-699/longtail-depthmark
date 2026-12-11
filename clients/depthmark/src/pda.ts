/**
 * The program's addresses. The rollup-only accounts and the cranks end with
 * a nonce their parent keeps (rollup-kit's "Addresses nobody can block"):
 * a token or level page's in the payer (`decodePayer`), a state's in its
 * index's level slot (`stateNonce`), a crank's in the state (`cranks`).
 * Read the nonce there, then derive; a new one comes from `newNonce()`.
 */
import { type Address, type ReadonlyUint8Array } from "@solana/kit";
import { crankPda, crankSeed, NONCE_SIZE, pda } from "rollup-kit-web";

import { BOARD_PAGES, LEVEL_PAGES, MAX_INDEX_ID, SLOTS_PER_PAGE } from "./constants.js";

const le = (value: number, size: number) => {
  if (!Number.isInteger(value) || value < 0 || value >= 2 ** (8 * size)) throw new RangeError(`out of u${8 * size} range: ${value}`);
  return Uint8Array.from({ length: size }, (_, i) => Math.floor(value / 2 ** (8 * i)) % 256);
};
const below = (value: number, limit: number, what: string) => {
  if (!Number.isInteger(value) || value < 0 || value >= limit) throw new RangeError(`${what} must be below ${limit}: ${value}`);
  return value;
};
/** A nonce as the program takes it: 8 bytes, not all zeros (zeros mean "not made"). */
export function nonceOf(nonce: ReadonlyUint8Array | null | undefined): ReadonlyUint8Array {
  if (!nonce || nonce.length !== NONCE_SIZE || nonce.every((byte) => byte === 0)) throw new RangeError("a nonce is 8 bytes, not all zeros: is the account made yet?");
  return nonce;
}

export const registryPda = (program: Address) => pda(program, ["registry"]);
export const payerPda = (program: Address) => pda(program, ["payer"]);
export const specPda = (program: Address, id: number) => pda(program, ["index", le(id, 4)]);
/** Token board page `page` at the nonce the payer keeps for it (`payer.boards[page]`). */
export const boardPda = (program: Address, page: number, nonce: ReadonlyUint8Array | null) => pda(program, ["board", le(below(page, BOARD_PAGES, "a token page"), 1), nonceOf(nonce)]);
/** The state of index `id` at the nonce its level slot keeps (`stateNonce`). */
export const statePda = (program: Address, id: number, nonce: ReadonlyUint8Array | null) => pda(program, ["state", le(id, 4), nonceOf(nonce)]);
/** Level board page `page` at the nonce the payer keeps for it (`payer.levels[page]`). */
export const levelsPda = (program: Address, page: number, nonce: ReadonlyUint8Array | null) => pda(program, ["levels", le(below(page, LEVEL_PAGES, "a level page"), 2), nonceOf(nonce)]);

/** The level page an index lives in, and its slot there. */
export const pageOf = (id: number) => Math.floor(id / SLOTS_PER_PAGE);
export const slotOf = (id: number) => id % SLOTS_PER_PAGE;
/** The level page index `id` lives in; `nonce` is the payer's `levels[pageOf(id)]`. */
export function levelPagePda(program: Address, id: number, nonce: ReadonlyUint8Array | null) {
  if (!Number.isInteger(id) || id < 1 || id > MAX_INDEX_ID) throw new RangeError(`not an index id: ${id}`);
  return levelsPda(program, pageOf(id), nonce);
}

/** The seed of the crank of `kind` for index `id`: `depthmark`, the kind and the id, the nonce in its last 8 bytes. */
export function crankSeedOf(kind: number, id: number, nonce: ReadonlyUint8Array | null): Uint8Array {
  const base = new Uint8Array(32);
  base.set(new TextEncoder().encode("depthmark"), 0);
  base[9] = le(kind, 1)[0];
  base.set(le(id, 4), 10);
  return crankSeed(base, nonceOf(nonce));
}

/** The Hydra crank `ScheduleCrank` made for `(kind, id)` at `nonce` (the state's `cranks[kind]`). */
export async function crankAddress(program: Address, kind: number, id: number, nonce: ReadonlyUint8Array | null) {
  return crankPda(await payerPda(program), crankSeedOf(kind, id, nonce));
}
