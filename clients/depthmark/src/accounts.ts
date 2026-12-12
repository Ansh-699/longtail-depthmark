/**
 * Account layouts and decoders. `LAYOUT` is the table the decoders read
 * their offsets from, and `test/fixtures.test.ts` requires it to equal the
 * one the Rust side wrote with `offset_of!`, so a decoder cannot drift from
 * the program without a test failing.
 */
import { type Address } from "@solana/kit";
import { view, type View } from "rollup-kit-web";

import { BOARD_PAGES, FLAG_DEGRADED, FLAG_HALTED, LEVEL_PAGES, MAX_CONSTITUENTS, SLOTS_PER_PAGE, STATUS_NAME, TOKENS_PER_PAGE, type Status } from "./constants.js";
import { pageOf, slotOf } from "./pda.js";

export const LAYOUT = {
  Registry: { disc: "DMREGIST", size: 256, fields: { bump: 9, pause: 10, max_per_creator: 11, index_count: 12, admin: 16, guardian: 48, reporters: 80, validator: 144 } },
  IndexSpec: {
    disc: "DMINDEXS",
    size: 1560,
    fields: { bump: 9, status: 10, n: 11, min_n: 12, top_n: 13, cap_bps: 14, id: 16, epoch: 20, created_at: 24, rebalanced_at: 32, impact_bps: 40, rule_len: 42, flags: 44, creator: 48, payer: 80, name: 112, rule: 144, constituents: 656 },
  },
  Constituent: { disc: "", size: 36, fields: { mint: 0, w_sell_bps: 32, w_cap_bps: 34 } },
  Payer: { disc: "DMPAYER_", size: 784, fields: { bump: 9, boards: 16, levels: 272 } },
  TokenBoard: { disc: "DMTOKENS", size: 9616, fields: { bump: 9, page: 10, slots: 16 } },
  TokenSlot: { disc: "", size: 64, fields: { mint: 0, price: 32, publish_time: 40, seq: 48, conf_bps: 56, flags: 58, refs: 60 } },
  IndexState: { disc: "DMSTATE_", size: 1464, fields: { bump: 9, n: 10, epoch: 12, base_level: 16, base_cap_level: 24, base_time: 32, id: 40, max_age_s: 44, cranks: 48, c: 64 } },
  StateConstituent: { disc: "", size: 56, fields: { mint: 0, base_price: 32, dw_sell: 40, dw_cap: 44, page: 48, slot: 49 } },
  LevelBoard: { disc: "DMLEVELS", size: 9232, fields: { bump: 9, page: 10, slots: 16 } },
  LevelSlot: {
    disc: "",
    size: 72,
    fields: { index_id: 0, epoch: 4, level: 8, cap_level: 16, ema_level: 24, publish_time: 32, updated_at: 40, seq: 48, conf_bps: 56, stale_bps: 58, live: 60, n: 61, flags: 62, state_nonce: 63 },
  },
} as const;

const utf8 = new TextDecoder();

/** 8 bytes at `at`, or null for all zeros: "not made", "none scheduled". */
const nonceAt = (s: View, at: number): Uint8Array | null => {
  const nonce = Uint8Array.from(s.slice(at, 8));
  return nonce.some((byte) => byte !== 0) ? nonce : null;
};

/** Roles, pause flags and the mode switch. Solana only. */
export function decodeRegistry(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUT.Registry;
  const s = view(bytes, size, disc);
  const validator = s.key(f.validator);
  return {
    pause: s.u8(f.pause),
    maxPerCreator: s.u8(f.max_per_creator),
    indexCount: s.u32(f.index_count),
    admin: s.key(f.admin),
    guardian: s.key(f.guardian),
    reporters: [s.key(f.reporters), s.key(f.reporters + 32)] as [Address, Address],
    /** All zeros in local mode. */
    validator,
    rollup: s.slice(f.validator, 32).some((b) => b !== 0),
  };
}
export type Registry = ReturnType<typeof decodeRegistry>;

export interface Constituent {
  mint: Address;
  /** Weight by sellable value, in basis points. */
  wSellBps: number;
  /** Weight by market cap: the twin. */
  wCapBps: number;
}

