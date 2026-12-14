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
 *
 * The relayer's signature completes the transaction: whoever holds it can
 * land the transaction through any node. It therefore leaves the Worker
 * only for a row in state `sent`, which is never deleted and so stays
 * counted against both limits. A reservation (`inflight`) can still be
 * deleted, and is answered without it. The co-signed bytes go to the
 * configured RPC node and nowhere else.
 */
import { createKeyPairSignerFromBytes, getSignatureFromTransaction, getTransactionDecoder, type Address, type KeyPairSigner } from "@solana/kit";
import { coSign } from "rollup-kit-web";

import { LAYOUT } from "../../clients/depthmark/src/accounts.js";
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
 * What one publish costs the relayer for good: 5,000 lamports for each of
 * the two signatures. The IndexSpec's rent, which it also pays, comes back
 * when the index is closed; the cluster says how much that is (`rent`).
 */
export const FEE_LAMPORTS = 2 * 5_000;
/** How long the cluster's answer about rent is reused. */
export const RENT_TTL_MS = 3_600_000;
/**
 * A reservation older than this whose IndexSpec is not on chain is dead: a
 * blockhash is accepted for about a minute, so the transaction can no
 * longer land.
 */
export const STALE_AFTER_S = 150;

const CLOSED = "Publishing is not open yet.";
const EMPTY = "Sponsor wallet is empty today";
const NO_RPC = "Solana devnet did not answer. Try again shortly.";
const REFUSED = "Solana devnet refused the transaction. Rebuild it and try again.";
/** Far below `STALE_AFTER_S`: a reservation is never judged stale while its send is still out. */
const SEND_TIMEOUT_MS = 30_000;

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

const rents = new Map<string, { lamports: number; at: number }>();

/**
 * The rent of one IndexSpec on this cluster, in lamports, or null when the
 * node did not say. Clusters differ: it is asked for, for the account's
 * size, and the answer is kept for an hour.
 */
async function rent(rpc: string): Promise<number | null> {
  const kept = rents.get(rpc);
  if (kept && Date.now() - kept.at < RENT_TTL_MS) return kept.lamports;
  const lamports = await call<number>(rpc, "getMinimumBalanceForRentExemption", [LAYOUT.IndexSpec.size, { commitment: "confirmed" }]).catch(() => null);
  if (lamports === null || !Number.isSafeInteger(lamports) || lamports <= 0) return null;
  rents.set(rpc, { lamports, at: Date.now() });
  return lamports;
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
 * Settles reservations whose send never came back to the Worker (it was
 * cut off in between). One that is older than `STALE_AFTER_S` and whose
 * IndexSpec is not on Solana is deleted: it failed or never landed, its
 * signature was never given out, and it must not hold a limit. One whose
 * IndexSpec exists was paid for and is kept as `sent`. If the node does
 * not answer, nothing is touched.
 *
 * A `sent` row is left alone even when its IndexSpec is absent. Its
 * signature has left the Worker, and an absent spec is also what a publish
 * that landed and was closed again looks like: a creator can close their
 * own index, so freeing such a row would let one wallet publish, close and
 * publish again past both limits, at the relayer's fees each time. The
 * price is one allowance held by a rare lost answer whose transaction
 * never landed.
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

/**
 * `POST /api/relay`, body `{transaction}`: one base64 transaction signed by
 * the creator. Answers `{signature, spec}`: 200 when the node took the
 * transaction, 202 when its answer was lost (the site confirms the
 * signature on chain either way). The same bytes again while the first
 * request is still sending get 202 `{spec}` and no signature.
 */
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
  /** A row for this spec: another transaction must take the next id; the same one again is told where it stands. */
  const taken = async (): Promise<Response | null> => {
    const row = await db.prepare("SELECT signature, state FROM relays WHERE spec = ?").bind(spec).first<{ signature: string | null; state: string }>();
    if (!row) return null;
    if (row.signature !== signature) return fail(409, "rebuild");
    // A reservation can still be deleted: its signature stays here.
    return row.state === "sent" ? reply({ signature, spec }) : reply({ spec }, 202);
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
    signal: AbortSignal.timeout(SEND_TIMEOUT_MS),
  }).catch(() => null);
  const answer = (await sent?.json().catch(() => null)) as { result?: unknown; error?: unknown } | null;
  if (answer?.error) {
    // Refused before it was forwarded: the spec and the allowance are free
    // again, and the signature was given to nobody. The node's own words
    // are not passed on: they can quote the transaction.
    await db.prepare("DELETE FROM relays WHERE spec = ? AND signature = ? AND state = 'inflight'").bind(spec, signature).run();
    return fail(502, REFUSED);
  }
  // The node took the transaction, or its answer was lost after it may
  // have forwarded it. Either way the transaction can land, so it is
  // counted for good, and only then may its signature leave. The browser
  // confirms the signature on chain before it calls the index published.
  const counted = await db.prepare("UPDATE relays SET state = 'sent' WHERE spec = ? AND signature = ? RETURNING spec").bind(spec, signature).first<{ spec: string }>();
  if (!counted) return reply({ spec }, 202);
  return reply({ signature, spec }, answer?.result === signature ? 200 : 202);
}

