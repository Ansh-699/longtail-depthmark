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

export interface PublishOptions {
  /** A Privy access token, on the email path only. A browser wallet's signature on the transaction is its proof. */
  token?: string | null;
  /** Called when another publish took the id, before the registry is read again and the wallet asked to sign once more. */
  onRebuild?: () => void;
  /** How long to wait for the registry to count the publish that took the id before signing again regardless. */
  rebuildWaitMs?: number;
}

/** The relay's answer to a transaction for an id that another publish has reserved or taken. */
const REBUILD = "rebuild";
const pause = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * Builds `CreateIndex` for the next index id with the relayer as fee and
 * rent payer, has `wallet` sign as creator, and hands it to the relay: a
 * wallet with no SOL publishes. When the relay answers that the id is
 * taken (two visitors published at once), reads the registry again, builds
 * for the new id, asks for one more signature and tries once more. Any
 * other refusal is thrown with the relay's own sentence. Nothing here lets
 * the wallet pay instead.
 */
export async function publish(form: RuleForm, name: string, wallet: SigningWallet, options: PublishOptions = {}): Promise<Published> {
  if (DEMO) throw new Error("Sample data cannot be published.");
  const refused = problems(form);
  if (refused.length) throw new Error(refused[0]);
  if (!wallet.address) throw new Error("Connect a wallet first.");
  const creator = address(wallet.address);
  const program = address(process.env.NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID ?? "");
  const relayer = address(process.env.NEXT_PUBLIC_RELAYER ?? "");
  const rpc = createSolanaRpc(process.env.NEXT_PUBLIC_L1_RPC_URL ?? "");

  // The spec's address is derived from the registry's counter.
  const nextId = async () => {
    const [registry] = await fetchAccounts(rpc, [await registryPda(program)]);
    if (!registry || registry.owner !== program) throw new Error("The program is not initialised on this cluster.");
    return nextIndexId(decodeRegistry(registry.data));
  };
  const submit = async (id: number) => {
    const instruction = await createIndex(program, { payer: relayer, creator, id, ...params(form), name, rule: canonical(form) });
    // The creator signs; the relayer's signature is added by the relay.
    const signed = await signForRelay(rpc, wallet, relayer, [instruction]);
    const response = await fetch("/api/relay", {
      method: "POST",
      headers: { "content-type": "application/json", ...(options.token ? { authorization: `Bearer ${options.token}` } : {}) },
      body: JSON.stringify({ transaction: toBase64(signed) }),
    });
    const answer = (await response.json().catch(() => null)) as { signature?: string; error?: string } | null;
    return { response, answer };
  };

  let id = await nextId();
  let { response, answer } = await submit(id);
  if (response.status === 409 && answer?.error === REBUILD) {
    options.onRebuild?.();
    // The publish that took the id may not have landed yet: give the registry a moment to count it.
    const taken = id;
    const deadline = Date.now() + (options.rebuildWaitMs ?? 4_000);
    while ((id = await nextId()) === taken && Date.now() < deadline) await pause(800);
    ({ response, answer } = await submit(id));
    if (response.status === 409 && answer?.error === REBUILD) throw new Error("Other publishes took the next index id twice in a row. Nothing was published. Try again in a minute.");
  }
  if (!response.ok || !answer?.signature) throw new Error(answer?.error ?? "The relay refused the transaction.");
  await confirmSignature(rpc, answer.signature, { pollMs: 800 });
  return { id, signature: answer.signature, spec: await specPda(program, id) };
}
