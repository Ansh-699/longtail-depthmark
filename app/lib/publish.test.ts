import { readFileSync } from "node:fs";
import { generateKeyPairSigner, getSignatureFromTransaction, getTransactionDecoder } from "@solana/kit";
import { coSign, decodeRelayRequest, keyPairSigner, noSigner } from "rollup-kit-web";
import { afterEach, expect, it, vi } from "vitest";

import { LAYOUT, specPda, registryPda, PLACEHOLDER_PROGRAM_ID } from "../../clients/depthmark/src/index.js";
import { checkRelay } from "../../workers/src/relay.js";
import { nextIndexId, publish } from "./publish.js";
import { canonical, DEFAULT_RULE } from "./rule.js";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

const program = PLACEHOLDER_PROGRAM_ID;
const fixture = JSON.parse(readFileSync(new URL("../../clients/depthmark/fixtures/depthmark.json", import.meta.url), "utf8"));
const rule = { ...DEFAULT_RULE, categories: ["artificial-intelligence"] };

/** What the relay was sent: the header it would authenticate and the index the transaction creates. */
interface Sent { authorization: string | null; spec: string; signature: string }

/**
 * A relay and a Solana RPC behind `fetch`, with fresh disposable keys. No
 * bytes leave the test. `counts` are the registry's `indexCount` at each
 * read (the last one repeats); `relay` answers each checked and co-signed
 * transaction, or by default accepts it.
 */
async function world(counts: number[], relay?: (sent: Sent, nth: number) => Response | undefined) {
  const relayer = await generateKeyPairSigner();
  const creator = await generateKeyPairSigner();
  vi.stubEnv("NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID", program);
  vi.stubEnv("NEXT_PUBLIC_RELAYER", relayer.address);
  vi.stubEnv("NEXT_PUBLIC_L1_RPC_URL", "http://rpc.invalid");
  const sent: Sent[] = [];
  const seen = { reads: 0, confirmed: [] as string[] };
  vi.stubGlobal("fetch", async (url: string, options: RequestInit) => {
    const payload = JSON.parse(String(options.body));
    if (url === "/api/relay") {
      expect(options.method).toBe("POST");
      expect(Object.keys(payload)).toEqual(["transaction"]);
      const wire = Buffer.from(payload.transaction, "base64");
      const check = await checkRelay(wire, { program, relayer: relayer.address });
      if (!check.ok) throw new Error(check.reason);
      expect(check.creator).toBe(creator.address);
      const signed = await coSign(wire, relayer);
      const request = await decodeRelayRequest(signed);
      expect(request.signed).toEqual([relayer.address, creator.address]);
      expect(Buffer.from(request.instructions[0].data!).subarray(41).toString()).toBe(canonical(rule));
      const signature = getSignatureFromTransaction(getTransactionDecoder().decode(signed));
      sent.push({ authorization: new Headers(options.headers).get("authorization"), spec: check.spec, signature });
      return relay?.(sent.at(-1)!, sent.length) ?? Response.json({ signature, spec: check.spec }, { status: 202 });
    }
    expect(String(url)).toMatch(/^http:\/\/rpc\.invalid\/?$/);
    const reply = (value: unknown) => Response.json({ jsonrpc: "2.0", id: payload.id, result: { context: { slot: 7 }, value } });
    switch (payload.method) {
      case "getMultipleAccounts": {
        expect(payload.params[0]).toEqual([await registryPda(program)]);
        const registry = Buffer.from(fixture.samples.registry.hex, "hex");
        registry.writeUInt32LE(counts[Math.min(seen.reads++, counts.length - 1)], LAYOUT.Registry.fields.index_count);
        return reply([{ owner: program, data: [registry.toString("base64"), "base64"], lamports: 1, executable: false }]);
      }
      case "getLatestBlockhash":
        return reply({ blockhash: "11111111111111111111111111111111", lastValidBlockHeight: 100 });
      case "getSignatureStatuses":
        seen.confirmed.push(payload.params[0][0]);
        return reply([{ err: null, confirmationStatus: "confirmed" }]);
      default:
        throw new Error("Unexpected RPC method");
    }
  });
  return { wallet: keyPairSigner(creator), sent, seen };
}

const refusal = (status: number, error: string) => Response.json({ error }, { status });