/** The rule an index was published from and the weights chosen for it. Solana only. */
export function decodeSpec(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUT.IndexSpec;
  const s = view(bytes, size, disc);
  const n = Math.min(s.u8(f.n), MAX_CONSTITUENTS);
  const c = LAYOUT.Constituent;
  const constituents: Constituent[] = [];
  for (let i = 0; i < n; i++) {
    const at = f.constituents + i * c.size;
    constituents.push({ mint: s.key(at + c.fields.mint), wSellBps: s.u16(at + c.fields.w_sell_bps), wCapBps: s.u16(at + c.fields.w_cap_bps) });
  }
  const name = s.slice(f.name, 32);
  const end = name.indexOf(0);
  const status = s.u8(f.status);
  return {
    status,
    statusName: (STATUS_NAME[status] ?? "retired") as Status,
    n,
    minN: s.u8(f.min_n),
    topN: s.u8(f.top_n),
    capBps: s.u16(f.cap_bps),
    id: s.u32(f.id),
    epoch: s.u32(f.epoch),
    createdAt: s.i64(f.created_at),
    rebalancedAt: s.i64(f.rebalanced_at),
    impactBps: s.u16(f.impact_bps),
    flags: s.u8(f.flags),
    creator: s.key(f.creator),
    payer: s.key(f.payer),
    name: utf8.decode(end < 0 ? name : name.subarray(0, end)),
    /** Canonical JSON, exactly as published. */
    rule: utf8.decode(s.slice(f.rule, Math.min(s.u16(f.rule_len), 510))),
    constituents,
  };
}
export type IndexSpec = ReturnType<typeof decodeSpec>;

/** The program's fee payer: it keeps the nonce each page was made at, by page number. Delegated; read it in the rollup. */
export function decodePayer(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUT.Payer;
  const s = view(bytes, size, disc);
  return {
    /** Token board page `p` is `boardPda(program, p, boards[p])`; null: not made. */
    boards: Array.from({ length: BOARD_PAGES }, (_, p) => nonceAt(s, f.boards + 8 * p)),
    /** Level board page `p` is `levelsPda(program, p, levels[p])`; null: not made. */
    levels: Array.from({ length: LEVEL_PAGES }, (_, p) => nonceAt(s, f.levels + 8 * p)),
  };
}
export type Payer = ReturnType<typeof decodePayer>;

function tokenSlot(s: View, at: number) {
  const f = LAYOUT.TokenSlot.fields;
  return {
    mint: s.key(at + f.mint),
    empty: s.slice(at + f.mint, 32).every((b) => b === 0),
    /** 1e-12 dollars per whole token. */
    price: s.u64(at + f.price),
    publishTime: s.i64(at + f.publish_time),
    seq: s.u64(at + f.seq),
    confBps: s.u16(at + f.conf_bps),
    flags: s.u16(at + f.flags),
    /** Index states that hold this slot. */
    refs: s.u16(at + f.refs),
  };
}
export type TokenSlot = ReturnType<typeof tokenSlot>;

/** One page of token prices. Rollup only. */
export function decodeTokenBoard(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUT.TokenBoard;
  const s = view(bytes, size, disc);
  const slots = Array.from({ length: TOKENS_PER_PAGE }, (_, i) => tokenSlot(s, f.slots + i * LAYOUT.TokenSlot.size));
  return { page: s.u8(f.page), slots };
}
export type TokenBoard = ReturnType<typeof decodeTokenBoard>;

