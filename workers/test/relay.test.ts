import {
  AccountRole,
  address,
  appendTransactionMessageInstructions,
  blockhash,
  compileTransaction,
  compressTransactionMessageUsingAddressLookupTables,
  createTransactionMessage,
  generateKeyPairSigner,
  getTransactionDecoder,
  getTransactionEncoder,
  partiallySignTransaction,
  setTransactionMessageFeePayer,
  setTransactionMessageLifetimeUsingBlockhash,
  signBytes,
  type Address,
  type Instruction,
  type KeyPairSigner,
} from "@solana/kit";
import { COMPUTE_BUDGET_PROGRAM_ID, SYSTEM_PROGRAM_ID, coSign, computeUnitLimit, computeUnitPrice, decodeRelayRequest } from "rollup-kit-web";
import { describe, expect, it } from "vitest";

import { createIndex, PLACEHOLDER_PROGRAM_ID, setPause, specPda } from "../../clients/depthmark/src/index.js";
import { importVerificationKey, verifyPrivyToken } from "../src/auth.js";
import { MAX_MICRO_LAMPORTS_PER_CU, checkRelay, decodeCreateIndex, readRelay } from "../src/relay.js";

const program = PLACEHOLDER_PROGRAM_ID;
const relayerKey = await generateKeyPairSigner();
const creatorKey = await generateKeyPairSigner();
const relayer = relayerKey.address;
const creator = creatorKey.address;
const mallory = address("EdmxWPmx2WH6WgFfTdu9xfkYf3k1g5wD1zccTVySEEh1");
const index = { id: 1, minN: 5, topN: 20, capBps: 2500, impactBps: 200, name: "AI agents", rule: '{"v":1}' };

/**
 * A serialized transaction signed by `signers` only: what a browser sends
 * to the relay is signed by the creator and not yet by the relayer.
 */
async function wire(feePayer: Address, instructions: Instruction[], version: 0 | "legacy" = "legacy", tables?: Record<Address, Address[]>, signers: KeyPairSigner[] = [creatorKey]): Promise<Uint8Array> {
  // The message type depends on the version; the bytes are what is tested.
  // eslint-disable-next-line @typescript-eslint/no-explicit-any
  let message: any = createTransactionMessage({ version: version as 0 });
  message = setTransactionMessageFeePayer(feePayer, message);
  message = setTransactionMessageLifetimeUsingBlockhash({ blockhash: blockhash("11111111111111111111111111111111"), lastValidBlockHeight: 1n }, message);
  message = appendTransactionMessageInstructions(instructions, message);
  if (tables) message = compressTransactionMessageUsingAddressLookupTables(message, tables);
  const transaction = compileTransaction(message);
  const mine = signers.filter((signer) => signer.address in transaction.signatures);
  const signed = mine.length ? await partiallySignTransaction(mine.map((signer) => signer.keyPair), transaction) : transaction;
  return new Uint8Array(getTransactionEncoder().encode(signed));
}

const computeLimit: Instruction = { programAddress: COMPUTE_BUDGET_PROGRAM_ID, data: Uint8Array.from([2, 0x40, 0x0d, 0x03, 0x00]) };
const computePrice: Instruction = { programAddress: COMPUTE_BUDGET_PROGRAM_ID, data: Uint8Array.from([3, 1, 0, 0, 0, 0, 0, 0, 0]) };
/** `SystemProgram.transfer` of the relayer's lamports to Mallory. */
const drain: Instruction = {
  programAddress: SYSTEM_PROGRAM_ID,
  accounts: [
    { address: relayer, role: AccountRole.WRITABLE_SIGNER },
    { address: mallory, role: AccountRole.WRITABLE },
  ],
  data: Uint8Array.from([2, 0, 0, 0, 0, 202, 154, 59, 0, 0, 0, 0]),
};

