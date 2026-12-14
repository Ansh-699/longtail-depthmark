/**
 * Sponsored publishing: `POST /api/relay` takes a `CreateIndex` its
 * creator has signed, and the relayer pays its fee and its rent. A wallet
 * with no SOL can therefore publish.
 *
 * What stands between a request and the relayer's lamports, in order:
 *
 * 1. `readRelay` (`relay.ts`): the transaction is one `CreateIndex` of this
 *    program, the relayer its fee payer, the creator's signature valid.
 * 2. The limits in D1: a few indices per wallet, a few per UTC day. The
 *    per-wallet limit only keeps one visitor from taking the day's
 *    allowance: wallets are free to make. What bounds the spend is the
 *    daily limit and the relayer's balance.
 * 3. The relayer's balance: under the floor, nothing is sent.
 * 4. The index service (`/v1/admit`): it will activate this rule, with
 *    these parameters, now. The relayer does not pay for an index that
 *    would stay a draft.
 *
 * A wallet is identified by the creator's signature on the transaction;
 * there is no login.
 */
import { createKeyPairSignerFromBytes, getSignatureFromTransaction, getTransactionDecoder, type Address, type KeyPairSigner } from "@solana/kit";
import { coSign } from "rollup-kit-web";

import { setting, type D1 } from "./limits.js";
import { bodyText, fail, reply, sameOrigin, serviceUrl } from "./proxy.js";
import { readRelay } from "./relay.js";

export interface SponsorEnv {
  DB?: D1;
  DEPTHMARK_API_URL?: string;
  DEPTHMARK_PROGRAM_ID?: string;
  /** Solana devnet: where `CreateIndex` is sent and the relayer's balance is read. */
  L1_RPC_URL?: string;
  /** Secret: the relayer's key as a JSON array of 64 bytes. */
  RELAYER_KEYPAIR_JSON?: string;
  /** Secret, shared with the service. */
  SERVICE_TOKEN?: string;
  RELAY_MAX_PER_DAY?: string;
  RELAY_MAX_PER_WALLET?: string;
  RELAY_MIN_LAMPORTS?: string;
}

/**
 * What one publish takes from the relayer: the IndexSpec's rent,
 * (1,560 + 128) bytes x 6,960 lamports, which comes back when the index is
 * closed, and 5,000 lamports for each of the two signatures.
 */
export const PER_PUBLISH_LAMPORTS = 11_748_480 + 2 * 5_000;
/**
 * A reservation older than this whose IndexSpec is not on chain is dead: a
 * blockhash is accepted for about a minute, so the transaction can no
 * longer land.
 */
export const STALE_AFTER_S = 150;

const CLOSED = "Publishing is not open yet.";
const EMPTY = "Sponsor wallet is empty today";
const NO_RPC = "Solana devnet did not answer. Try again shortly.";

interface Sponsor {
  db: D1;
  relayer: KeyPairSigner;
  program: Address;
  rpc: string;
  admit: string;
  token: string;
  perWallet: number;
  perDay: number;
  minLamports: number;
}

/** Everything the relay needs, or null when this deployment has no sponsor: no database, no key or no service. */
async function sponsor(env: SponsorEnv): Promise<Sponsor | null> {
  const admit = serviceUrl(env.DEPTHMARK_API_URL, "/admit");
  if (!env.DB || !env.RELAYER_KEYPAIR_JSON || !env.SERVICE_TOKEN || !env.DEPTHMARK_PROGRAM_ID || !env.L1_RPC_URL || !admit) return null;
  let relayer: KeyPairSigner;
  try {
    relayer = await createKeyPairSignerFromBytes(Uint8Array.from(JSON.parse(env.RELAYER_KEYPAIR_JSON) as number[]));
  } catch {
    return null;
  }
  return {
    db: env.DB, relayer, admit,
    program: env.DEPTHMARK_PROGRAM_ID as Address,
    rpc: env.L1_RPC_URL,
    token: env.SERVICE_TOKEN,
    perWallet: setting(env.RELAY_MAX_PER_WALLET, 2),
    perDay: setting(env.RELAY_MAX_PER_DAY, 5),
    minLamports: setting(env.RELAY_MIN_LAMPORTS, 20_000_000),
  };
}