/** Base levels, base prices and drifted weights of one index. Rollup only. */
export function decodeIndexState(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUT.IndexState;
  const s = view(bytes, size, disc);
  const n = Math.min(s.u8(f.n), MAX_CONSTITUENTS);
  const c = LAYOUT.StateConstituent;
  const constituents = Array.from({ length: n }, (_, i) => {
    const at = f.c + i * c.size;
    return {
      mint: s.key(at + c.fields.mint),
      basePrice: s.u64(at + c.fields.base_price),
      /** Billionths; each column sums to exactly 1e9. */
      dwSell: s.u32(at + c.fields.dw_sell),
      dwCap: s.u32(at + c.fields.dw_cap),
      page: s.u8(at + c.fields.page),
      slot: s.u8(at + c.fields.slot),
    };
  });
  return {
    n,
    epoch: s.u32(f.epoch),
    id: s.u32(f.id),
    baseLevel: s.u64(f.base_level),
    baseCapLevel: s.u64(f.base_cap_level),
    baseTime: s.i64(f.base_time),
    maxAgeS: s.u16(f.max_age_s),
    /** The nonce of the last crank of each kind (`CRANK_KIND`) scheduled; null: none. `crankAddress` derives it. */
    cranks: [nonceAt(s, f.cranks), nonceAt(s, f.cranks + 8)],
    constituents,
  };
}
export type IndexState = ReturnType<typeof decodeIndexState>;

function levelSlot(s: View, at: number) {
  const f = LAYOUT.LevelSlot.fields;
  return {
    /** 0 for a slot nobody made a state for. */
    indexId: s.u32(at + f.index_id),
    epoch: s.u32(at + f.epoch),
    /** Sellable-weighted level, six decimals. */
    level: s.u64(at + f.level),
    /** The cap-weighted twin. */
    capLevel: s.u64(at + f.cap_level),
    /** Five-minute average of `level`. */
    emaLevel: s.u64(at + f.ema_level),
    /** The oldest price that went into the level. */
    publishTime: s.i64(at + f.publish_time),
    updatedAt: s.i64(at + f.updated_at),
    seq: s.u64(at + f.seq),
    confBps: s.u16(at + f.conf_bps),
    staleBps: s.u16(at + f.stale_bps),
    live: s.u8(at + f.live),
    n: s.u8(at + f.n),
    flags: s.u8(at + f.flags),
    /** The nonce the index's state was made at (`statePda`); null: no state. */
    stateNonce: nonceAt(s, at + f.state_nonce),
  };
}
export type LevelSlot = ReturnType<typeof levelSlot>;

/** One page of published levels. Rollup only. */
export function decodeLevelBoard(bytes: Uint8Array) {
  const { size, disc, fields: f } = LAYOUT.LevelBoard;
  const s = view(bytes, size, disc);
  const slots = Array.from({ length: SLOTS_PER_PAGE }, (_, i) => levelSlot(s, f.slots + i * LAYOUT.LevelSlot.size));
  return { page: s.u16(f.page), slots };
}
export type LevelBoard = ReturnType<typeof decodeLevelBoard>;

export type LevelRefusal = "WrongPage" | "UnknownIndex" | "Halted" | "Stale" | "ConfidenceTooWide";

/**
 * The level of `indexId` on `board`, with the checks `depthmark-reader`
 * makes for a program: the right page, a published slot, not halted, no
 * older than `maxAgeS` and no less certain than `maxConfBps`.
 */
export function readLevel(board: LevelBoard, indexId: number, now: bigint | number, maxAgeS: number, maxConfBps: number): { level: LevelSlot } | { refused: LevelRefusal; level?: LevelSlot } {
  if (board.page !== pageOf(indexId)) return { refused: "WrongPage" };
  const level = board.slots[slotOf(indexId)];
  if (level.indexId !== indexId || level.seq === 0n) return { refused: "UnknownIndex" };
  if (level.flags & FLAG_HALTED) return { refused: "Halted", level };
  // Browser clocks include milliseconds, whereas the program uses whole Unix seconds.
  const seconds = typeof now === "bigint" ? now : BigInt(Math.floor(now));
  if (seconds - level.publishTime > BigInt(maxAgeS)) return { refused: "Stale", level };
  if (level.confBps > maxConfBps) return { refused: "ConfidenceTooWide", level };
  return { level };
}

/** What a page shows next to a level. */
export function levelBadge(level: LevelSlot): "live" | "degraded" | "halted" {
  if (level.flags & FLAG_HALTED) return "halted";
  return level.flags & FLAG_DEGRADED ? "degraded" : "live";
}
