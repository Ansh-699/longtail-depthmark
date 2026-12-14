/** The service's read API as the pages use it, through the Worker's `/api`. */
import type { Point } from "./chart.js";

export const API = typeof window === "undefined" ? (process.env.NEXT_PUBLIC_API_URL ?? "").replace(/\/$/, "") : "";
export { CLIENT, DEMO } from "./mode.js";

export interface LevelView {
  level: number;
  capLevel: number;
  ema: number;
  confBps: number;
  staleBps: number;
  live: number;
  n: number;
  state: "live" | "degraded" | "halted";
  publishTime: number;
  updatedAt: number;
  seq: number;
}

export interface Summary {
  id: number;
  name: string;
  slug: string;
  status: "draft" | "active" | "suspended" | "retired";
  level: number | null;
  capLevel: number | null;
  state: LevelView["state"] | null;
  /** The sellable-weighted level against its twin, as a fraction. */
  gap: number | null;
  change7d: number | null;
  sellableShare: number | null;
  impactBps: number | null;
  activeShare: number | null;
  constituents: number | null;
  /** Whether the service prices and measures this index. Absent from an older service. */
  served?: boolean;
  /** One of the operator's persistent indices. */
  pinned?: boolean;
  createdAt?: number;
  /** When the depth behind this row was measured. */
  asOf?: number | null;
  /** When the service plans to measure it again, unix seconds. Absent or null: it does not say, or does not measure this index again. */
  nextDepthAt?: number | null;
}

/** One constituent as the IndexSpec stores it. */
export interface Weight {
  mint: string;
  wSellBps: number;
  wCapBps: number;
}

/** A constituent's weights beside what a depth measurement says of its token, where it says anything. */
export interface Holding extends Weight {
  symbol: string;
  sellableUsd: number | null;
  marketCapUsd: number | null;
  exitRatio: number | null;
  /** The sellable weight that measurement's own selection gives the token: 0 when it leaves the token out, null without an active selection. */
  latestSellBps?: number | null;
}

/** A constituent the latest depth measurement chose. */
export interface Chosen extends Holding {
  sellableUsd: number;
  marketCapUsd: number;
  exitRatio: number;
}

/** Where an index lives. The spec and registry are on Solana, the rest in the rollup. */
export interface Accounts {
  registry?: string;
  spec?: string;
  payer?: string;
  /** `null` until the rollup holds them. */
  levelPage?: string | null;
  state?: string | null;
}

export interface PoolRow {
  address: string;
  dex: string;
  method: string;
  /** Trades on the tape the pool was measured from; 0 for a pool valued by its quote side. */
  trades: number;
  seasonedUsd: number;
  depthUsd: number;
  sellableUsd: number;
}

export interface TokenRow {
  mint: string;
  symbol: string;
  name: string;
  priceUsd: number | null;
  marketCapUsd: number | null;
  fdvAsCap: boolean;
  sellableUsd: number;
  pools: PoolRow[];
}

export interface Snapshot {
  impactBps: number;
  asOf: number;
  selection: {
    active: boolean;
    constituents: Chosen[];
    dropped: { mint: string; symbol: string; sellableUsd: number; reason: string }[];
    sellableShare: number | null;
    activeShare: number;
    sellableUsd: number;
    marketCapUsd: number;
  };
  tokens: TokenRow[];
  notes: string[];
}

export interface IndexView {
  id: number;
  name: string;
  slug: string;
  status: Summary["status"];
  epoch: number;
  creator: string;
  /** The IndexSpec account on Solana. */
  spec: string;
  rule: string;
  rebalancedAt: number;
  level: LevelView | null;
  /** The latest depth measurement. Its selection can differ from `weights` between rebalances. */
  snapshot: Snapshot | null;
  /** A backtest of the snapshot's weights over daily closes: not the level's own past. */
  history: Point[];
  // What follows is absent from the fixture demo and from an older service.
  /** The weights stored in the IndexSpec. */
  weights?: Weight[];
  createdAt?: number;
  minN?: number;
  topN?: number;
  capBps?: number;
  impactBps?: number;
  served?: boolean;
  pinned?: boolean;
  /** Why a draft has no weights yet: `capacity`. */
  waiting?: string | null;
  accounts?: Accounts;
  /** When the service plans to measure this index again, unix seconds. Absent or null: it does not say, or does not measure this index again. */
  nextDepthAt?: number | null;
  /** Seconds this index holds a price fresh: `max_age_s` of its state in the rollup. */
  maxAgeS?: number | null;
}

