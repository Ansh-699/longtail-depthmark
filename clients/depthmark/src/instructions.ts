/**
 * One builder per instruction. Each returns exactly the bytes and accounts
 * the program's own tests send: `test/fixtures.test.ts` compares them with
 * instructions recorded from a LiteSVM run.
 *
 * `rollup` is true when the registry holds a validator: the creating
 * instruction then carries the delegation accounts.
 */
import { type AccountMeta, type Address, type Instruction } from "@solana/kit";
import { Data, MAGIC_PROGRAM_ID, MAGIC_VAULT_ID, SYSTEM_PROGRAM_ID, ZERO_ADDRESS, delegationTail, instruction, programDataPda, r, rs, w, ws, type Int } from "rollup-kit-web";

import { HYDRA_PROGRAM_ID, MAX_CONSTITUENTS, MAX_POSTS, MAX_RULE_LEN, OPCODE, PAGE_KIND } from "./constants.js";
import { boardPda, crankPda, levelPagePda, levelsPda, payerPda, registryPda, specPda, statePda } from "./pda.js";

const text = new TextEncoder();
const pages = (program: Address, numbers: readonly number[], meta: (a: Address) => AccountMeta) => Promise.all(numbers.map(async (page) => meta(await boardPda(program, page))));

export interface Roles {
  guardian: Address;
  /** Two reporter slots; the zero address leaves one unset. */
  reporters: readonly [Address, Address];
  /** A policy number the relay reads. */
  maxPerCreator: number;
}

const roles = (data: Data, { guardian, reporters, maxPerCreator }: Roles) => data.key(guardian).key(reporters[0]).key(reporters[1]).u8(maxPerCreator);

/** 0. `validator` all zeros (the default) is local mode. `admin` must be the program's upgrade authority. */
export async function initRegistry(program: Address, p: Roles & { admin: Address; validator?: Address }): Promise<Instruction> {
  const data = roles(new Data(OPCODE.initRegistry).key(p.validator ?? ZERO_ADDRESS), p);
  return instruction(program, data, [ws(p.admin), w(await registryPda(program)), r(SYSTEM_PROGRAM_ID), r(await programDataPda(program))]);
}

/** 1. The admin replaces the roles; `newAdmin` unset keeps the admin. */
export async function setRoles(program: Address, p: Roles & { admin: Address; newAdmin?: Address }): Promise<Instruction> {
  const data = roles(new Data(OPCODE.setRoles).key(p.newAdmin ?? ZERO_ADDRESS), p);
  return instruction(program, data, [rs(p.admin), w(await registryPda(program))]);
}

/** 2. The admin sets any flags; the guardian can only add. */
export async function setPause(program: Address, p: { signer: Address; flags: number }): Promise<Instruction> {
  return instruction(program, new Data(OPCODE.setPause).u8(p.flags), [rs(p.signer), w(await registryPda(program))]);
}

/** 3. Creates the program's fee payer with `lamports` and, in rollup mode, delegates it. */
export async function initPayer(program: Address, p: { admin: Address; lamports: Int; rollup: boolean }): Promise<Instruction> {
  const payer = await payerPda(program);
  const accounts = [ws(p.admin), r(await registryPda(program)), w(payer), r(SYSTEM_PROGRAM_ID)];
  if (p.rollup) accounts.push(...(await delegationTail(payer, program)));
  return instruction(program, new Data(OPCODE.initPayer).u64(p.lamports), accounts);
}

export interface IndexParams {
  minN: number;
  topN: number;
  capBps: number;
  impactBps: number;
  /** At most 32 bytes of UTF-8. */
  name: string;
  /** Canonical JSON, at most 510 bytes; stored as sent. */
  rule: string;
}

/** 4. `id` is the registry's `indexCount + 1`. `payer` pays the rent and gets it back at `closeIndex`. */
export async function createIndex(program: Address, p: IndexParams & { payer: Address; creator: Address; id: number }): Promise<Instruction> {
  const name = text.encode(p.name);
  const rule = text.encode(p.rule);
  if (name.length === 0 || name.length > 32) throw new RangeError(`name must be 1 to 32 bytes, got ${name.length}`);
  if (rule.length === 0 || rule.length > MAX_RULE_LEN) throw new RangeError(`rule must be 1 to ${MAX_RULE_LEN} bytes, got ${rule.length}`);
  const padded = new Uint8Array(32);
  padded.set(name);
  const data = new Data(OPCODE.createIndex).u8(p.minN).u8(p.topN).u16(p.capBps).u16(p.impactBps).raw(padded).u16(rule.length).raw(rule);
  return instruction(program, data, [ws(p.payer), rs(p.creator), w(await registryPda(program)), w(await specPda(program, p.id)), r(SYSTEM_PROGRAM_ID)]);
}

