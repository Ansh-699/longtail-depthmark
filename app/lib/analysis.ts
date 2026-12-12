import type { Chosen, PoolRow, TokenRow } from "./api";

export const shift = (row: Chosen) => row.wSellBps - row.wCapBps;

/** Ignore inactive pools. This is a subtraction from the same measurement,
 * without assuming that another venue would replace the missing depth. */
export function scenario(row: Pick<TokenRow, "marketCapUsd" | "pools">, excluded: ReadonlySet<string>) {
  const counted = row.pools.filter((pool) => pool.sellableUsd > 0);
  const total = (pools: PoolRow[]) => pools.reduce((sum, pool) => sum + pool.sellableUsd, 0);
  const base = total(counted);
  const available = total(counted.filter((pool) => !excluded.has(pool.address)));
  const ratio = row.marketCapUsd && row.marketCapUsd > 0 ? available / row.marketCapUsd : null;
  return { counted, base, available, ratio, lost: base > 0 ? (base - available) / base : null };
}

/** Two valid portfolios each sum to 10,000 bps. A removed or new token
 * has zero weight on the side where it is absent. */
export function compareWeights(before: Chosen[], after: Chosen[]) {
  const current = new Map(after.map((c) => [c.mint, c.wSellBps]));
  const prior = new Map(before.map((c) => [c.mint, c.wSellBps]));
  const added = after.filter(c => !prior.has(c.mint));
  const removed = before.filter(c => !current.has(c.mint));
  let distance = 0;
  for (const mint of new Set([...current.keys(), ...prior.keys()])) {
    distance += Math.abs((current.get(mint) ?? 0) - (prior.get(mint) ?? 0));
  }
  return { added, removed, turnoverBps: distance / 2 };
}

/** Group only the constituent pools that the measurement actually counted. */
export function venues(rows: Pick<Chosen, "mint">[], tokens: Pick<TokenRow, "mint" | "pools">[]) {
  const included = new Set(rows.map(row => row.mint));
  const totals = new Map<string, number>();
  for (const token of tokens) {
    if (!included.has(token.mint)) continue;
    for (const pool of token.pools) {
      if (pool.sellableUsd > 0) totals.set(pool.dex, (totals.get(pool.dex) ?? 0) + pool.sellableUsd);
    }
  }
  return [...totals].sort((a, b) => b[1] - a[1]);
}
