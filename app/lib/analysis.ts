import type { Holding, PoolRow, Snapshot, TokenRow, Weight } from "./api";

export const shift = (row: Weight) => row.wSellBps - row.wCapBps;

/** The weights an IndexSpec stores, each beside what the latest measurement
 * says of its token. A mint the measurement did not see keeps its weights
 * and has no figures. The stored weights were set from an earlier
 * measurement, so `latestSellBps` carries what this one would give: the
 * table can then show both where they differ. */
export function holdings(weights: Weight[], snapshot: Snapshot | null): Holding[] {
  const chosen = new Map((snapshot?.selection.constituents ?? []).map((c) => [c.mint, c]));
  const tokens = new Map((snapshot?.tokens ?? []).map((t) => [t.mint, t]));
  const active = snapshot?.selection.active === true;
  return weights.map(({ mint, wSellBps, wCapBps }) => {
    const picked = chosen.get(mint), token = tokens.get(mint);
    const cap = picked?.marketCapUsd ?? token?.marketCapUsd ?? null;
    const sellable = picked?.sellableUsd ?? token?.sellableUsd ?? null;
    return {
      mint, wSellBps, wCapBps, symbol: picked?.symbol ?? token?.symbol ?? "", sellableUsd: sellable, marketCapUsd: cap,
      exitRatio: picked?.exitRatio ?? (sellable !== null && cap !== null && cap > 0 ? sellable / cap : null),
      latestSellBps: active ? picked?.wSellBps ?? 0 : null,
    };
  });
}

/** Whether a measurement's selection is anything but the weights on chain. */
export function reweighted(onChain: Weight[], measured: Weight[]) {
  const stored = new Map(onChain.map((w) => [w.mint, w]));
  return stored.size !== measured.length || measured.some((m) => {
    const w = stored.get(m.mint);
    return !w || w.wSellBps !== m.wSellBps || w.wCapBps !== m.wCapBps;
  });
}

/** A basket's own sums. `null` when any constituent lacks a figure: a partial sum would read as the whole. */
export function totals(rows: Holding[]) {
  let sellableUsd = 0, marketCapUsd = 0, distance = 0;
  for (const row of rows) {
    if (row.sellableUsd === null || row.marketCapUsd === null) return null;
    sellableUsd += row.sellableUsd;
    marketCapUsd += row.marketCapUsd;
    distance += Math.abs(shift(row));
  }
  return rows.length ? { sellableUsd, marketCapUsd, sellableShare: marketCapUsd > 0 ? sellableUsd / marketCapUsd : null, activeShare: distance / 20_000 } : null;
}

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
export function compareWeights<T extends Weight>(before: T[], after: T[]) {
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
export function venues(rows: Pick<Weight, "mint">[], tokens: Pick<TokenRow, "mint" | "pools">[]) {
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

/** Each token must cover its own slice. Extra depth in a different token cannot cover a shortfall. */
export function basketExit<T extends Weight>(rows: T[], tokens: TokenRow[], excluded: string[], target: number, key: "wSellBps" | "wCapBps") {
  if (!Number.isFinite(target) || target <= 0 || rows.some(r => !Number.isInteger(r[key]) || r[key] < 0)
    || rows.reduce((sum,r) => sum + r[key],0) !== 10000 || new Set(rows.map(r => r.mint)).size !== rows.length) return null;
  const byMint = new Map(tokens.map(t => [t.mint,t]));
  let capacity = Infinity, shortfall = 0, limited = 0;
  let first: T | undefined;
  for (const row of rows) {
    if (!row[key]) continue;
    const token = byMint.get(row.mint);
    if (!token) return null;
    const weight = row[key] / 10000;
    const available = token.pools.reduce((sum,p) =>
      sum + (excluded.includes(p.dex) || p.sellableUsd <= 0 ? 0 : p.sellableUsd), 0);
    if (!Number.isFinite(available)) return null;
    if (available / weight < capacity) {
      capacity = available / weight;
      first = row;
    }
    const gap = target * weight - available;
    if (gap > 0.000001) {
      shortfall += gap;
      limited++;
    }
  }
  if (!first) return null;
  return { capacity, first, shortfall: Math.min(shortfall,target), limited };
}

/** How a pool's depth was found, or why it is not counted, from the service's `method`. */
export function methodLabel({ method, trades }: Pick<PoolRow, "method" | "trades">) {
  if (method === "composition") return "Constant-product formula";
  if (method === "walked") return "Walked on chain (ticks/bins)";
  if (method === "measured") return `Measured from ${trades} trades`;
  // The tape read deeper than the quote side allows: the bound was used.
  if (method === "bounded") return `Measured from ${trades} trades, capped at the quote-side bound`;
  const reason = method.replace(/^not counted:\s*/, "");
  return reason && reason !== method ? `Not counted: ${reason}` : method || "Not counted";
}
