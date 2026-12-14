import type { Point } from "./chart";

export interface Sector {
  id: number;
  name: string;
  slug: string;
  impactBps: number;
  sellableUsd: number;
  sellableShare: number | null;
  marketCapUsd: number;
  count: number;
  history: Point[];
  /** What `history` backtests: see `IndexChart`. */
  weights?: "onchain" | "measured";
}

export const title = (name: string) => name.replace(/ \(sample data\)$/, "");