/** `[mint, sellable bps, cap bps]`, sorted by the mint's bytes. */
export type Weight = readonly [mint: Address, wSellBps: number, wCapBps: number];

/** 5. `epoch` is the spec's epoch plus one. Fewer weights than the index's minimum suspend it. */
export async function setWeights(program: Address, p: { reporter: Address; id: number; epoch: number; emergency?: boolean; weights: readonly Weight[] }): Promise<Instruction> {
  if (p.weights.length > MAX_CONSTITUENTS) throw new RangeError(`at most ${MAX_CONSTITUENTS} constituents`);
  const data = new Data(OPCODE.setWeights).u32(p.epoch).u8(p.emergency ? 1 : 0).u8(p.weights.length);
  for (const [mint, sell, cap] of p.weights) data.key(mint).u16(sell).u16(cap);
  return instruction(program, data, [rs(p.reporter), r(await registryPda(program)), w(await specPda(program, p.id))]);
}

/** 6. The creator or the admin. Final. */
export async function retireIndex(program: Address, p: { signer: Address; id: number }): Promise<Instruction> {
  return instruction(program, new Data(OPCODE.retireIndex), [rs(p.signer), r(await registryPda(program)), w(await specPda(program, p.id))]);
}

/** 7. Closes a retired spec; `rentTo` must be whoever paid for it. */
export async function closeIndex(program: Address, p: { signer: Address; id: number; rentTo: Address }): Promise<Instruction> {
  return instruction(program, new Data(OPCODE.closeIndex), [rs(p.signer), r(await registryPda(program)), w(await specPda(program, p.id)), w(p.rentTo)]);
}

/** 8. Creates a token board page, a level board page, or the state of an index. Rollup. */
export async function initPage(program: Address, p: { reporter: Address } & ({ kind: "tokenBoard"; page: number } | { kind: "levelBoard"; page: number } | { kind: "indexState"; id: number })): Promise<Instruction> {
  const [index, target] = p.kind === "tokenBoard" ? [p.page, await boardPda(program, p.page)] : p.kind === "levelBoard" ? [p.page, await levelsPda(program, p.page)] : [p.id, await statePda(program, p.id)];
  const data = new Data(OPCODE.initPage).u8(PAGE_KIND[p.kind]).u32(index);
  return instruction(program, data, [ws(p.reporter), r(await registryPda(program)), w(await payerPda(program)), w(target), r(SYSTEM_PROGRAM_ID), w(MAGIC_VAULT_ID), r(MAGIC_PROGRAM_ID)]);
}

/** 9. Names the token of a board slot. The zero address (`mint` unset) retires the slot instead. Rollup. */
export async function setToken(program: Address, p: { reporter: Address; page: number; slot: number; mint?: Address }): Promise<Instruction> {
  const data = new Data(OPCODE.setToken).u8(p.slot).key(p.mint ?? ZERO_ADDRESS);
  return instruction(program, data, [rs(p.reporter), r(await registryPda(program)), w(await boardPda(program, p.page))]);
}

/** `[slot, price in 1e-12 dollars, confidence bps, publish time]`. */
export type Post = readonly [slot: number, price: Int, confBps: number, publishTime: Int];

/** 10. Up to 40 prices for one page. A post the program refuses is flagged on its slot; the rest land. Rollup. */
export async function postPrices(program: Address, p: { reporter: Address; page: number; posts: readonly Post[] }): Promise<Instruction> {
  if (p.posts.length === 0 || p.posts.length > MAX_POSTS) throw new RangeError(`1 to ${MAX_POSTS} posts`);
  const data = new Data(OPCODE.postPrices).u8(p.posts.length);
  for (const [slot, price, confBps, publishTime] of p.posts) data.u8(slot).u64(price).u16(confBps).i64(publishTime);
  return instruction(program, data, [rs(p.reporter), r(await registryPda(program)), w(await boardPda(program, p.page))]);
}

/**
 * 11. Loads the spec's weights into the state. `refs[i]` is the board
 * `[page, slot]` of the spec's i-th constituent; `pages` are the board
 * pages of the new constituents and, at a rebalance, of the old ones. The
 * resume levels are only accepted by a state that holds no weights. Rollup.
 */
