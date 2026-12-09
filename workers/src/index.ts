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
 * Never deployed in this round: no account, no keys.
 */
import { createKeyPairFromBytes, getAddressFromPublicKey, getBase64EncodedWireTransaction, getTransactionDecoder, partiallySignTransaction, type Address } from "@solana/kit";

import { importVerificationKey, verifyPrivyToken } from "./auth.js";
import { NOTE_SCHEMA, NOTE_TTL_SECONDS, noteKey, writeNote, type NoteModel } from "./notes.js";
import { MAX_PER_USER, checkCreateIndex } from "./relay.js";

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
}

export const ATTRIBUTION = "Powered by CoinGecko";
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
  const { transaction } = (await request.json().catch(() => ({}))) as { transaction?: string };
  if (typeof transaction !== "string") return reply({ error: "transaction: base64 expected" }, 400);
  let wire: Uint8Array;
  try {
    wire = Uint8Array.from(atob(transaction), (c) => c.charCodeAt(0));
  } catch {
    return reply({ error: "transaction: base64 expected" }, 400);
  }

  const keyPair = await createKeyPairFromBytes(Uint8Array.from(JSON.parse(env.RELAYER_KEYPAIR_JSON) as number[]));
  const relayer = await getAddressFromPublicKey(keyPair.publicKey);
  const check = checkCreateIndex(wire, { program: env.DEPTHMARK_PROGRAM_ID as Address, relayer });
  if (!check.ok) return reply({ error: check.reason }, 400);

  const used = await env.DB.prepare("SELECT COUNT(*) AS n FROM relays WHERE privy_user = ?").bind(who).first<{ n: number }>();
  if ((used?.n ?? 0) >= MAX_PER_USER) return reply({ error: `the relay publishes ${MAX_PER_USER} indices for one account` }, 429);

  const signed = await partiallySignTransaction([keyPair], getTransactionDecoder().decode(wire));
  const sent = await fetch(env.L1_RPC_URL, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "sendTransaction", params: [getBase64EncodedWireTransaction(signed), { encoding: "base64" }] }),
  });
  const answer = (await sent.json()) as { result?: string; error?: { message?: string } };
  if (!answer.result) return reply({ error: answer.error?.message ?? "the transaction was refused" }, 502);
  await env.DB.prepare("INSERT INTO relays (privy_user, creator, spec, signature, created_at) VALUES (?, ?, ?, ?, ?)").bind(who, check.creator, check.spec, answer.result, Math.floor(Date.now() / 1000)).run();
  return reply({ signature: answer.result, spec: check.spec });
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
  const { indices } = (await (await fetch(`${base}/v1/indices`, { headers })).json()) as { indices: { id: number; status: string }[] };
  const model = workersAi(env.AI);
  let [written, rejected] = [0, 0];
  for (const { id, status } of indices) {
    if (status !== "active") continue;
    const facts = await (await fetch(`${base}/v1/index/${id}/week`, { headers })).json();
    const result = await writeNote(facts, model);
    if ("note" in result) {
      await env.NOTES.put(noteKey(id), JSON.stringify({ ...result.note, attribution: ATTRIBUTION }), { expirationTtl: NOTE_TTL_SECONDS });
      written++;
    } else {
      // No note is better than a wrong one: yesterday's is removed too.
      await env.NOTES.delete(noteKey(id));
      console.warn(`note for index ${id} rejected: ${result.rejected}`, result.unsupported ?? "");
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
      return stored ? new Response(stored, { headers: { "content-type": "application/json", "cache-control": "public, max-age=300" } }) : reply({ error: "no note today" }, 404);
    }
    if (pathname === "/api/indices" || /^\/api\/(index|token)\/[A-Za-z0-9/]+$/.test(pathname)) return proxy(request, env, pathname.slice(4));
    return reply({ error: "not found" }, 404);
  },

  async scheduled(_controller: unknown, env: Env, context: { waitUntil(promise: Promise<unknown>): void }) {
    context.waitUntil(writeNotes(env));
  },
};
