/**
 * A Worker with everything behind it faked in memory: D1 (SQLite with the
 * real migration), Solana's RPC and the index service. Nothing here
 * touches a network.
 */
import { readFileSync } from "node:fs";
import { DatabaseSync, type SQLInputValue } from "node:sqlite";
import {
  appendTransactionMessageInstructions,
  blockhash,
  compileTransaction,
  createKeyPairSignerFromBytes,
  createTransactionMessage,
  getSignatureFromTransaction,
  getTransactionDecoder,
  getTransactionEncoder,
  partiallySignTransaction,
  setTransactionMessageFeePayer,
  setTransactionMessageLifetimeUsingBlockhash,
  type Address,
  type KeyPairSigner,
} from "@solana/kit";
import { decodeRelayRequest } from "rollup-kit-web";
import { vi } from "vitest";

import { createIndex, LAYOUT, PLACEHOLDER_PROGRAM_ID, specPda } from "../../clients/depthmark/src/index.js";
import worker, { type Env } from "../src/index.js";

export const program = PLACEHOLDER_PROGRAM_ID;
export const site = "https://depthmark.ansht.in";
export const service = "https://api.example/depthmark";
/** What devnet charges for a byte of account, with the 128 bytes every account is charged on top. */
export const DEVNET_LAMPORTS_PER_BYTE = 2_575;
export const rentOf = (size: number, perByte = DEVNET_LAMPORTS_PER_BYTE) => (size + 128) * perByte;
let harnesses = 0;
/** What a creator asks for. `rule` is what the service is asked to admit. */
export const index = { minN: 5, topN: 20, capBps: 2500, impactBps: 200, name: "AI agents", rule: '{"v":1,"universe":{"categories":["ai-agents"]}}' };
/** Noon UTC: nothing in a test crosses midnight unless it moves the clock. */
export const NOON = Date.UTC(2026, 11, 14, 12);

export const assets = { fetch: async (request: Request) => new Response(new URL(request.url).pathname) };

export interface Harness {
  env: Env;
  db: DatabaseSync;
  relayer: Address;
  /** Solana as the Worker sees it. */
  chain: {
    lamports: number;
    /** IndexSpec accounts that exist. A transaction that lands adds its own. */
    specs: Set<string>;
    /** How many of the next sends the node refuses at preflight. */
    refuse: number;
    /** The answer to a send is lost: after the node forwarded the transaction (`landed`) or before (`dropped`). */
    lose: false | "landed" | "dropped";
    down: boolean;
    /** Signatures of the transactions the node took. */
    sent: string[];
    /** Sends that reached the node, answered or not. */
    asked: number;
    /** While set, the node holds its answer to every send until this resolves. */
    hold: Promise<void> | null;
    lamportsPerByte: number;
    /** How many times the node was asked what rent costs. */
    rentAsked: number;
  };
  /** Every response body the Worker's fetches produced is the caller's to inspect; this is what went to the node. */
  wires: string[];
  /** The index service's `/v1/admit` and `/v1/preview`. */
  api: {
    admit: { status: number; body: unknown } | null;
    admitted: { authorization: string | null; body: unknown }[];
    previews: { authorization: string | null; body: unknown }[];
    /** The body of the service's `/status`; null: it does not answer. */
    status: unknown;
    /**
     * Admissions are answered only once this many have been asked for. It
     * puts that many requests past every check that only looks, all at
     * once, so that the reservation alone decides between them.
     */
    together: number;
  };
  /** A creator's signed `CreateIndex` for index `id`, as the body the site posts. */
  body(creator: KeyPairSigner, id: number, recent?: string): Promise<string>;
  post(body: string, headers?: Record<string, string>): Promise<Response>;
  publish(creator: KeyPairSigner, id: number): Promise<Response>;
  rows(): { spec: string; identity: string; signature: string | null; state: string }[];
  close(): void;
}

