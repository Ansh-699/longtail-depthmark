import { readFileSync } from "node:fs";
import { AccountRole, address, type AccountMeta, type Address, type Instruction } from "@solana/kit";
import { describe, expect, it } from "vitest";
import { addressBytes, delegationPdas, HYDRA_EPHEMERAL_PROGRAM_ID, MAGIC_PROGRAM_ID, MAGIC_VAULT_ID, programError } from "rollup-kit-web";

import * as dm from "../src/index.js";

// Written by `programs/depthmark/tests/abi_fixtures.rs` from a LiteSVM run in
// rollup mode in which every recorded instruction succeeded.
const fixture = JSON.parse(readFileSync(new URL("../fixtures/depthmark.json", import.meta.url), "utf8"));
const hex = (bytes: ArrayLike<number>) => Buffer.from(Uint8Array.from(bytes)).toString("hex");
const bytes = (h: string) => new Uint8Array(Buffer.from(h, "hex"));

const program = address(fixture.programId);
const input = fixture.inputs;
const pdas = fixture.pdas as Record<string, Address>;
const id: number = input.indexId;
const [admin, guardian, creator, reporter, secondReporter, validator] = [input.admin, input.guardian, input.creator, input.reporter, input.secondReporter, input.validator].map((a: string) => address(a));

/** An instruction in the fixture's form: hex data and `[address, signer, writable]` accounts. */
function plain(ix: Instruction) {
  const signer = (m: AccountMeta) => m.role === AccountRole.READONLY_SIGNER || m.role === AccountRole.WRITABLE_SIGNER;
  const writable = (m: AccountMeta) => m.role === AccountRole.WRITABLE || m.role === AccountRole.WRITABLE_SIGNER;
  return { data: hex(ix.data ?? []), accounts: (ix.accounts ?? []).map((m) => [m.address, signer(m), writable(m)]) };
}
const recorded = (name: string) => {
  const found = fixture.instructions.find((i: { name: string }) => i.name === name);
  if (!found) throw new Error(`no recorded instruction ${name}`);
  return { data: found.data, accounts: found.accounts };
};
const strings = (value: unknown): unknown => JSON.parse(JSON.stringify(value, (_, v) => (typeof v === "bigint" ? v.toString() : v instanceof Uint8Array ? hex(v) : v)));
// The nonces the recorded run made each account at.
const nonce = (name: string) => bytes(input.nonces[name]);
const nonces: dm.IndexNonces = { state: nonce("state"), levels: nonce("levels0") };
const page = (n: 0 | 1): dm.Page => [n, nonce(`board${n}`)];

