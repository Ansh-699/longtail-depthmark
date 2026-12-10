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
/** Indices the relay publishes for one user. */
export const MAX_PER_USER = 3;
/**
 * The most the relay pays per compute unit on top of the base fee. The fee
 * payer pays limit x price, so at the runtime's 1.4 million unit ceiling
 * this is 14,000 lamports a transaction.
 */
export const MAX_MICRO_LAMPORTS_PER_CU = 10_000n;

export type RelayCheck = { ok: true; creator: Address; spec: Address } | { ok: false; reason: string };

const refuse = (reason: string): RelayCheck => ({ ok: false, reason });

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
      // SetComputeUnitPrice (3, u64 LE): the relayer pays it for every unit.
      const data = instruction.data ?? new Uint8Array();
      if (data[0] === 3 && (data.length !== 9 || data.slice(1).reduceRight((n, b) => n * 256n + BigInt(b), 0n) > MAX_MICRO_LAMPORTS_PER_CU)) {
        return refuse("the priority fee is above what the relay pays");
      }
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

/** `checkCreateIndex` on serialized bytes; bytes that are not a transaction are refused. */
export async function checkRelay(wire: Uint8Array, expected: { program: Address; relayer: Address }): Promise<RelayCheck> {
  let request: RelayRequest;
  try {
    request = await decodeRelayRequest(wire);
  } catch (error) {
    // A lookup table could put any account behind an index.
    return refuse(/lookup table/i.test(String(error)) ? "address lookup tables are not accepted" : "not a transaction");
  }
  return checkCreateIndex(request, expected);
}
