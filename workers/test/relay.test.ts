import {
  AccountRole,
  address,
  appendTransactionMessageInstructions,
  blockhash,
  compileTransaction,
  compressTransactionMessageUsingAddressLookupTables,
  createTransactionMessage,
  getTransactionEncoder,
  setTransactionMessageFeePayer,
  setTransactionMessageLifetimeUsingBlockhash,
  type Address,
  type Instruction,
} from "@solana/kit";
import { describe, expect, it } from "vitest";

import { createIndex, PLACEHOLDER_PROGRAM_ID, setPause, specPda } from "../../clients/depthmark/src/index.js";
import { importVerificationKey, verifyPrivyToken } from "../src/auth.js";
import { COMPUTE_BUDGET_PROGRAM, SYSTEM_PROGRAM, checkCreateIndex } from "../src/relay.js";

const program = PLACEHOLDER_PROGRAM_ID;
const relayer = address("AKnL4NNf3DGWZJS6cPknBuEGnVsV4A4m5tgebLHaRSZ9");
const creator = address("8SFqwqnq4whPhs8icwHA2hQg3hUoN1qrCLK1SBx3WKwe");
const mallory = address("EdmxWPmx2WH6WgFfTdu9xfkYf3k1g5wD1zccTVySEEh1");
const index = { id: 1, minN: 5, topN: 20, capBps: 2500, impactBps: 200, name: "AI agents", rule: '{"v":1}' };

/** A serialized, unsigned transaction: what a browser sends to the relay. */
function wire(feePayer: Address, instructions: Instruction[], version: 0 | "legacy" = "legacy", tables?: Record<Address, Address[]>): Uint8Array {
  // The message type depends on the version; the bytes are what is tested.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let message: any = createTransactionMessage({ version: version as 0 });
  message = setTransactionMessageFeePayer(feePayer, message);
  message = setTransactionMessageLifetimeUsingBlockhash({ blockhash: blockhash("11111111111111111111111111111111"), lastValidBlockHeight: 1n }, message);
  message = appendTransactionMessageInstructions(instructions, message);
  if (tables) message = compressTransactionMessageUsingAddressLookupTables(message, tables);
  return new Uint8Array(getTransactionEncoder().encode(compileTransaction(message)));
}

const computeLimit: Instruction = { programAddress: COMPUTE_BUDGET_PROGRAM, data: Uint8Array.from([2, 0x40, 0x0d, 0x03, 0x00]) };
const computePrice: Instruction = { programAddress: COMPUTE_BUDGET_PROGRAM, data: Uint8Array.from([3, 1, 0, 0, 0, 0, 0, 0, 0]) };
/** `SystemProgram.transfer` of the relayer's lamports to Mallory. */
const drain: Instruction = {
  programAddress: SYSTEM_PROGRAM,
  accounts: [
    { address: relayer, role: AccountRole.WRITABLE_SIGNER },
    { address: mallory, role: AccountRole.WRITABLE },
  ],
  data: Uint8Array.from([2, 0, 0, 0, 0, 202, 154, 59, 0, 0, 0, 0]),
};

describe("the relay's check", () => {
  const check = (bytes: Uint8Array) => checkCreateIndex(bytes, { program, relayer });
  const reason = (bytes: Uint8Array) => {
    const result = check(bytes);
    return result.ok ? "ok" : result.reason;
  };

  it("accepts a creator's CreateIndex that the relayer pays for", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    const expected = { ok: true, creator, spec: await specPda(program, 1) };
    expect(check(wire(relayer, [create]))).toEqual(expected);
    // With a compute budget, in a version 0 transaction too.
    expect(check(wire(relayer, [computeLimit, computePrice, create]))).toEqual(expected);
    expect(check(wire(relayer, [create, computeLimit], 0))).toEqual(expected);
  });

  it("refuses anything that would spend the relayer's signature elsewhere", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    // A transfer of the relayer's lamports riding along.
    expect(reason(wire(relayer, [create, drain]))).toBe("an instruction for another program");
    expect(reason(wire(relayer, [drain, create]))).toBe("an instruction for another program");
    expect(reason(wire(relayer, [drain]))).toBe("exactly the relayer and the creator sign");
    // Two indices in one transaction.
    const second = await createIndex(program, { payer: relayer, creator, ...index, id: 2 });
    expect(reason(wire(relayer, [create, second]))).toBe("more than one instruction for the program");
    // Another instruction of the same program.
    const pause = await setPause(program, { signer: creator, flags: 3 });
    expect(reason(wire(relayer, [pause]))).toBe("not CreateIndex");
    expect(reason(wire(relayer, [create, pause]))).toBe("more than one instruction for the program");
    // The same instruction for some other program.
    expect(reason(wire(relayer, [{ ...create, programAddress: mallory }]))).toBe("an instruction for another program");
    // Nothing to relay at all.
    expect(reason(wire(relayer, [computeLimit]))).toBe("exactly the relayer and the creator sign");
  });

  it("refuses a transaction whose signers or payer are not the two it expects", async () => {
    // Someone else's fee payer.
    const own = await createIndex(program, { payer: creator, creator: mallory, ...index });
    expect(reason(wire(creator, [own]))).toBe("the relayer is not the fee payer");
    // The relayer pays the fee but not the rent: not the shape it signs.
    const split = await createIndex(program, { payer: creator, creator, ...index });
    expect(reason(wire(relayer, [split]))).toBe("the relayer does not pay the rent");
    // The relayer as its own creator: an index in the relay's name.
    const self = await createIndex(program, { payer: relayer, creator: relayer, ...index });
    expect(reason(wire(relayer, [self]))).toBe("exactly the relayer and the creator sign");
    // A third signer.
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    const extra: Instruction = { ...create, accounts: [...(create.accounts ?? []), { address: mallory, role: AccountRole.READONLY_SIGNER }] };
    expect(reason(wire(relayer, [extra]))).toBe("exactly the relayer and the creator sign");
    // Accounts added or removed.
    const padded: Instruction = { ...create, accounts: [...(create.accounts ?? []), { address: mallory, role: AccountRole.READONLY }] };
    expect(reason(wire(relayer, [padded]))).toBe("CreateIndex takes five accounts");
    const noSystem: Instruction = { ...create, accounts: (create.accounts ?? []).map((meta, i) => (i === 4 ? { address: mallory, role: AccountRole.READONLY } : meta)) };
    expect(reason(wire(relayer, [noSystem]))).toBe("the last account is not the System program");
    // A compute budget instruction that names accounts is not one.
    const odd: Instruction = { ...computeLimit, accounts: [{ address: mallory, role: AccountRole.WRITABLE }] };
    expect(reason(wire(relayer, [odd, create]))).toBe("a compute budget instruction takes no accounts");
  });

  it("refuses lookup tables and bytes that are not a transaction", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    const table = address("4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi");
    const spec = await specPda(program, 1);
    expect(reason(wire(relayer, [create], 0, { [table]: [spec] }))).toBe("address lookup tables are not accepted");
    expect(reason(new Uint8Array([1, 2, 3]))).toBe("not a transaction");
    expect(reason(new Uint8Array())).toBe("not a transaction");
  });
});

