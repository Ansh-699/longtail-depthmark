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

/**
 * The indices the home page's headline panel offers. Anyone may publish an
 * index under any name, so where the service marks its persistent indices
 * the panel shows only those; a visitor's index is listed in the table
 * below it and has its own page. Data without the mark is shown whole.
 */
export function featured<T extends { pinned?: boolean }>(views: T[]): T[] {
  const persistent = views.filter((view) => view.pinned === true);
  return persistent.length > 0 ? persistent : views;
}
