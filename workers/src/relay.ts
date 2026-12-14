/**
 * The relay pays the fee and the rent for one thing only: a creator's
 * `CreateIndex`. Its signature goes on a transaction only after this
 * check, which is deliberately narrow: the relayer's key must not be
 * usable for anything else, however the transaction is dressed.
 *
 * rollup-kit-web reads the bytes (`decodeRelayRequest`: no lookup tables,
 * which signatures are already valid) and adds the relayer's signature
 * (`coSign`: only to a transaction that is then complete). What the relay
 * agrees to pay for is decided here.
 */
import { type Address } from "@solana/kit";
import { COMPUTE_BUDGET_PROGRAM_ID, SYSTEM_PROGRAM_ID, decodeRelayRequest, type RelayRequest } from "rollup-kit-web";

/** `depthmark::opcode::CREATE_INDEX`. */
export const CREATE_INDEX = 4;
/**
 * The most the relay pays per compute unit on top of the base fee. The fee
 * payer pays limit x price, so at the runtime's 1.4 million unit ceiling
 * this is 14,000 lamports a transaction.
 */
export const MAX_MICRO_LAMPORTS_PER_CU = 10_000n;

type Refused = { ok: false; reason: string };
export type RelayCheck = { ok: true; creator: Address; spec: Address } | Refused;

const refuse = (reason: string): Refused => ({ ok: false, reason });

/**
 * Whether `request` is exactly: fee payer the relayer, one `CreateIndex`
 * of `program` with the relayer paying the rent and the one other signer
 * as creator, already signed by that creator, and nothing else but
 * compute budget instructions.
 */
export function checkCreateIndex(request: RelayRequest, expected: { program: Address; relayer: Address }): RelayCheck {
  if (request.feePayer !== expected.relayer) return refuse("the relayer is not the fee payer");
  if (request.signers.length !== 2) return refuse("exactly the relayer and the creator sign");
  const other = request.signers[1];

  let found: { creator: Address; spec: Address } | null = null;
  for (const instruction of request.instructions) {
    const accounts = (instruction.accounts ?? []).map((meta) => meta.address);
    if (instruction.programAddress === COMPUTE_BUDGET_PROGRAM_ID) {
      if (accounts.length > 0) return refuse("a compute budget instruction takes no accounts");
      const data = instruction.data ?? new Uint8Array();
      // SetComputeUnitPrice (3, u64 LE): the relayer pays it for every unit.
      if (data[0] === 3) {
        if (data.length !== 9 || data.slice(1).reduceRight((n, b) => n * 256n + BigInt(b), 0n) > MAX_MICRO_LAMPORTS_PER_CU) return refuse("the priority fee is above what the relay pays");
        continue;
      }
      // SetComputeUnitLimit (2, u32 LE). Nothing else: the deprecated
      // RequestUnits (0) carries a fee of its own for the payer, and the
      // relay has no use for a heap frame or an account data limit.
      if (data[0] !== 2 || data.length !== 5) return refuse("only a compute unit limit and price are accepted");
      continue;
    }
    if (instruction.programAddress !== expected.program) return refuse("an instruction for another program");
    if (found) return refuse("more than one instruction for the program");
    const data = instruction.data ?? new Uint8Array();
    if (data[0] !== CREATE_INDEX) return refuse("not CreateIndex");
    // [payer (s,w), creator (s), registry (w), spec (w), system_program]
    if (accounts.length !== 5) return refuse("CreateIndex takes five accounts");
    const [payer, creator, , spec, system] = accounts;
    if (payer !== expected.relayer) return refuse("the relayer does not pay the rent");
    if (creator !== other || creator === expected.relayer) return refuse("the creator must be the other signer");
    if (system !== SYSTEM_PROGRAM_ID) return refuse("the last account is not the System program");
    found = { creator, spec };
  }
  if (!found) return refuse("no CreateIndex");
  // Checked before the relayer's key is touched: coSign would refuse it too.
  if (!request.signed.includes(found.creator)) return refuse("the creator has not signed");
  return { ok: true, ...found };
}

async function decode(wire: Uint8Array): Promise<RelayRequest | Refused> {
  try {
    return await decodeRelayRequest(wire);
  } catch (error) {
    // A lookup table could put any account behind an index.
    return refuse(/lookup table/i.test(String(error)) ? "address lookup tables are not accepted" : "not a transaction");
  }
}

/** `checkCreateIndex` on serialized bytes; bytes that are not a transaction are refused. */
export async function checkRelay(wire: Uint8Array, expected: { program: Address; relayer: Address }): Promise<RelayCheck> {
  const request = await decode(wire);
  return "ok" in request ? request : checkCreateIndex(request, expected);
}

/** What a `CreateIndex` asks the program to store. */
export interface CreateIndexFields {
  minN: number;
  topN: number;
  capBps: number;
  impactBps: number;
  name: string;
  rule: string;
}

/**
 * The data of a `CreateIndex`: `opcode u8, min_n u8, top_n u8, cap_bps u16,
 * impact_bps u16, name [32], rule_len u16, rule [rule_len]`, little endian.
 * Null for anything the program would refuse to parse: a wrong length, an
 * empty name or rule, or text that is not UTF-8.
 */
export function decodeCreateIndex(data: Uint8Array): CreateIndexFields | null {
  if (data.length < 41 || data[0] !== CREATE_INDEX) return null;
  const u16 = (at: number) => data[at] | (data[at + 1] << 8);
  const length = u16(39);
  if (length === 0 || data.length !== 41 + length) return null;
  const padded = data.subarray(7, 39);
  const end = padded.indexOf(0);
  if (end === 0) return null;
  const utf8 = new TextDecoder("utf-8", { fatal: true });
  try {
    return {
      minN: data[1],
      topN: data[2],
      capBps: u16(3),
      impactBps: u16(5),
      name: utf8.decode(end < 0 ? padded : padded.subarray(0, end)),
      rule: utf8.decode(data.subarray(41)),
    };
  } catch {
    return null;
  }
}

export type RelayOrder = { ok: true; creator: Address; spec: Address; fields: CreateIndexFields } | Refused;

/** `checkRelay`, and what the accepted `CreateIndex` says: the service decides on those fields before the relayer pays. */
export async function readRelay(wire: Uint8Array, expected: { program: Address; relayer: Address }): Promise<RelayOrder> {
  const request = await decode(wire);
  if ("ok" in request) return request;
  const check = checkCreateIndex(request, expected);
  if (!check.ok) return check;
  // The check passed, so exactly one instruction is the program's.
  const create = request.instructions.find((instruction) => instruction.programAddress === expected.program);
  const fields = decodeCreateIndex(new Uint8Array(create?.data ?? []));
  return fields ? { ...check, fields } : refuse("CreateIndex data is malformed");
}
