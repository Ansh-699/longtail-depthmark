/**
 * Depthmark's Worker: the relay for `CreateIndex`, a cached proxy to the
 * service's read API, and the daily note writer.
 *
 * | Route | |
 * | --- | --- |
 * | `POST /api/relay` | a creator's signed `CreateIndex`; the relayer co-signs and sends it |
 * | `GET /api/index/*`, `/api/indices`, `/api/token/*` | the service's `/v1/...`, cached 5 s |
 * | `POST /api/preview` | the service's preview, for signed-in users |
 * | `GET /api/note/{id}` | today's note for an index, if one passed its checks |
 *
 */
import { createKeyPairSignerFromBytes, getSignatureFromTransaction, getTransactionDecoder, type Address } from "@solana/kit";
import { coSign } from "rollup-kit-web";

import { importVerificationKey, verifyPrivyToken } from "./auth.js";
import { NOTE_SCHEMA, NOTE_TTL_SECONDS, noteKey, writeNote, type NoteModel } from "./notes.js";
import { MAX_PER_USER, checkRelay } from "./relay.js";

// The few binding methods used, so the Worker needs no types package.
interface Kv {
  get(key: string): Promise<string | null>;
  put(key: string, value: string, options?: { expirationTtl?: number }): Promise<void>;
  delete(key: string): Promise<void>;
}
interface D1 {
  prepare(sql: string): { bind(...values: unknown[]): { first<T>(): Promise<T | null>; run(): Promise<unknown> } };
}
interface Ai {
  run(model: string, input: unknown): Promise<{ response?: unknown }>;
}

export interface Env {
  DB: D1;
  NOTES: Kv;
  AI: Ai;
  DEPTHMARK_API_URL: string;
  DEPTHMARK_PROGRAM_ID: string;
  L1_RPC_URL: string;
  PRIVY_APP_ID: string;
  /** The app's verification key (PEM). */
  PRIVY_VERIFICATION_KEY: string;
  /** Secret: the relayer's key as a JSON array of 64 bytes. */
  RELAYER_KEYPAIR_JSON: string;
  /** Secret, shared with the service. */
  SERVICE_TOKEN: string;
  ANTHROPIC_API_KEY?: string;
  ANTHROPIC_MODEL?: string;
}

const ATTRIBUTION = "Data by CoinGecko API. On-chain data provided by GeckoTerminal.";
const MODEL = "@cf/meta/llama-3.3-70b-instruct-fp8-fast";

const reply = (body: unknown, status = 200, headers: Record<string, string> = {}) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json", ...headers } });

/** Workers AI behind the note writer's one-function interface. */
export const workersAi =
  (ai: Ai): NoteModel =>
  async ({ system, user }) => {
    const answer = await ai.run(MODEL, {
      messages: [
        { role: "system", content: system },
        { role: "user", content: user },
      ],
      response_format: { type: "json_schema", json_schema: NOTE_SCHEMA },
      temperature: 0.2,
    });
    return typeof answer.response === "string" ? answer.response : JSON.stringify(answer.response ?? "");
  };

/** Length limits are enforced by parseNote after Claude's structured response. */
export const claude = (key: string, model = "claude-opus-5-5"): NoteModel =>
  async ({ system, user }) => {
    const result = await fetch("https://api.anthropic.com/v1/messages", {
      method: "POST",
      headers: { "anthropic-version": "2023-06-01", "x-api-key": key, "content-type": "application/json" },
      body: JSON.stringify({
        model, system, max_tokens: 750, messages: [{ role: "user", content: user }],
        output_config: { format: { type: "json_schema", schema: {
          ...NOTE_SCHEMA,
          properties: { headline: { type: "string" }, body: { type: "string" }, figures: { type: "array", items: { type: "string" } } },
        } } },
      }),
    });
    if (!result.ok) throw new Error(`Claude returned HTTP ${result.status}`);
    const answer = await result.json() as { content: { type: string; text?: string }[] };
    return answer.content.find((part) => part.type === "text")?.text ?? "";
  };

async function user(request: Request, env: Env): Promise<string | null> {
  const token = request.headers.get("authorization")?.replace(/^Bearer /i, "");
  if (!token) return null;
  try {
    return await verifyPrivyToken(token, await importVerificationKey(env.PRIVY_VERIFICATION_KEY), env.PRIVY_APP_ID);
  } catch {
    return null;
  }
}

