/** The service's read API as the pages use it, through the Worker's `/api`. */
import type { Point } from "./chart.js";

export const API = (process.env.NEXT_PUBLIC_API_URL ?? "").replace(/\/$/, "");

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
export async function get<T>(path: string, revalidate = 5): Promise<T | null> {
  if (!API) return null;
  try {
    const response = await fetch(`${API}/api${path}`, { next: { revalidate } } as RequestInit);
    return response.ok ? ((await response.json()) as T) : null;
  } catch {
    return null;
  }
}

export const indices = async () => (await get<{ indices: Summary[] }>("/indices"))?.indices ?? [];
export const index = async (id: number) => (await get<{ index: IndexView }>(`/index/${id}`))?.index ?? null;
export const note = (id: number) => get<Note>(`/note/${id}`, 300);
export const token = (mint: string) => get<{ token: TokenRow; impactBps: number; asOf: number }>(`/token/${mint}`, 60);

/** `ai-agents-3` is index 3. */
export function idOf(slug: string): number | null {
  const id = Number(/(?:^|-)(\d+)$/.exec(slug)?.[1]);
  return Number.isInteger(id) && id > 0 ? id : null;
}