export interface Note {
  headline: string;
  body: string;
  figures: string[];
}

export interface Preview {
  canonicalRule: string;
  params: { minN: number; topN: number; capBps: number; impactBps: number };
  snapshot: Snapshot;
  history: Point[];
}

/** `null` when the API has no answer (not found, down, not configured): pages show an empty state. */
export async function get<T>(path: string): Promise<T | null> {
  if (!API) return null;
  try {
    // Only the Worker caches these results. Next's data cache persists to disk.
    const response = await fetch(`${API}/api${path}`, { cache: "no-store" });
    return response.ok ? ((await response.json()) as T) : null;
  } catch {
    return null;
  }
}

export const indices = async () => (await get<{ indices: Summary[] }>("/indices"))?.indices ?? [];
export const index = async (id: number) => (await get<{ index: IndexView }>(`/index/${id}`))?.index ?? null;
export const note = (id: number) => get<Note>(`/note/${id}`);
export interface TokenContext {
  token: TokenRow;
  impactBps: number;
  asOf: number;
  indexId: number;
  indexName: string;
  /** Whether that index is measured again on a schedule; unknown for a token looked up on its own. */
  pinned?: boolean;
  /** When the service plans to measure that index again; unknown for a token looked up on its own. */
  nextDepthAt?: number | null;
}

/** An index link must keep its own impact and pool filters, even when the
 * same token is measured in multiple sectors. Direct links use the freshest. */
export async function token(mint: string, fromIndex?: string): Promise<TokenContext | null> {
  if (fromIndex === undefined) return get<TokenContext>(`/token/${encodeURIComponent(mint)}`);
  if (!/^[1-9]\d{0,3}$/.test(fromIndex)) return null;
  return tokenIn(await index(Number(fromIndex)), mint);
}

/** A token as one index measured it. */
export function tokenIn(view: IndexView | null, mint: string): TokenContext | null {
  const row = view?.snapshot?.tokens.find((t) => t.mint === mint);
  return view?.snapshot && row ? {
    token: row, impactBps: view.snapshot.impactBps, asOf: view.snapshot.asOf, indexId: view.id, indexName: view.name, pinned: view.pinned, nextDepthAt: view.nextDepthAt,
  } : null;
}

/** What a hosted page loaded: the home page's rows and views, one index, or one token. */
export type Feed = { indices: Summary[]; views: IndexView[] } | { index: IndexView } | { token: TokenContext };

/**
 * When the depth on screen was measured, and when the service says it
 * will measure again. `next` is the service's own plan (`nextDepthAt`) and
 * null when it names none: the page does not guess an interval.
 */
export function measurement(data: Feed): { asOf: number | null; next: number | null } {
  if ("token" in data) return { asOf: data.token.asOf ?? null, next: data.token.nextDepthAt ?? null };
  if ("index" in data) return { asOf: data.index.snapshot?.asOf ?? null, next: data.index.nextDepthAt ?? null };
  // The oldest of the indices the service measures on a schedule: every figure on the page is at least this fresh.
  const times = (rows: Summary[]) => rows.flatMap((row) => typeof row.asOf === "number" ? [row.asOf] : []);
  const served = data.indices.filter((row) => row.served !== false);
  const scheduled = times(served.filter((row) => row.pinned !== false));
  const known = scheduled.length ? scheduled : times(served);
  const shown = known.length ? known : data.views.flatMap((view) => view.snapshot ? [view.snapshot.asOf] : []);
  const planned = served.flatMap((row) => typeof row.nextDepthAt === "number" ? [row.nextDepthAt] : []);
  return { asOf: shown.length ? Math.min(...shown) : null, next: planned.length ? Math.min(...planned) : null };
}

/** The indices the home page compares: the three with the thinnest liquidity for their size. */
export const thinnest = (rows: Summary[]) => rows
  .filter((row) => row.served !== false && row.status === "active" && row.sellableShare !== null)
  .sort((a, b) => (a.sellableShare ?? 0) - (b.sellableShare ?? 0)).slice(0, 3);

/** `ai-agents-3` is index 3. */
export function idOf(slug: string): number | null {
  const id = Number(/(?:^|-)(\d+)$/.exec(slug)?.[1]);
  return Number.isInteger(id) && id > 0 ? id : null;
}