export async function harness(vars: Partial<Env> = {}): Promise<Harness> {
  vi.useFakeTimers({ toFake: ["Date"], now: NOON });
  const db = new DatabaseSync(":memory:");
  db.exec(readFileSync(new URL("../migrations/0001_init.sql", import.meta.url), "utf8"));
  const pair = await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"]);
  const jwk = await crypto.subtle.exportKey("jwk", pair.privateKey);
  const secret = Buffer.concat([Buffer.from(jwk.d!, "base64url"), Buffer.from(jwk.x!, "base64url")]);
  const relayer = (await createKeyPairSignerFromBytes(secret)).address;

  // One node per harness: the Worker remembers a node's rent for an hour.
  const l1 = `https://rpc.example/${++harnesses}`;
  const chain: Harness["chain"] = { lamports: 150_000_000, specs: new Set(), refuse: 0, lose: false, down: false, sent: [], asked: 0, hold: null, lamportsPerByte: DEVNET_LAMPORTS_PER_BYTE, rentAsked: 0 };
  const wires: string[] = [];
  const api: Harness["api"] = { admit: { status: 200, body: { ok: true, expiresAt: NOON / 1000 + 1_800 } }, admitted: [], previews: [], status: null, together: 0 };
  const waiting: (() => void)[] = [];
  vi.stubGlobal("fetch", async (url: string, options: RequestInit = {}) => {
    const authorization = new Headers(options.headers).get("authorization");
    if (url === service + "/v1/admit") {
      api.admitted.push({ authorization, body: JSON.parse(String(options.body)) });
      if (!api.admit) throw new TypeError("connection refused");
      if (api.admitted.length < api.together) await new Promise<void>((resolve) => waiting.push(resolve));
      for (const release of waiting.splice(0)) release();
      return Response.json(api.admit.body, { status: api.admit.status });
    }
    if (url === service + "/status") {
      // Public, and asked for without the service's token.
      if (authorization) throw new Error("a token was sent for the status");
      if (api.status === null) throw new TypeError("connection refused");
      return Response.json(api.status);
    }
    if (url === service + "/v1/preview") {
      const body = JSON.parse(String(options.body));
      api.previews.push({ authorization, body });
      return Response.json({ canonicalRule: body.rule });
    }
    if (url !== l1) throw new Error("unexpected request to " + url);
    // The relayer's key and the service's token stay off the chain's RPC.
    if (authorization) throw new Error("a token was sent to the RPC");
    if (chain.down) throw new TypeError("connection refused");
    const { method, params } = JSON.parse(String(options.body));
    if (method === "getBalance") return Response.json({ result: { context: { slot: 1 }, value: params[0] === relayer ? chain.lamports : 0 } });
    if (method === "getMultipleAccounts") {
      return Response.json({ result: { context: { slot: 1 }, value: (params[0] as string[]).map((spec) => (chain.specs.has(spec) ? { lamports: 11_748_480, owner: program, data: ["", "base64"], executable: false } : null)) } });
    }
    if (method === "getMinimumBalanceForRentExemption") {
      chain.rentAsked++;
      if (params[0] !== LAYOUT.IndexSpec.size) throw new Error("rent was asked for another size");
      return Response.json({ result: rentOf(params[0], chain.lamportsPerByte) });
    }
    if (method !== "sendTransaction") throw new Error("unexpected RPC method " + method);
    if (JSON.stringify(params[1]) !== JSON.stringify({ encoding: "base64", preflightCommitment: "confirmed" })) throw new Error("unexpected send options");
    chain.asked++;
    wires.push(params[0]);
    if (chain.hold) await chain.hold;
    if (chain.refuse > 0) {
      chain.refuse--;
      // A node quotes what it was sent. None of it may reach the visitor.
      return Response.json({ error: { code: -32002, message: "Transaction simulation failed: custom program error: 0x1", data: { transaction: params[0] } } });
    }
    if (chain.lose === "dropped") throw new TypeError("connection reset");
    const wire = Buffer.from(params[0], "base64");
    const request = await decodeRelayRequest(wire);
    // Fully signed, or the node would not take it.
    if (request.signed.length !== request.signers.length) throw new Error("an unsigned transaction was sent");
    const signature = getSignatureFromTransaction(getTransactionDecoder().decode(wire));
    chain.sent.push(signature);
    chain.specs.add(request.instructions.find((instruction) => instruction.programAddress === program)!.accounts![3].address);
    if (chain.lose) throw new TypeError("connection reset");
    return Response.json({ result: signature });
  });

  const env = {
    ASSETS: assets,
    DB: { prepare: (sql: string) => ({ bind: (...args: SQLInputValue[]) => ({
      first: async () => db.prepare(sql).get(...args) ?? null,
      all: async () => ({ results: db.prepare(sql).all(...args) }),
      run: async () => db.prepare(sql).run(...args),
    }) }) },
    DEPTHMARK_API_URL: service,
    DEPTHMARK_PROGRAM_ID: program,
    L1_RPC_URL: l1,
    RELAYER_KEYPAIR_JSON: JSON.stringify([...secret]),
    SERVICE_TOKEN: "s3cret",
    ...vars,
  } as unknown as Env;

  const body = async (creator: KeyPairSigner, id: number, recent = "11111111111111111111111111111111") => {
    const create = await createIndex(program, { ...index, id, payer: relayer, creator: creator.address });
    const message = appendTransactionMessageInstructions(
      [create],
      setTransactionMessageLifetimeUsingBlockhash({ blockhash: blockhash(recent), lastValidBlockHeight: 1n }, setTransactionMessageFeePayer(relayer, createTransactionMessage({ version: "legacy" }))),
    );
    const signed = await partiallySignTransaction([creator.keyPair], compileTransaction(message));
    return JSON.stringify({ transaction: Buffer.from(getTransactionEncoder().encode(signed)).toString("base64") });
  };
  const post = (text: string, headers: Record<string, string> = {}) =>
    worker.fetch(new Request(site + "/api/relay", { method: "POST", headers: { "content-type": "application/json", origin: site, ...headers }, body: text }), env);
  return {
    env, db, relayer, chain, api, wires, body, post,
    publish: async (creator, id) => post(await body(creator, id)),
    rows: () => db.prepare("SELECT spec, identity, signature, state FROM relays ORDER BY created_at, spec").all() as ReturnType<Harness["rows"]>,
    close: () => {
      vi.unstubAllGlobals();
      vi.useRealTimers();
      if (db.isOpen) db.close();
    },
  };
}

export const spec = (id: number) => specPda(program, id);