/** One JSON-RPC call; throws when the node does not answer with a result. */
async function call<T>(rpc: string, method: string, params: unknown[]): Promise<T> {
  const response = await fetch(rpc, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
    signal: AbortSignal.timeout(10_000),
  });
  const answer = (await response.json()) as { result?: T; error?: { message?: string } };
  if (answer.result === undefined || answer.result === null) throw new Error(answer.error?.message ?? `${method} failed`);
  return answer.result;
}

/** The relayer's lamports on Solana, or null when the node did not say. */
async function balance({ rpc, relayer }: Sponsor): Promise<number | null> {
  const lamports = await call<{ value: number }>(rpc, "getBalance", [relayer.address, { commitment: "confirmed" }]).then((result) => result.value, () => null);
  return Number.isSafeInteger(lamports) ? lamports : null;
}

const nowS = () => Math.floor(Date.now() / 1000);
const dayStart = (now: number) => now - (now % 86_400);

/** How many publishes `identity` has had, and how many anyone has had since 00:00 UTC. Reservations count. */
async function used(db: D1, identity: string, now: number): Promise<{ mine: number; today: number }> {
  const row = await db
    .prepare("SELECT (SELECT COUNT(*) FROM relays WHERE identity = ?) AS mine, (SELECT COUNT(*) FROM relays WHERE created_at >= ?) AS today")
    .bind(identity, dayStart(now))
    .first<{ mine: number; today: number }>();
  if (!row) throw new Error("The relay's counts could not be read.");
  return row;
}

function overLimit({ perWallet, perDay }: Sponsor, { mine, today }: { mine: number; today: number }): Response | null {
  if (mine >= perWallet) return fail(429, `The sponsor publishes ${perWallet} ${perWallet === 1 ? "index" : "indices"} per wallet, and this wallet has had ${perWallet === 1 ? "it" : "them"}.`);
  if (today >= perDay) return fail(429, `Today's ${perDay} sponsored publishes are used. They reset at 00:00 UTC.`);
  return null;
}

/**
 * Settles reservations whose answer never came. One that is older than
 * `STALE_AFTER_S` and whose IndexSpec is not on Solana is deleted: it
 * failed or never landed, and must not hold a limit. One whose IndexSpec
 * exists was paid for and is kept as `sent`. If the node does not answer,
 * nothing is touched.
 */
async function settle({ db, rpc }: Sponsor, now: number): Promise<void> {
  const { results } = await db.prepare("SELECT spec FROM relays WHERE state = 'inflight' AND created_at < ? ORDER BY created_at LIMIT 50").bind(now - STALE_AFTER_S).all<{ spec: string }>();
  if (!results.length) return;
  const specs = results.map((row) => row.spec);
  const accounts = await call<{ value: (object | null)[] }>(rpc, "getMultipleAccounts", [specs, { commitment: "confirmed", encoding: "base64", dataSlice: { offset: 0, length: 0 } }]).then((result) => result.value, () => null);
  if (!Array.isArray(accounts) || accounts.length !== specs.length) return;
  for (const [i, spec] of specs.entries()) {
    const statement = accounts[i] === null ? "DELETE FROM relays WHERE spec = ? AND state = 'inflight'" : "UPDATE relays SET state = 'sent' WHERE spec = ? AND state = 'inflight'";
    await db.prepare(statement).bind(spec).run();
  }
}