describe("the relay's check", () => {
  const check = (bytes: Uint8Array) => checkRelay(bytes, { program, relayer });
  const reason = async (bytes: Promise<Uint8Array> | Uint8Array) => {
    const result = await check(await bytes);
    return result.ok ? "ok" : result.reason;
  };

  it("accepts a creator's signed CreateIndex that the relayer pays for", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    const expected = { ok: true, creator, spec: await specPda(program, 1) };
    expect(await check(await wire(relayer, [create]))).toEqual(expected);
    // With a compute budget, in a version 0 transaction too.
    expect(await check(await wire(relayer, [computeLimit, computePrice, create]))).toEqual(expected);
    expect(await check(await wire(relayer, [create, computeLimit], 0))).toEqual(expected);
  });

  it("refuses anything that would spend the relayer's signature elsewhere", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    // A transfer of the relayer's lamports riding along.
    expect(await reason(wire(relayer, [create, drain]))).toBe("an instruction for another program");
    expect(await reason(wire(relayer, [drain, create]))).toBe("an instruction for another program");
    expect(await reason(wire(relayer, [drain]))).toBe("exactly the relayer and the creator sign");
    // Two indices in one transaction.
    const second = await createIndex(program, { payer: relayer, creator, ...index, id: 2 });
    expect(await reason(wire(relayer, [create, second]))).toBe("more than one instruction for the program");
    // Another instruction of the same program.
    const pause = await setPause(program, { signer: creator, flags: 3 });
    expect(await reason(wire(relayer, [pause]))).toBe("not CreateIndex");
    expect(await reason(wire(relayer, [create, pause]))).toBe("more than one instruction for the program");
    // The same instruction for some other program.
    expect(await reason(wire(relayer, [{ ...create, programAddress: mallory }]))).toBe("an instruction for another program");
    // Nothing to relay at all.
    expect(await reason(wire(relayer, [computeLimit]))).toBe("exactly the relayer and the creator sign");
  });

  it("refuses a transaction whose signers or payer are not the two it expects", async () => {
    // Someone else's fee payer.
    const own = await createIndex(program, { payer: creator, creator: mallory, ...index });
    expect(await reason(wire(creator, [own]))).toBe("the relayer is not the fee payer");
    // The relayer pays the fee but not the rent: not the shape it signs.
    const split = await createIndex(program, { payer: creator, creator, ...index });
    expect(await reason(wire(relayer, [split]))).toBe("the relayer does not pay the rent");
    // The relayer as its own creator: an index in the relay's name.
    const self = await createIndex(program, { payer: relayer, creator: relayer, ...index });
    expect(await reason(wire(relayer, [self]))).toBe("exactly the relayer and the creator sign");
    // A third signer.
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    const extra: Instruction = { ...create, accounts: [...(create.accounts ?? []), { address: mallory, role: AccountRole.READONLY_SIGNER }] };
    expect(await reason(wire(relayer, [extra]))).toBe("exactly the relayer and the creator sign");
    // Accounts added or removed.
    const padded: Instruction = { ...create, accounts: [...(create.accounts ?? []), { address: mallory, role: AccountRole.READONLY }] };
    expect(await reason(wire(relayer, [padded]))).toBe("CreateIndex takes five accounts");
    const noSystem: Instruction = { ...create, accounts: (create.accounts ?? []).map((meta, i) => (i === 4 ? { address: mallory, role: AccountRole.READONLY } : meta)) };
    expect(await reason(wire(relayer, [noSystem]))).toBe("the last account is not the System program");
    // A compute budget instruction that names accounts is not one.
    const odd: Instruction = { ...computeLimit, accounts: [{ address: mallory, role: AccountRole.WRITABLE }] };
    expect(await reason(wire(relayer, [odd, create]))).toBe("a compute budget instruction takes no accounts");
  });

  it("refuses a priority fee that would drain the relayer", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    // The fee payer pays limit x price: 1.4 million units at 10^9
    // micro-lamports each is 1.4 SOL of the relayer's for one request.
    const dear = [computeUnitLimit(1_400_000), computeUnitPrice(1_000_000_000n)];
    expect(await reason(wire(relayer, [...dear, create]))).toBe("the priority fee is above what the relay pays");
    expect(await reason(wire(relayer, [create, computeUnitPrice(MAX_MICRO_LAMPORTS_PER_CU + 1n)], 0))).toBe("the priority fee is above what the relay pays");
    // A price that is not a u64 is not one the relay can bound.
    const odd: Instruction = { programAddress: COMPUTE_BUDGET_PROGRAM_ID, data: Uint8Array.from([3, 1, 0, 0, 0]) };
    expect(await reason(wire(relayer, [odd, create]))).toBe("the priority fee is above what the relay pays");
    // Up to the cap it is paid.
    const expected = { ok: true, creator, spec: await specPda(program, 1) };
    expect(await check(await wire(relayer, [computeUnitLimit(1_400_000), computeUnitPrice(MAX_MICRO_LAMPORTS_PER_CU), create]))).toEqual(expected);
  });

  it("accepts a compute unit limit and price and no other compute budget instruction", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    const budget = (...data: number[]): Instruction => ({ programAddress: COMPUTE_BUDGET_PROGRAM_ID, data: Uint8Array.from(data) });
    const refusal = "only a compute unit limit and price are accepted";
    // 0: the deprecated RequestUnits, whose second u32 is a fee the payer is charged.
    expect(await reason(wire(relayer, [budget(0, 0x40, 0x0d, 0x03, 0x00, 0x00, 0xca, 0x9a, 0x3b), create]))).toBe(refusal);
    // 1: RequestHeapFrame. 4: SetLoadedAccountsDataSizeLimit. Anything unknown, and nothing at all.
    expect(await reason(wire(relayer, [budget(1, 0, 0, 4, 0), create]))).toBe(refusal);
    expect(await reason(wire(relayer, [create, budget(4, 0, 0, 1, 0)]))).toBe(refusal);
    expect(await reason(wire(relayer, [budget(5, 0, 0, 0, 0), create]))).toBe(refusal);
    expect(await reason(wire(relayer, [budget(255), create]))).toBe(refusal);
    expect(await reason(wire(relayer, [budget(), create]))).toBe(refusal);
    // A limit that is not a u32 is not a limit.
    expect(await reason(wire(relayer, [budget(2), create]))).toBe(refusal);
    expect(await reason(wire(relayer, [budget(2, 0x40, 0x0d, 0x03, 0x00, 0x00), create]))).toBe(refusal);
    // One refused instruction among accepted ones refuses the transaction.
    expect(await reason(wire(relayer, [computeLimit, computePrice, budget(1, 0, 0, 4, 0), create]))).toBe(refusal);
    expect(await reason(wire(relayer, [computeLimit, computePrice, create]))).toBe("ok");
  });

  it("refuses a CreateIndex the creator has not signed", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    expect(await reason(wire(relayer, [create], "legacy", undefined, []))).toBe("the creator has not signed");
    // A signature by someone else in the creator's place does not count.
    const forged = await wire(relayer, [create], "legacy", undefined, []);
    const transaction = getTransactionDecoder().decode(forged);
    const other = await generateKeyPairSigner();
    const moved = { ...transaction, signatures: { ...transaction.signatures, [creator]: await signBytes(other.keyPair.privateKey, transaction.messageBytes) } };
    expect(await reason(new Uint8Array(getTransactionEncoder().encode(moved)))).toBe("the creator has not signed");
  });

  it("refuses lookup tables and bytes that are not a transaction", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    const table = address("4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi");
    const spec = await specPda(program, 1);
    expect(await reason(wire(relayer, [create], 0, { [table]: [spec] }))).toBe("address lookup tables are not accepted");
    expect(await reason(new Uint8Array([1, 2, 3]))).toBe("not a transaction");
    expect(await reason(new Uint8Array())).toBe("not a transaction");
  });

  it("reads back every field of the CreateIndex it accepted", async () => {
    const fields = { minN: 5, topN: 20, capBps: 2500, impactBps: 200, name: "AI agents", rule: '{"v":1}' };
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    expect(decodeCreateIndex(new Uint8Array(create.data!))).toEqual(fields);
    expect(await readRelay(await wire(relayer, [computeLimit, create]), { program, relayer })).toEqual({ ok: true, creator, spec: await specPda(program, 1), fields });
    // A name that fills all 32 bytes has no terminator; one in another script is still text.
    const long = await createIndex(program, { payer: relayer, creator, ...index, name: "é".repeat(16), rule: '{"v":1,"note":"ü"}' });
    expect(decodeCreateIndex(new Uint8Array(long.data!))).toMatchObject({ name: "é".repeat(16), rule: '{"v":1,"note":"ü"}' });
    // The refusals of the check come through unchanged.
    expect(await readRelay(await wire(relayer, [create, drain]), { program, relayer })).toEqual({ ok: false, reason: "an instruction for another program" });
    expect(await readRelay(new Uint8Array([1, 2, 3]), { program, relayer })).toEqual({ ok: false, reason: "not a transaction" });
  });

  it("refuses CreateIndex data the program could not parse", async () => {
    const data = new Uint8Array((await createIndex(program, { payer: relayer, creator, ...index })).data!);
    const changed = (edit: (bytes: Uint8Array) => Uint8Array | void) => {
      const copy = data.slice();
      return decodeCreateIndex(edit(copy) ?? copy);
    };
    // Bytes after the rule, a rule shorter than its length, no rule, no name, text that is not UTF-8.
    expect(changed((bytes) => Uint8Array.from([...bytes, 0]))).toBeNull();
    expect(changed((bytes) => bytes.subarray(0, bytes.length - 1))).toBeNull();
    expect(changed((bytes) => { bytes[39] = 0; return bytes.subarray(0, 41); })).toBeNull();
    expect(changed((bytes) => { bytes[7] = 0; })).toBeNull();
    expect(changed((bytes) => { bytes[41] = 0xff; })).toBeNull();
    expect(changed((bytes) => { bytes[8] = 0xff; })).toBeNull();
    expect(changed((bytes) => { bytes[0] = 5; })).toBeNull();
    expect(decodeCreateIndex(new Uint8Array())).toBeNull();
    // Refused by the relay too, with the reason.
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    const padded: Instruction = { ...create, data: Uint8Array.from([...data, 0]) };
    expect(await readRelay(await wire(relayer, [padded]), { program, relayer })).toEqual({ ok: false, reason: "CreateIndex data is malformed" });
  });

  it("co-signs a checked transaction into a complete one, and nothing less", async () => {
    const create = await createIndex(program, { payer: relayer, creator, ...index });
    const signed = await coSign(await wire(relayer, [create]), relayerKey);
    const request = await decodeRelayRequest(signed);
    expect(request.signed.sort()).toEqual([relayer, creator].sort());
    // Without the creator's signature the relayer's would not complete it.
    await expect(coSign(await wire(relayer, [create], "legacy", undefined, []), relayerKey)).rejects.toThrow("not signed by");
    // A relayer that is not a signer of the transaction signs nothing.
    const other = await generateKeyPairSigner();
    await expect(coSign(await wire(relayer, [create]), other)).rejects.toThrow("not a signer");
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
