/**
 * Publishing an index: one Solana transaction, `CreateIndex`, that the
 * creator signs and the relay pays for.
 */
import { address, createSolanaRpc } from "@solana/kit";
import { confirmSignature, fetchAccounts, signForRelay, type SigningWallet } from "rollup-kit-web";

import { MAX_INDEX_ID, PAUSE_CREATE, createIndex, decodeRegistry, registryPda, specPda } from "../../clients/depthmark/src/index.js";
import { DEMO } from "./api.js";
import { canonical, params, problems, type RuleForm } from "./rule.js";

const toBase64 = (bytes: Uint8Array) => btoa(Array.from(bytes, (b) => String.fromCharCode(b)).join(""));

/** Refuse before requesting a signature. The program still enforces the limits. */
export function nextIndexId({indexCount, pause}: {indexCount: number; pause: number}) {
  if (pause & PAUSE_CREATE) throw new Error("Index creation is paused. Try again after the registry reopens.");
  if (indexCount >= MAX_INDEX_ID) throw new Error("This registry has no index IDs left. No transaction was requested.");
  return indexCount + 1;
}

export interface Published {
  id: number;
  signature: string;
  /** The IndexSpec account. */
  spec: string;
}

/**
 * Builds `CreateIndex` for the next index id with the relayer as fee and
 * rent payer, has `wallet` sign as creator, and hands it to the relay.
 * `token` is the creator's Privy access token.
 */
export async function publish(form: RuleForm, name: string, wallet: SigningWallet, token: string): Promise<Published> {
  if (DEMO) throw new Error("Sample data cannot be published.");
  const refused = problems(form);
  if (refused.length) throw new Error(refused[0]);
  if (!wallet.address) throw new Error("Connect a wallet first.");
  const program = address(process.env.NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID ?? "");
  const relayer = address(process.env.NEXT_PUBLIC_RELAYER ?? "");
  const rpc = createSolanaRpc(process.env.NEXT_PUBLIC_L1_RPC_URL ?? "");

  // The spec's address is derived from the registry's counter.
  const [registry] = await fetchAccounts(rpc, [await registryPda(program)]);
  if (!registry || registry.owner !== program) throw new Error("The program is not initialised on this cluster.");
  const id = nextIndexId(decodeRegistry(registry.data));
  const instruction = await createIndex(program, { payer: relayer, creator: address(wallet.address), id, ...params(form), name, rule: canonical(form) });
  // The creator signs; the relayer's signature is added by the relay.
  const signed = await signForRelay(rpc, wallet, relayer, [instruction]);

  const response = await fetch("/api/relay", {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${token}` },
    body: JSON.stringify({ transaction: toBase64(signed) }),
  });
  const answer = (await response.json()) as { signature?: string; error?: string };
  if (!response.ok || !answer.signature) throw new Error(answer.error ?? "The relay refused the transaction.");
  await confirmSignature(rpc, answer.signature, { pollMs: 800 });
  return { id, signature: answer.signature, spec: await specPda(program, id) };
}