export async function reseed(program: Address, p: { reporter: Address; id: number; refs: readonly (readonly [number, number])[]; pages: readonly number[]; maxAgeS?: number; resumeLevel?: Int; resumeCapLevel?: Int }): Promise<Instruction> {
  const data = new Data(OPCODE.reseed)
    .u64(p.resumeLevel ?? 0)
    .u64(p.resumeCapLevel ?? 0)
    .u16(p.maxAgeS ?? 0)
    .u8(p.refs.length);
  for (const [page, slot] of p.refs) data.u8(page).u8(slot);
  return instruction(program, data, [rs(p.reporter), r(await registryPda(program)), r(await specPda(program, p.id)), w(await statePda(program, p.id)), w(await levelPagePda(program, p.id)), ...(await pages(program, p.pages, w))]);
}

/** 12. Anyone. `pages` are the board pages the index draws from. Rollup. */
export async function updateLevel(program: Address, p: { id: number; pages: readonly number[] }): Promise<Instruction> {
  return instruction(program, new Data(OPCODE.updateLevel), [r(await specPda(program, p.id)), r(await statePda(program, p.id)), w(await levelPagePda(program, p.id)), ...(await pages(program, p.pages, r))]);
}

/** 13. Anyone, 24 hours after the base last moved and while every price is fresh. Rollup. */
export async function roll(program: Address, p: { id: number; pages: readonly number[] }): Promise<Instruction> {
  return instruction(program, new Data(OPCODE.roll), [r(await specPda(program, p.id)), w(await statePda(program, p.id)), w(await levelPagePda(program, p.id)), ...(await pages(program, p.pages, r))]);
}

/** 14. Has Hydra send `updateLevel` or `roll` every `intervalSlots` slots, the first one interval from now, `remaining` times (0 = forever). `cancelCrank` ends it. Rollup. */
export async function scheduleCrank(program: Address, p: { reporter: Address; id: number; kind: "updateLevel" | "roll"; intervalSlots: Int; remaining?: Int; nonce: number; pages: readonly number[] }): Promise<Instruction> {
  const kind = p.kind === "roll" ? 1 : 0;
  const data = new Data(OPCODE.scheduleCrank)
    .u8(kind)
    .u64(p.intervalSlots)
    .u64(p.remaining ?? 0)
    .u32(p.nonce);
  return instruction(program, data, [
    rs(p.reporter),
    r(await registryPda(program)),
    r(await specPda(program, p.id)),
    r(await statePda(program, p.id)),
    r(await levelPagePda(program, p.id)),
    w(await payerPda(program)),
    w(await crankPda(program, kind, p.id, p.nonce)),
    w(MAGIC_VAULT_ID),
    r(MAGIC_PROGRAM_ID),
    r(HYDRA_PROGRAM_ID),
    ...(await pages(program, p.pages, r)),
  ]);
}

/**
 * 16. Cancels the crank `scheduleCrank` made for `(kind, id, nonce)`; its rent goes back to the payer, the
 * crank's authority. Send it once a reseed has replaced the crank or the index has retired. Rollup.
 */
export async function cancelCrank(program: Address, p: { reporter: Address; id: number; kind: "updateLevel" | "roll"; nonce: number }): Promise<Instruction> {
  const kind = p.kind === "roll" ? 1 : 0;
  return instruction(program, new Data(OPCODE.cancelCrank), [
    rs(p.reporter),
    r(await registryPda(program)),
    w(await payerPda(program)),
    w(await crankPda(program, kind, p.id, p.nonce)),
    w(MAGIC_VAULT_ID),
    r(MAGIC_PROGRAM_ID),
    r(HYDRA_PROGRAM_ID),
  ]);
}

/** 15. For a retired or closed index: frees its board slots, closes the state, clears the level. Rollup. */
export async function closeState(program: Address, p: { reporter: Address; id: number; pages: readonly number[] }): Promise<Instruction> {
  return instruction(program, new Data(OPCODE.closeState), [
    ws(p.reporter),
    r(await registryPda(program)),
    r(await specPda(program, p.id)),
    w(await statePda(program, p.id)),
    w(await levelPagePda(program, p.id)),
    w(await payerPda(program)),
    w(MAGIC_VAULT_ID),
    r(MAGIC_PROGRAM_ID),
    ...(await pages(program, p.pages, w)),
  ]);
}