async function relay(request: Request, env: Env): Promise<Response> {
  const who = await user(request, env);
  if (!who) return reply({ error: "sign in first" }, 401);
  const body = await request.json().catch(() => null) as { transaction?: string } | null;
  const transaction = body?.transaction;
  if (typeof transaction !== "string" || transaction.length > 1_644) return reply({ error: "Expected one base64 Solana transaction." }, 400);
  let wire: Uint8Array;
  try {
    wire = Uint8Array.from(atob(transaction), (c) => c.charCodeAt(0));
    if (wire.length > 1_232) return reply({ error: "Transaction exceeds one packet." }, 400);
  } catch {
    return reply({ error: "transaction: base64 expected" }, 400);
  }

  const relayer = await createKeyPairSignerFromBytes(Uint8Array.from(JSON.parse(env.RELAYER_KEYPAIR_JSON) as number[]));
  const check = await checkRelay(wire, { program: env.DEPTHMARK_PROGRAM_ID as Address, relayer: relayer.address });
  if (!check.ok) return reply({ error: check.reason }, 400);

  const signed = await coSign(wire, relayer);
  const signature = getSignatureFromTransaction(getTransactionDecoder().decode(signed));
  // A separate count and insert would let simultaneous requests spend
  // the same remaining allowance. Reserve before broadcasting.
  const reserved = await env.DB.prepare(
    "INSERT OR IGNORE INTO relays (privy_user, creator, spec, signature, created_at) SELECT ?, ?, ?, ?, ? WHERE (SELECT COUNT(*) FROM relays WHERE privy_user = ?) < ? RETURNING signature",
  ).bind(who, check.creator, check.spec, signature, Math.floor(Date.now() / 1000), who, MAX_PER_USER).first();
  if (!reserved) {
    const old = await env.DB.prepare("SELECT signature FROM relays WHERE privy_user = ? AND signature = ?").bind(who, signature).first();
    return old ? reply({ signature, spec: check.spec }) : reply({ error: `The relay publishes up to ${MAX_PER_USER} indices per account.` }, 429);
  }
  // Match the commitment used by Kit when the browser requested this blockhash.
  const sent = await fetch(env.L1_RPC_URL, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "sendTransaction", params: [btoa(Array.from(signed, (b) => String.fromCharCode(b)).join("")), { encoding: "base64", preflightCommitment: "confirmed" }] }),
  }).catch(() => null);
  const answer = await sent?.json().catch(() => null) as { result?: string; error?: { message?: string } } | null;
  if (answer?.error) {
    await env.DB.prepare("DELETE FROM relays WHERE signature = ?").bind(signature).run();
    return reply({ error: answer.error.message ?? "The transaction was refused." }, 502);
  }
  // A transport failure may have happened after forwarding. The browser
  // confirms this signature on chain before it calls the index published.
  return reply({ signature, spec: check.spec }, answer?.result === signature ? 200 : 202);
}

/** `/api/x` to the service's `/v1/x`. */
async function proxy(request: Request, env: Env, path: string): Promise<Response> {
  const upstream = await fetch(`${env.DEPTHMARK_API_URL.replace(/\/$/, "")}/v1${path}`, {
    method: request.method,
    headers: { "content-type": "application/json", authorization: `Bearer ${env.SERVICE_TOKEN}` },
    body: request.method === "POST" ? await request.text() : undefined,
  });
  // Five seconds: a level ticks every few, and nothing is kept longer.
  return new Response(upstream.body, { status: upstream.status, headers: { "content-type": "application/json", "cache-control": request.method === "GET" ? "public, max-age=5" : "no-store" } });
}

export async function writeNotes(env: Env): Promise<{ written: number; rejected: number }> {
  const base = env.DEPTHMARK_API_URL.replace(/\/$/, "");
  const headers = { authorization: `Bearer ${env.SERVICE_TOKEN}` };
  const list = await fetch(`${base}/v1/indices`, { headers });
  if (!list.ok) throw new Error(`Index service returned HTTP ${list.status}`);
  const { indices } = (await list.json()) as { indices: { id: number; status: string }[] };
  const model = env.ANTHROPIC_API_KEY ? claude(env.ANTHROPIC_API_KEY, env.ANTHROPIC_MODEL) : workersAi(env.AI);
  let [written, rejected] = [0, 0];
  for (const { id, status } of indices) {
    if (status !== "active") continue;
    const response = await fetch(`${base}/v1/index/${id}/week`, { headers }).catch(() => null);
    const facts = response?.ok ? await response.json().catch(() => null) as { id: number; asOf?: number; status: string } | null : null;
    const now = () => Math.floor(Date.now() / 1000);
    const expiry = (facts?.asOf ?? 0) + NOTE_TTL_SECONDS - 60;
    if (!facts || facts.id !== id || facts.status !== "active" || !Number.isSafeInteger(facts.asOf) || facts.asOf! > now() || expiry < now() + 60) {
      await env.NOTES.delete(noteKey(id));
      rejected++;
      continue;
    }
    const result = await writeNote(facts, model);
    const remaining = expiry - now();
    if ("note" in result && remaining >= 60) {
      await env.NOTES.put(noteKey(id), JSON.stringify({ ...result.note, attribution: ATTRIBUTION }), { expirationTtl: remaining });
      written++;
    } else {
      // No note is better than a wrong one: yesterday's is removed too.
      await env.NOTES.delete(noteKey(id));
      console.warn(`Note for index ${id} rejected`);
      rejected++;
    }
  }
  return { written, rejected };
}

export default {
  async fetch(request: Request, env: Env): Promise<Response> {
    const { pathname } = new URL(request.url);
    if (request.method === "POST" && pathname === "/api/relay") return relay(request, env);
    if (request.method === "POST" && pathname === "/api/preview") return (await user(request, env)) ? proxy(request, env, "/preview") : reply({ error: "sign in first" }, 401);
    if (request.method !== "GET") return reply({ error: "not found" }, 404);
    const note = /^\/api\/note\/(\d+)$/.exec(pathname);
    if (note) {
      const stored = await env.NOTES.get(noteKey(Number(note[1])));
      return stored ? new Response(stored, { headers: { "content-type": "application/json", "cache-control": "no-store" } }) : reply({ error: "no note today" }, 404);
    }
    if (pathname === "/api/indices" || /^\/api\/(index|token)\/[A-Za-z0-9/]+$/.test(pathname)) return proxy(request, env, pathname.slice(4));
    return reply({ error: "not found" }, 404);
  },

  async scheduled(_controller: unknown, env: Env, context: { waitUntil(promise: Promise<unknown>): void }) {
    context.waitUntil(writeNotes(env));
  },
};