/** The places the service has for visitors' indices, as its `/status` counts them. */
export interface Places {
  /** How many visitors' indices the service serves at once. */
  visitorPlaces: number;
  /** How many of them are free now. `/v1/admit` refuses a publish at 0. */
  visitorPlacesFree: number;
  /** Seconds a visitor's index is served; null from a service that does not say. */
  visitorTtlS: number | null;
  /** Unix seconds at which the next place comes back; null when unknown or when no visitor's index is served. */
  visitorPlaceFreeAt: number | null;
}

const whole = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

/**
 * The visitors' places in a `/status` body, or null when it does not say.
 * A service older than the `visitorPlaces` fields still reports what they
 * are counted from: `maxLive`, the pinned and the served ids, and the
 * admissions that hold a place.
 */
export function placesOf(status: unknown): Places | null {
  const s = (status ?? {}) as Record<string, unknown>;
  const time = (value: unknown) => (whole(value) && value > 0 ? value : null);
  if (whole(s.visitorPlaces) && whole(s.visitorPlacesFree)) {
    return { visitorPlaces: s.visitorPlaces, visitorPlacesFree: s.visitorPlacesFree, visitorTtlS: time(s.visitorTtlS), visitorPlaceFreeAt: time(s.visitorPlaceFreeAt) };
  }
  if (!whole(s.maxLive) || !Array.isArray(s.pinned) || !Array.isArray(s.served) || !whole(s.admitted)) return null;
  const pinnedServed = s.served.filter((id) => (s.pinned as unknown[]).includes(id)).length;
  return {
    visitorPlaces: Math.max(0, s.maxLive - pinnedServed),
    visitorPlacesFree: Math.max(0, s.maxLive - s.served.length - s.admitted),
    visitorTtlS: null,
    visitorPlaceFreeAt: null,
  };
}

/** The service's own count of its visitors' places, or null when it did not answer in 5 s. */
async function places(base: string | undefined): Promise<Places | null> {
  if (!base) return null;
  const response = await fetch(`${base.replace(/\/+$/, "")}/status`, { headers: { accept: "application/json" }, signal: AbortSignal.timeout(5_000) }).catch(() => null);
  return response?.ok ? placesOf(await response.json().catch(() => null)) : null;
}

/**
 * `GET /api/relay`: who sponsors, what it holds, how many publishes it will
 * still pay for today, and whether the service has a place for one more
 * visitor's index. The site reads this before it asks a wallet to sign.
 * The four `visitor...` fields are absent when the service did not say.
 */
export async function sponsorStatus(env: SponsorEnv): Promise<Response> {
  const open = await sponsor(env);
  if (!open) return fail(503, CLOSED);
  const [lamports, deposit, room] = await Promise.all([balance(open), rent(open.rpc), places(env.DEPTHMARK_API_URL)]);
  if (lamports === null || deposit === null) return fail(503, NO_RPC);
  const { today } = await used(open.db, "", nowS());
  const status = {
    relayer: open.relayer.address,
    lamports,
    remainingToday: lamports < open.minLamports ? 0 : Math.max(0, open.perDay - today),
    perWallet: open.perWallet,
    perPublishLamports: deposit + FEE_LAMPORTS,
    ...room,
  };
  return reply(status, 200, "public, max-age=15");
}