describe("Privy tokens", () => {
  const b64url = (bytes: Uint8Array | string) => Buffer.from(bytes).toString("base64url");

  async function setup() {
    const pair = await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, ["sign", "verify"]);
    const spki = Buffer.from(await crypto.subtle.exportKey("spki", pair.publicKey)).toString("base64");
    const pem = `-----BEGIN PUBLIC KEY-----\n${spki.replace(/(.{64})/g, "$1\n")}\n-----END PUBLIC KEY-----`;
    const sign = async (claims: object, header: object = { alg: "ES256", typ: "JWT" }, key = pair.privateKey) => {
      const body = `${b64url(JSON.stringify(header))}.${b64url(JSON.stringify(claims))}`;
      const signature = await crypto.subtle.sign({ name: "ECDSA", hash: "SHA-256" }, key, new TextEncoder().encode(body));
      return `${body}.${b64url(new Uint8Array(signature))}`;
    };
    return { key: await importVerificationKey(pem), sign };
  }

  const claims = { iss: "privy.io", aud: "app-123", sub: "did:privy:alice", exp: 2_000 };

  it("returns the user of a valid token", async () => {
    const { key, sign } = await setup();
    expect(await verifyPrivyToken(await sign(claims), key, "app-123", 1_000)).toBe("did:privy:alice");
    expect(await verifyPrivyToken(await sign({ ...claims, aud: ["other", "app-123"] }), key, "app-123", 1_999)).toBe("did:privy:alice");
  });

  it("refuses a token that is expired, for another app, from another issuer or without a user", async () => {
    const { key, sign } = await setup();
    await expect(verifyPrivyToken(await sign(claims), key, "app-123", 2_000)).rejects.toThrow("expired");
    await expect(verifyPrivyToken(await sign({ ...claims, exp: undefined }), key, "app-123", 1_000)).rejects.toThrow("expired");
    await expect(verifyPrivyToken(await sign(claims), key, "app-999", 1_000)).rejects.toThrow("wrong audience");
    await expect(verifyPrivyToken(await sign({ ...claims, iss: "evil.example" }), key, "app-123", 1_000)).rejects.toThrow("wrong issuer");
    await expect(verifyPrivyToken(await sign({ ...claims, sub: "" }), key, "app-123", 1_000)).rejects.toThrow("no subject");
  });

  it("refuses a token it did not sign", async () => {
    const { key, sign } = await setup();
    const other = await setup();
    const token = await sign(claims);
    // Signed by another key.
    await expect(verifyPrivyToken(await other.sign(claims), key, "app-123", 1_000)).rejects.toThrow("bad signature");
    // The claims changed after signing.
    const [header, , signature] = token.split(".");
    const forged = `${header}.${b64url(JSON.stringify({ ...claims, sub: "did:privy:mallory" }))}.${signature}`;
    await expect(verifyPrivyToken(forged, key, "app-123", 1_000)).rejects.toThrow("bad signature");
    // The "none" algorithm, and one that is not ES256.
    await expect(verifyPrivyToken(`${b64url(JSON.stringify({ alg: "none" }))}.${token.split(".")[1]}.`, key, "app-123", 1_000)).rejects.toThrow("wrong algorithm");
    await expect(verifyPrivyToken(await sign(claims, { alg: "HS256" }), key, "app-123", 1_000)).rejects.toThrow("wrong algorithm");
    // Not a token at all.
    for (const junk of ["", "a.b", "a.b.c", "....."]) await expect(verifyPrivyToken(junk, key, "app-123", 1_000)).rejects.toThrow("not a token");
  });
});
