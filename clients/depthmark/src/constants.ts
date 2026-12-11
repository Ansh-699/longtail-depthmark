/**
 * Numbers the program fixes. `test/fixtures.test.ts` compares every one of
 * them with what the Rust side wrote into `fixtures/depthmark.json`.
 */
import { address } from "@solana/kit";

/**
 * The address the program is built with when `DEPTHMARK_PROGRAM_ID` is not
 * set. Nobody holds a key for it: a deployment passes its own id to every
 * builder here.
 */
export const PLACEHOLDER_PROGRAM_ID = address("7kuV2SSUxHgBd1oHujCtsfhy3LLizchw6bYwESpYfzF1");

export const OPCODE = {
  initRegistry: 0,
  setRoles: 1,
  setPause: 2,
  initPayer: 3,
  createIndex: 4,
  setWeights: 5,
  retireIndex: 6,
  closeIndex: 7,
  initPage: 8,
  setToken: 9,
  postPrices: 10,
  reseed: 11,
  updateLevel: 12,
  roll: 13,
  scheduleCrank: 14,
  closeState: 15,
  cancelCrank: 16,
} as const;

export const MAX_CONSTITUENTS = 25;
export const MIN_CONSTITUENTS = 5;
export const MAX_RULE_LEN = 510;
export const TOKENS_PER_PAGE = 150;
export const SLOTS_PER_PAGE = 128;
/** Board pages one index may draw its constituents from. */
export const MAX_PAGES = 4;
/** Price posts in one `PostPrices`. */
export const MAX_POSTS = 40;
/** Token board pages the payer keeps a nonce for. */
export const BOARD_PAGES = 32;
/** Level board pages the payer keeps a nonce for: 128 indices each. */
export const LEVEL_PAGES = 64;
export const MAX_INDEX_ID = 8_191;
export const BPS = 10_000;
/** Weights in the rollup are in billionths. */
export const WEIGHT_ONE = 1_000_000_000;
/** Levels carry six decimals. */
export const LEVEL_SCALE = 1_000_000n;
/** A new index starts at 1,000. */
export const BASE_LEVEL = 1_000_000_000n;
/** Board prices are in 1e-12 dollars per whole token. */
export const PRICE_SCALE = 1_000_000_000_000n;

export const PAUSE_CREATE = 1;
export const PAUSE_REPORTER = 2;

export const STATUS = { draft: 0, active: 1, suspended: 2, retired: 3 } as const;
export const STATUS_NAME = ["draft", "active", "suspended", "retired"] as const;
export type Status = (typeof STATUS_NAME)[number];

/** `SetWeights` flag: outside the weekly schedule. */
export const WEIGHTS_EMERGENCY = 1;
export const TOKEN_RETIRED = 1;
export const TOKEN_REJECTED = 2;
/** More than 10% of the weight has no fresh price. */
export const FLAG_DEGRADED = 1;
/** More than 30% has none, or too few constituents are live. */
export const FLAG_HALTED = 2;

export const PAGE_KIND = { tokenBoard: 0, levelBoard: 1, indexState: 2 } as const;
export const CRANK_KIND = { updateLevel: 0, roll: 1 } as const;

export const DEFAULT_MAX_AGE_S = 30;
export const ROLL_INTERVAL_S = 86_400;
export const REBALANCE_INTERVAL_S = 518_400;
export const EMA_SECONDS = 300;
/** The widest confidence a price post may carry. */
export const MAX_CONFIDENCE_BPS = 200;