it("signs the previewed rule and waits for Solana even if the relay lost the RPC response", async () => {
  const { wallet, sent, seen } = await world([1]);
  const result = await publish(rule, "AI agents", wallet, { token: "disposable" });
  const spec = await specPda(program, 2);
  // The email path presents its Privy token.
  expect(sent).toEqual([{ authorization: "Bearer disposable", spec, signature: result.signature }]);
  expect(seen.confirmed).toEqual([result.signature]);
  expect(result).toEqual({ id: 2, signature: sent[0].signature, spec });
});

it("sends no authorization header for a browser wallet: its signature is the proof", async () => {
  for (const options of [undefined, {}, { token: null }, { token: "" }]) {
    const { wallet, sent } = await world([1]);
    const result = await publish(rule, "AI agents", wallet, options);
    expect(sent).toEqual([{ authorization: null, spec: await specPda(program, 2), signature: result.signature }]);
  }
});

it("rebuilds once for the next id when another publish took this one", async () => {
  // The registry counts the other publish by the time it is read again.
  const { wallet, sent, seen } = await world([1, 2], (_sent, nth) => nth === 1 ? refusal(409, "rebuild") : undefined);
  const told = vi.fn();
  const result = await publish(rule, "AI agents", wallet, { onRebuild: told });
  expect(sent.map((s) => s.spec)).toEqual([await specPda(program, 2), await specPda(program, 3)]);
  expect(result).toEqual({ id: 3, signature: sent[1].signature, spec: await specPda(program, 3) });
  // Only the transaction the relay accepted is waited for.
  expect(seen.confirmed).toEqual([sent[1].signature]);
  expect(told).toHaveBeenCalledTimes(1);
});

it("stops after one rebuild: a second conflict is reported, not retried", async () => {
  const { wallet, sent, seen } = await world([1, 2, 3], () => refusal(409, "rebuild"));
  await expect(publish(rule, "AI agents", wallet)).rejects.toThrow(/took the next index id twice.*Nothing was published/);
  expect(sent.map((s) => s.spec)).toEqual([await specPda(program, 2), await specPda(program, 3)]);
  expect(seen.confirmed).toEqual([]);
});

it("reads the registry again before rebuilding even when it has not moved", async () => {
  const { wallet, sent, seen } = await world([1], (_sent, nth) => nth === 1 ? refusal(409, "rebuild") : undefined);
  const result = await publish(rule, "AI agents", wallet, { rebuildWaitMs: 0 });
  // The reservation in the way was released: the same id is free again.
  expect(seen.reads).toBe(2);
  expect(sent.map((s) => s.spec)).toEqual([await specPda(program, 2), await specPda(program, 2)]);
  expect(result.id).toBe(2);
});

it("shows the relay's own sentence for any other refusal and does not retry", async () => {
  const cases: [number, string][] = [
    [503, "Sponsor wallet is empty today"],
    [429, "The relay publishes up to 2 indices per wallet."],
    [409, "Preview this rule first"],
    [502, "Transaction simulation failed"],
  ];
  for (const [status, sentence] of cases) {
    const { wallet, sent, seen } = await world([1, 2], () => refusal(status, sentence));
    await expect(publish(rule, "AI agents", wallet)).rejects.toThrow(sentence);
    expect(sent).toHaveLength(1);
    expect(seen.reads).toBe(1);
    expect(seen.confirmed).toEqual([]);
  }
  // An answer that is not JSON, or a success without a signature, is still a refusal.
  for (const answer of [() => new Response("bad gateway", { status: 502 }), () => Response.json({}, { status: 200 })]) {
    const { wallet, sent } = await world([1], answer);
    await expect(publish(rule, "AI agents", wallet)).rejects.toThrow("The relay refused the transaction.");
    expect(sent).toHaveLength(1);
  }
});

it("asks for no signature without a wallet or with a rule the service would refuse", async () => {
  const { wallet, sent, seen } = await world([1]);
  await expect(publish(rule, "AI agents", noSigner)).rejects.toThrow("Connect a wallet first.");
  await expect(publish({ ...rule, top: 4 }, "AI agents", wallet)).rejects.toThrow(/5 to 25 tokens/);
  expect([sent.length, seen.reads]).toEqual([0, 0]);
});

it("checks the create pause and registry boundary before requesting a signature", () => {
  expect(nextIndexId({indexCount: 8190, pause: 2})).toBe(8191);
  expect(() => nextIndexId({indexCount: 8191, pause: 0})).toThrow(/no index IDs/);
  expect(() => nextIndexId({indexCount: 1, pause: 3})).toThrow(/paused/);
});
