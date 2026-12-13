/** The service's read API as the pages use it, through the Worker's `/api`. */
import type { Point } from "./chart.js";

export const API = typeof window === "undefined" ? (process.env.NEXT_PUBLIC_API_URL ?? "").replace(/\/$/, "") : "";
export const MARKET = process.env.NEXT_PUBLIC_MARKET_DATA === "1";
export const DEMO = process.env.NEXT_PUBLIC_DEMO === "1";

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
}

export interface Chosen {
  mint: string;
  symbol: string;
  sellableUsd: number;
  marketCapUsd: number;
  exitRatio: number;
  wSellBps: number;
  wCapBps: number;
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
  snapshot: Snapshot | null;
  history: { time: number; level: number; capLevel: number }[];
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
}

/** An index link must keep its own impact and pool filters, even when the
 * same token is measured in multiple sectors. Direct links use the freshest. */
export async function token(mint: string, fromIndex?: string): Promise<TokenContext | null> {
  if (fromIndex === undefined) return get<TokenContext>(`/token/${encodeURIComponent(mint)}`);
  if (!/^[1-9]\d{0,3}$/.test(fromIndex)) return null;
  const view = await index(Number(fromIndex));
  const row = view?.snapshot?.tokens.find((t) => t.mint === mint);
  return view?.snapshot && row ? {
    token: row, impactBps: view.snapshot.impactBps, asOf: view.snapshot.asOf, indexId: view.id, indexName: view.name,
  } : null;
}

/** `ai-agents-3` is index 3. */
export function idOf(slug: string): number | null {
  const id = Number(/(?:^|-)(\d+)$/.exec(slug)?.[1]);
  return Number.isInteger(id) && id > 0 ? id : null;
}