describe("the client against the Rust fixtures", () => {
  it("knows every program and reader error by its code", () => {
    const names = (table: Record<number, { name: string }>) => Object.fromEntries(Object.entries(table).map(([code, { name }]) => [name, Number(code)]));
    expect(names(dm.DEPTHMARK_ERRORS)).toEqual(fixture.errors);
    expect(names(dm.READ_ERRORS)).toEqual(fixture.readErrors);
    for (const [name, code] of Object.entries({ ...fixture.errors, ...fixture.readErrors } as Record<string, number>)) {
      expect(dm.explain({ InstructionError: [0, { Custom: code }] })?.name).toBe(name);
      expect(dm.explain(`Program log: custom program error: 0x${code.toString(16)}`)?.code).toBe(code);
    }
    // The kit's errors are in the same table and nothing else is.
    expect(dm.explain({ InstructionError: [0, { Custom: 0x6b04 }] })?.name).toBe("Unauthorized");
    expect(dm.explain({ InstructionError: [0, { Custom: 0x6b0a }] })?.name).toBe("AddressTaken");
    expect(dm.explain({ InstructionError: [0, { Custom: 1 }] })).toBeNull();
    expect(programError("no error here", dm.ALL_ERRORS)).toBeNull();
  });

  it("uses the program's opcodes and constants", () => {
    expect(dm.PLACEHOLDER_PROGRAM_ID).toBe(fixture.programId);
    expect(dm.OPCODE).toEqual(fixture.opcodes);
    expect(HYDRA_EPHEMERAL_PROGRAM_ID).toBe(pdas.hydraProgram);
    expect(MAGIC_VAULT_ID).toBe(pdas.magicVault);
    expect(MAGIC_PROGRAM_ID).toBe(pdas.magicProgram);
    const ours = {
      maxConstituents: dm.MAX_CONSTITUENTS,
      minConstituents: dm.MIN_CONSTITUENTS,
      maxRuleLen: dm.MAX_RULE_LEN,
      tokensPerPage: dm.TOKENS_PER_PAGE,
      slotsPerPage: dm.SLOTS_PER_PAGE,
      maxPages: dm.MAX_PAGES,
      maxPosts: dm.MAX_POSTS,
      maxIndexId: dm.MAX_INDEX_ID,
      boardPages: dm.BOARD_PAGES,
      levelPages: dm.LEVEL_PAGES,
      bps: dm.BPS,
      weightOne: dm.WEIGHT_ONE,
      levelScale: dm.LEVEL_SCALE.toString(),
      baseLevel: dm.BASE_LEVEL.toString(),
      priceScale: dm.PRICE_SCALE.toString(),
      pauseCreate: dm.PAUSE_CREATE,
      pauseReporter: dm.PAUSE_REPORTER,
      statusDraft: dm.STATUS.draft,
      statusActive: dm.STATUS.active,
      statusSuspended: dm.STATUS.suspended,
      statusRetired: dm.STATUS.retired,
      weightsEmergency: dm.WEIGHTS_EMERGENCY,
      tokenRetired: dm.TOKEN_RETIRED,
      tokenRejected: dm.TOKEN_REJECTED,
      flagDegraded: dm.FLAG_DEGRADED,
      flagHalted: dm.FLAG_HALTED,
      pageTokenBoard: dm.PAGE_KIND.tokenBoard,
      pageLevelBoard: dm.PAGE_KIND.levelBoard,
      pageIndexState: dm.PAGE_KIND.indexState,
      crankUpdateLevel: dm.CRANK_KIND.updateLevel,
      crankRoll: dm.CRANK_KIND.roll,
      defaultMaxAgeS: dm.DEFAULT_MAX_AGE_S,
      rollIntervalS: dm.ROLL_INTERVAL_S,
      rebalanceIntervalS: dm.REBALANCE_INTERVAL_S,
      emaSeconds: dm.EMA_SECONDS,
      maxConfidenceBps: dm.MAX_CONFIDENCE_BPS,
    };
    expect(ours).toEqual(fixture.constants);
    expect(dm.STATUS_NAME.map((name) => dm.STATUS[name])).toEqual([0, 1, 2, 3]);
  });

  it("has every layout at the offsets Rust reports", () => {
    expect(dm.LAYOUT).toEqual(fixture.layouts);
  });

  it("derives every address the program derives", async () => {
    const payer = await dm.payerPda(program);
    const delegation = await delegationPdas(payer, program);
    const crankNonce = bytes(input.crank.nonce);
    const ours = {
      registry: await dm.registryPda(program),
      payer,
      spec: await dm.specPda(program, id),
      board0: await dm.boardPda(program, 0, nonce("board0")),
      board1: await dm.boardPda(program, 1, nonce("board1")),
      board31: await dm.boardPda(program, 31, nonce("board31")),
      state: await dm.statePda(program, id, nonce("state")),
      levels0: await dm.levelsPda(program, 0, nonce("levels0")),
      levels63: await dm.levelsPda(program, 63, nonce("levels63")),
      levelPageOf8000: await dm.levelPagePda(program, 8_000, nonce("levels62")),
      crank: await dm.crankAddress(program, input.crank.kind, id, crankNonce),
      crankSeed: hex(dm.crankSeedOf(input.crank.kind, id, crankNonce)),
      delegationBuffer: delegation.buffer,
      delegationRecord: delegation.record,
      delegationMetadata: delegation.metadata,
    };
    for (const [name, value] of Object.entries(ours)) expect(value, name).toBe(pdas[name]);
    expect([dm.pageOf(8_000), dm.slotOf(8_000)]).toEqual([62, 64]);
    // Out-of-range numbers are refused, not wrapped into another address.
    expect(() => dm.boardPda(program, dm.BOARD_PAGES, nonce("board0"))).toThrow(RangeError);
    expect(() => dm.levelsPda(program, dm.LEVEL_PAGES, nonce("levels0"))).toThrow(RangeError);
    expect(() => dm.specPda(program, -1)).toThrow(RangeError);
    expect(() => dm.levelPagePda(program, 0, nonce("levels0"))).toThrow(RangeError);
    expect(() => dm.levelPagePda(program, dm.MAX_INDEX_ID + 1, nonce("levels0"))).toThrow(RangeError);
    // An account the parent has no nonce for has no address yet.
    for (const missing of [null, new Uint8Array(8), new Uint8Array(7).fill(1)]) {
      expect(() => dm.boardPda(program, 0, missing)).toThrow(/nonce/);
      expect(() => dm.statePda(program, id, missing)).toThrow(/nonce/);
      expect(() => dm.crankSeedOf(0, id, missing)).toThrow(/nonce/);
    }
  });

  it("decodes live accounts to the values Rust read from them", () => {
    const s = fixture.samples;

    const registry = dm.decodeRegistry(bytes(s.registry.hex));
    const { rollup, ...registryValues } = registry;
    expect(registryValues).toEqual(s.registry.values);
    expect(rollup).toBe(true);

    const spec = dm.decodeSpec(bytes(s.spec.hex));
    const { statusName, ...specValues } = spec;
    expect(strings(specValues)).toEqual(s.spec.values);
    expect(statusName).toBe("active");
    expect(spec.rule).toBe(input.index.rule);

    const board = dm.decodeTokenBoard(bytes(s.board.hex));
    expect(board.page).toBe(s.board.values.page);
    expect(board.slots).toHaveLength(dm.TOKENS_PER_PAGE);
    expect(strings(board.slots.slice(0, 4).map(({ empty: _, ...slot }) => slot))).toEqual(s.board.values.slots);
    expect(board.slots.slice(0, 4).map((slot) => slot.empty)).toEqual([false, false, false, true]);

    // The payer keeps the nonce of each page the run made, and nothing else.
    const payerState = dm.decodePayer(bytes(s.payer.hex));
    expect(strings(payerState)).toEqual(s.payer.values);
    expect(payerState.boards[0]).toEqual(nonce("board0"));
    expect(payerState.levels.filter(Boolean)).toHaveLength(1);

    const state = dm.decodeIndexState(bytes(s.state.hex));
    expect(strings(state)).toEqual(s.state.values);
    expect(state.cranks[0]).toEqual(bytes(input.crank.nonce));
    // Both weight columns sum to exactly one, as the program guarantees.
    expect(state.constituents.reduce((sum, c) => sum + c.dwSell, 0)).toBe(dm.WEIGHT_ONE);
    expect(state.constituents.reduce((sum, c) => sum + c.dwCap, 0)).toBe(dm.WEIGHT_ONE);

    const levels = dm.decodeLevelBoard(bytes(s.levels.hex));
    expect(levels.page).toBe(s.levels.values.page);
    expect(levels.slots).toHaveLength(dm.SLOTS_PER_PAGE);
    expect(dm.slotOf(id)).toBe(s.levels.values.slot);
    expect(strings(levels.slots[dm.slotOf(id)])).toEqual(s.levels.values.level);
    expect(levels.slots[dm.slotOf(id)].stateNonce).toEqual(nonce("state"));
    expect(levels.slots[dm.slotOf(id) + 1].stateNonce).toBeNull();
  });

  it("refuses bytes that are not the account asked for", () => {
    const s = fixture.samples;
    expect(() => dm.decodeSpec(bytes(s.registry.hex))).toThrow();
    expect(() => dm.decodeRegistry(bytes(s.spec.hex))).toThrow(/DMREGIST/);
    expect(() => dm.decodeLevelBoard(bytes(s.board.hex))).toThrow(/DMLEVELS/);
    // A level page is shorter than a token page, and a state is not one either.
    expect(() => dm.decodeTokenBoard(bytes(s.levels.hex))).toThrow(/too short/);
    expect(() => dm.decodeLevelBoard(new Uint8Array(dm.LAYOUT.LevelBoard.size))).toThrow(/DMLEVELS/);
    expect(() => dm.decodePayer(bytes(s.registry.hex))).toThrow();
    expect(() => dm.decodeIndexState(bytes(s.state.hex).subarray(0, 1_000))).toThrow(/too short/);
  });

  it("reads a level with the reader crate's checks", () => {
    const board = dm.decodeLevelBoard(bytes(fixture.samples.levels.hex));
    const level = board.slots[dm.slotOf(id)];
    const at = level.publishTime;
    expect(dm.readLevel(board, id, at + 30n, 30, 200)).toEqual({ level });
    expect(dm.readLevel(board, id, Number(at) + 30.999, 30, 200)).toEqual({ level });
    expect(dm.readLevel(board, id, Number(at) + 31.001, 30, 200)).toEqual({ refused: "Stale", level });
    expect(dm.readLevel(board, id, at + 31n, 30, 200)).toEqual({ refused: "Stale", level });
    expect(dm.readLevel(board, id, at, 30, level.confBps)).toEqual({ level });
    expect(dm.readLevel(board, id, at, 30, level.confBps - 1)).toEqual({ refused: "ConfidenceTooWide", level });
    expect(dm.readLevel(board, id + 1, at, 30, 200)).toEqual({ refused: "UnknownIndex" });
    expect(dm.readLevel(board, id + dm.SLOTS_PER_PAGE, at, 30, 200)).toEqual({ refused: "WrongPage" });
    const halted = { ...board, slots: board.slots.map((slot) => ({ ...slot, flags: slot.flags | dm.FLAG_HALTED })) };
    expect(dm.readLevel(halted, id, at, 30, 200)).toMatchObject({ refused: "Halted" });
    expect(dm.levelBadge(level)).toBe("live");
    expect(dm.levelBadge({ ...level, flags: dm.FLAG_DEGRADED })).toBe("degraded");
    expect(dm.levelBadge({ ...level, flags: dm.FLAG_DEGRADED | dm.FLAG_HALTED })).toBe("halted");
  });

  it("builds every instruction byte for byte", async () => {
    const roles = { guardian, reporters: [reporter, secondReporter] as const, maxPerCreator: input.maxPerCreator };
    const weights: dm.Weight[] = input.weights.map(([mint, sell, cap]: [string, number, number]) => [address(mint), sell, cap]);
    const posts: dm.Post[] = input.posts;
    const { refs, maxAgeS } = input.reseed;
    const pages = [page(0), page(1)];
    const crank = input.crank;
    const built: Record<string, Instruction> = {
      // The fixture's registry was initialised with the zero address in the second reporter slot.
      initRegistry: await dm.initRegistry(program, { admin, validator, guardian, reporters: [reporter, address("11111111111111111111111111111111")], maxPerCreator: 3 }),
      setRoles: await dm.setRoles(program, { admin, ...roles }),
      setPause: await dm.setPause(program, { signer: guardian, flags: dm.PAUSE_CREATE }),
      initPayer: await dm.initPayer(program, { admin, lamports: input.payerLamports, rollup: true }),
      createIndex: await dm.createIndex(program, { payer: admin, creator, id, ...input.index }),
      setWeights: await dm.setWeights(program, { reporter, id, epoch: 1, weights }),
      initPageBoard: await dm.initPage(program, { reporter, kind: "tokenBoard", page: 0, nonce: nonce("board0") }),
      initPageLevels: await dm.initPage(program, { reporter, kind: "levelBoard", page: 0, nonce: nonce("levels0") }),
      initPageState: await dm.initPage(program, { reporter, kind: "indexState", id, nonce: nonce("state"), levels: nonce("levels0") }),
      setToken: await dm.setToken(program, { reporter, page: page(input.setToken.page), slot: input.setToken.slot, mint: address(input.setToken.mint) }),
      postPrices: await dm.postPrices(program, { reporter, page: page(0), posts }),
      reseed: await dm.reseed(program, { reporter, id, nonces, refs, pages, maxAgeS }),
      updateLevel: await dm.updateLevel(program, { id, nonces, pages }),
      scheduleCrank: await dm.scheduleCrank(program, { reporter, id, nonces, kind: "updateLevel", intervalSlots: crank.intervalSlots, remaining: crank.remaining, nonce: bytes(crank.nonce), pages }),
      cancelCrank: await dm.cancelCrank(program, { reporter, id, kind: "updateLevel", nonce: bytes(crank.nonce) }),
      roll: await dm.roll(program, { id, nonces, pages }),
      retireIndex: await dm.retireIndex(program, { signer: creator, id }),
      closeState: await dm.closeState(program, { reporter, id, nonces, pages }),
      closeIndex: await dm.closeIndex(program, { signer: creator, id, rentTo: admin }),
    };
    expect(Object.keys(built)).toEqual(fixture.instructions.map((i: { name: string }) => i.name));
    for (const [name, ix] of Object.entries(built)) {
      expect(ix.programAddress, name).toBe(program);
      expect(plain(ix), name).toEqual(recorded(name));
    }
  });

  it("builds the variants the recorded run did not take", async () => {
    // Local mode: no delegation accounts.
    const local = await dm.initPayer(program, { admin, lamports: 0, rollup: false });
    expect(local.accounts).toHaveLength(4);
    // Retiring a slot is SetToken with the zero address.
    const retire = await dm.setToken(program, { reporter, page: page(0), slot: 3 });
    expect(hex(retire.data ?? [])).toBe("0903" + "00".repeat(32));
    // A page's nonce from a decoded payer.
    const payerState = dm.decodePayer(bytes(fixture.samples.payer.hex));
    expect(dm.pagesOf(payerState, [1, 0])).toEqual([page(1), page(0)]);
    for (const kind of ["tokenBoard", "levelBoard"] as const) {
      const previousNonce = nonce(kind === "tokenBoard" ? "board0" : "levels0");
      const params = { reporter, kind, page: 0, previousNonce };
      const recordedPage = recorded(kind === "tokenBoard" ? "initPageBoard" : "initPageLevels");
      const repair = await dm.initPage(program, { ...params, nonce: nonce("board1") });
      expect(plain(repair).accounts[7]).toEqual([recordedPage.accounts[3][0], false, false]);
      await expect(dm.initPage(program, { ...params, nonce: previousNonce })).rejects.toThrow(/fresh nonce/);
    }
    // An emergency set of weights and a resume level.
    const emergency = await dm.setWeights(program, { reporter, id, epoch: 2, emergency: true, weights: [] });
    expect(hex(emergency.data ?? [])).toBe("05" + "02000000" + "01" + "00");
    const resume = await dm.reseed(program, { reporter, id, nonces, refs: [[1, 9]], pages: [page(1)], resumeLevel: 1_234_567_890n, resumeCapLevel: 7n });
    expect(hex(resume.data ?? [])).toBe("0b" + "d202964900000000" + "0700000000000000" + "0000" + "01" + "0109");
    const eight = Uint8Array.from([8, 0, 0, 0, 0, 0, 0, 1]);
    const rollCrank = await dm.scheduleCrank(program, { reporter, id, nonces, kind: "roll", intervalSlots: 1_728_000, remaining: 30, nonce: eight, pages: [page(0)] });
    expect(hex(rollCrank.data ?? []).slice(0, 4)).toBe("0e01");
    expect(hex(rollCrank.data ?? []).slice(-16)).toBe(hex(eight));
    expect(rollCrank.accounts?.[6].address).toBe(await dm.crankAddress(program, dm.CRANK_KIND.roll, id, eight));
    expect(hex(addressBytes(creator))).toHaveLength(64);
  });

  it("refuses arguments the program would refuse anyway", async () => {
    const index = { payer: admin, creator, id, ...input.index };
    await expect(dm.createIndex(program, { ...index, name: "" })).rejects.toThrow(RangeError);
    await expect(dm.createIndex(program, { ...index, name: "x".repeat(33) })).rejects.toThrow(RangeError);
    await expect(dm.createIndex(program, { ...index, rule: "x".repeat(511) })).rejects.toThrow(RangeError);
    await expect(dm.createIndex(program, { ...index, capBps: 70_000 })).rejects.toThrow(RangeError);
    await expect(dm.postPrices(program, { reporter, page: page(0), posts: [] })).rejects.toThrow(RangeError);
    await expect(dm.postPrices(program, { reporter, page: page(0), posts: Array.from({ length: 41 }, () => [0, 1, 0, 0] as const) })).rejects.toThrow(RangeError);
    await expect(dm.postPrices(program, { reporter, page: page(0), posts: [[0, -1, 0, 0]] })).rejects.toThrow(RangeError);
    // No account is made, nor a crank scheduled, at a nonce of zeros.
    await expect(dm.initPage(program, { reporter, kind: "tokenBoard", page: 2, nonce: new Uint8Array(8) })).rejects.toThrow(/nonce/);
    await expect(dm.scheduleCrank(program, { reporter, id, nonces, kind: "roll", intervalSlots: 1, nonce: new Uint8Array(8), pages: [page(0)] })).rejects.toThrow(/nonce/);
    const many: dm.Weight[] = Array.from({ length: 26 }, () => [creator, 1, 1]);
    await expect(dm.setWeights(program, { reporter, id, epoch: 1, weights: many })).rejects.toThrow(RangeError);
  });
});