/** `POST /api/relay`, body `{transaction}`: one base64 transaction signed by the creator. Answers `{signature, spec}`. */
export async function relay(request: Request, env: SponsorEnv): Promise<Response> {
  if (!sameOrigin(request)) return fail(403, "Publish from this site.");
  const open = await sponsor(env);
  if (!open) return fail(503, CLOSED);
  const { db, relayer } = open;

  let transaction: unknown;
  try {
    transaction = (JSON.parse((await bodyText(request, 4_096)) ?? "") as { transaction?: unknown } | null)?.transaction;
  } catch {
    transaction = undefined;
  }
  if (typeof transaction !== "string" || transaction.length > 1_644) return fail(400, "Expected one base64 Solana transaction.");
  let wire: Uint8Array;
  try {
    wire = Uint8Array.from(atob(transaction), (c) => c.charCodeAt(0));
  } catch {
    return fail(400, "transaction: base64 expected");
  }
  if (wire.length > 1_232) return fail(400, "Transaction exceeds one packet.");

  const order = await readRelay(wire, { program: open.program, relayer: relayer.address });
  if (!order.ok) return fail(400, order.reason);
  const { spec, creator, fields } = order;
  const identity = `wallet:${creator}`;
  // Ed25519 signatures are deterministic: the same bytes give the same signature every time.
  const signed = await coSign(wire, relayer);
  const signature = getSignatureFromTransaction(getTransactionDecoder().decode(signed));

  const now = nowS();
  await settle(open, now);
  /** A row for this spec: the same transaction again gets its first answer, another one must take the next id. */
  const taken = async (): Promise<Response | null> => {
    const row = await db.prepare("SELECT signature, state FROM relays WHERE spec = ?").bind(spec).first<{ signature: string | null; state: string }>();
    if (!row) return null;
    return row.signature === signature ? reply({ signature, spec }, row.state === "sent" ? 200 : 202) : fail(409, "rebuild");
  };
  const before = (await taken()) ?? overLimit(open, await used(db, identity, now));
  if (before) return before;

  const lamports = await balance(open);
  if (lamports === null) return fail(503, NO_RPC);
  if (lamports < open.minLamports) return fail(503, EMPTY);

  const asked = await fetch(open.admit, {
    method: "POST",
    headers: { "content-type": "application/json", authorization: `Bearer ${open.token}` },
    body: JSON.stringify({ ...fields, creator, payer: relayer.address }),
    signal: AbortSignal.timeout(20_000),
  }).catch(() => null);
  const admitted = (await asked?.json().catch(() => null)) as { ok?: unknown; reason?: unknown; error?: unknown } | null;
  if (asked?.status !== 200 || admitted?.ok !== true) {
    const reason = [admitted?.reason, admitted?.error].find((text) => typeof text === "string" && text !== "");
    if (typeof reason === "string") return fail(409, reason);
    // No answer, or an answer without a reason: the service is away, the rule was not judged.
    return asked && asked.status < 500 ? fail(409, "The index service refused this rule.") : fail(503, "The index service did not answer. Try again shortly.");
  }

  // Counting and inserting separately would let simultaneous requests
  // spend the same allowance, and two creators pay for the same spec.
  // Reserve in one statement, before broadcasting.
  const reserved = await db
    .prepare(
      "INSERT OR IGNORE INTO relays (spec, identity, signature, created_at, state) SELECT ?, ?, ?, ?, 'inflight' WHERE (SELECT COUNT(*) FROM relays WHERE identity = ?) < ? AND (SELECT COUNT(*) FROM relays WHERE created_at >= ?) < ? RETURNING spec",
    )
    .bind(spec, identity, signature, now, identity, open.perWallet, dayStart(now), open.perDay)
    .first<{ spec: string }>();
  if (!reserved) return (await taken()) ?? overLimit(open, await used(db, identity, now)) ?? fail(409, "rebuild");

  // Match the commitment used by Kit when the browser requested this blockhash.
  const sent = await fetch(open.rpc, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "sendTransaction", params: [btoa(Array.from(signed, (b) => String.fromCharCode(b)).join("")), { encoding: "base64", preflightCommitment: "confirmed" }] }),
  }).catch(() => null);
  const answer = (await sent?.json().catch(() => null)) as { result?: string; error?: { message?: string } } | null;
  if (answer?.error) {
    // Refused before it was forwarded: the spec and the allowance are free again.
    await db.prepare("DELETE FROM relays WHERE spec = ? AND signature = ?").bind(spec, signature).run();
    return fail(502, answer.error.message ?? "The transaction was refused.");
  }
  if (answer?.result !== signature) {
    // A transport failure may have happened after forwarding. The row stays
    // reserved until `settle` finds out; the browser confirms this
    // signature on chain before it calls the index published.
    return reply({ signature, spec }, 202);
  }
  await db.prepare("UPDATE relays SET state = 'sent', signature = ? WHERE spec = ?").bind(signature, spec).run();
  return reply({ signature, spec });
}

/** `GET /api/relay`: who sponsors, what it holds, and how many publishes it will still pay for today. */
export async function sponsorStatus(env: SponsorEnv): Promise<Response> {
  const open = await sponsor(env);
  if (!open) return fail(503, CLOSED);
  const lamports = await balance(open);
  if (lamports === null) return fail(503, NO_RPC);
  const { today } = await used(open.db, "", nowS());
  const status = {
    relayer: open.relayer.address,
    lamports,
    remainingToday: lamports < open.minLamports ? 0 : Math.max(0, open.perDay - today),
    perWallet: open.perWallet,
    perPublishLamports: PER_PUBLISH_LAMPORTS,
  };
  return reply(status, 200, "public, max-age=15");
}
