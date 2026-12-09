/**
 * The relay pays the fee and the rent for one thing only: a creator's
 * `CreateIndex`. Its signature goes on a transaction only after this
 * check, which is deliberately narrow: the relayer's key must not be
 * usable for anything else, however the transaction is dressed.
 */
import { getCompiledTransactionMessageDecoder, getTransactionDecoder, type Address } from "@solana/kit";

export const COMPUTE_BUDGET_PROGRAM = "ComputeBudget111111111111111111111111111111" as Address;
export const SYSTEM_PROGRAM = "11111111111111111111111111111111" as Address;
/** `depthmark::opcode::CREATE_INDEX`. */
export const CREATE_INDEX = 4;
/** Indices the relay publishes for one user. */
export const MAX_PER_USER = 3;

export type RelayCheck = { ok: true; creator: Address; spec: Address } | { ok: false; reason: string };

/**
 * Whether `wire` (a serialized transaction) is exactly: fee payer the
 * relayer, one `CreateIndex` of `program` with the relayer paying the
 * rent and one other signer as creator, and nothing else but compute
 * budget instructions.
 */
export function checkCreateIndex(wire: Uint8Array, expected: { program: Address; relayer: Address }): RelayCheck {
  const refuse = (reason: string): RelayCheck => ({ ok: false, reason });
  let message;
  try {
    message = getCompiledTransactionMessageDecoder().decode(getTransactionDecoder().decode(wire).messageBytes);
  } catch {
    return refuse("not a transaction");
  }
  // A lookup table could put any account behind an index.
  if ("addressTableLookups" in message && (message.addressTableLookups?.length ?? 0) > 0) return refuse("address lookup tables are not accepted");
  const accounts = message.staticAccounts;
  if (accounts[0] !== expected.relayer) return refuse("the relayer is not the fee payer");
  if (message.header.numSignerAccounts !== 2) return refuse("exactly the relayer and the creator sign");

  let found: { creator: Address; spec: Address } | null = null;
  for (const instruction of message.instructions) {
    const program = accounts[instruction.programAddressIndex];
    const indices = instruction.accountIndices ?? [];
    if (program === COMPUTE_BUDGET_PROGRAM) {
      if (indices.length > 0) return refuse("a compute budget instruction takes no accounts");
      continue;
    }
    if (program !== expected.program) return refuse("an instruction for another program");
    if (found) return refuse("more than one instruction for the program");
    const data = instruction.data ?? new Uint8Array();
    if (data[0] !== CREATE_INDEX) return refuse("not CreateIndex");
    // [payer (s,w), creator (s), registry (w), spec (w), system_program]
    if (indices.length !== 5) return refuse("CreateIndex takes five accounts");
    const [payer, creator, , spec, system] = indices.map((index) => accounts[index]);
    if (payer !== expected.relayer) return refuse("the relayer does not pay the rent");
    if (indices[1] !== 1 || creator === expected.relayer) return refuse("the creator must be the other signer");
    if (system !== SYSTEM_PROGRAM) return refuse("the last account is not the System program");
    found = { creator, spec };
  }
  return found ? { ok: true, ...found } : refuse("no CreateIndex");
}
