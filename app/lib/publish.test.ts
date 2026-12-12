import { readFileSync } from "node:fs";
import { generateKeyPairSigner, getSignatureFromTransaction, getTransactionDecoder } from "@solana/kit";
import { coSign, decodeRelayRequest, keyPairSigner } from "rollup-kit-web";
import { afterEach, expect, it, vi } from "vitest";

import { specPda, registryPda, PLACEHOLDER_PROGRAM_ID } from "../../clients/depthmark/src/index.js";
import { checkRelay } from "../../workers/src/relay.js";
import { nextIndexId, publish } from "./publish.js";
import { canonical, DEFAULT_RULE } from "./rule.js";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});

// The app and relay use fresh disposable keys. No bytes leave the test.
it("signs the previewed rule and waits for Solana even if the relay lost the RPC response", async () => {
  const program = PLACEHOLDER_PROGRAM_ID;
  const relayer = await generateKeyPairSigner();
  const creator = await generateKeyPairSigner();
  const fixture = JSON.parse(readFileSync(new URL("../../clients/depthmark/fixtures/depthmark.json", import.meta.url), "utf8"));
  const registry = Buffer.from(fixture.samples.registry.hex, "hex");
  const rule = { ...DEFAULT_RULE, categories: ["artificial-intelligence"] };
  const spec = await specPda(program, 2);
  vi.stubEnv("NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID", program);
  vi.stubEnv("NEXT_PUBLIC_RELAYER", relayer.address);
  vi.stubEnv("NEXT_PUBLIC_L1_RPC_URL", "http://rpc.invalid");

  let signature = "";
  let confirmed = false;
  vi.stubGlobal("fetch", async (url: string, options: RequestInit) => {
    const payload = JSON.parse(String(options.body));
    if (url === "/api/relay") {
      expect(new Headers(options.headers).get("authorization")).toBe("Bearer disposable");
      const wire = Buffer.from(payload.transaction, "base64");
      expect(await checkRelay(wire, { program, relayer: relayer.address })).toEqual({ ok: true, creator: creator.address, spec });
      const signed = await coSign(wire, relayer);
      const request = await decodeRelayRequest(signed);
      expect(request.signed).toEqual([relayer.address, creator.address]);
      expect(Buffer.from(request.instructions[0].data!).subarray(41).toString()).toBe(canonical(rule));
      signature = getSignatureFromTransaction(getTransactionDecoder().decode(signed));
      return Response.json({ signature }, { status: 202 });
    }
    expect(String(url)).toMatch(/^http:\/\/rpc\.invalid\/?$/);
    const reply = (value: unknown) => Response.json({ jsonrpc: "2.0", id: payload.id, result: { context: { slot: 7 }, value } });
    switch (payload.method) {
      case "getMultipleAccounts":
        expect(payload.params[0]).toEqual([await registryPda(program)]);
        return reply([{ owner: program, data: [registry.toString("base64"), "base64"], lamports: 1, executable: false }]);
      case "getLatestBlockhash":
        return reply({ blockhash: "11111111111111111111111111111111", lastValidBlockHeight: 100 });
      case "getSignatureStatuses":
        expect(payload.params[0]).toEqual([signature]);
        confirmed = true;
        return reply([{ err: null, confirmationStatus: "confirmed" }]);
      default:
        throw new Error("Unexpected RPC method");
    }
  });
  const result = await publish(rule, "AI agents", keyPairSigner(creator), "disposable");
  expect(confirmed).toBe(true);
  expect(result).toEqual({ id: 2, signature, spec });
});


it("checks the create pause and registry boundary before requesting a signature", () => {
  expect(nextIndexId({indexCount: 8190, pause: 2})).toBe(8191);
  expect(() => nextIndexId({indexCount: 8191, pause: 0})).toThrow(/no index IDs/);
  expect(() => nextIndexId({indexCount: 1, pause: 3})).toThrow(/paused/);
});
