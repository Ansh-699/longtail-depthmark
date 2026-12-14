import { Attribution } from "./attribution";
import { Landscape } from "./landscape";
import { Leaderboard } from "./leaderboard";
import type { IndexView, Summary } from "../lib/api";
import { DEMO } from "../lib/mode";
import { holdings, reweighted, totals } from "../lib/analysis";
import { featured } from "../lib/landscape";

export function Overview({ rows, views }: { rows: Summary[]; views: (IndexView | null)[] }) {
  const sectors = featured(views.filter((view) => view !== null)).flatMap((view) => {
    if (!view.snapshot) return [];
    const { selection } = view.snapshot;
    // The figures are those of the weights the level uses. Where the latest
    // measurement would pick others, sum the on-chain basket instead.
    const stored = !DEMO && Array.isArray(view.weights) ? holdings(view.weights, view.snapshot) : null;
    const differs = !!stored && reweighted(stored, selection.constituents);
    const sums = differs ? totals(stored) : selection;
    if (!sums) return [];
    return [{
      id: view.id, name: view.name, slug: view.slug, impactBps: view.snapshot.impactBps,
      sellableUsd: sums.sellableUsd, sellableShare: sums.sellableShare, marketCapUsd: sums.marketCapUsd,
      count: stored?.length ?? selection.constituents.length, history: view.history,
      weights: DEMO ? undefined : stored && !differs ? "onchain" as const : "measured" as const,
    }];
  });
  return (
    <>
      <Landscape sectors={sectors}/>
      <Leaderboard rows={rows} />
      {rows.length > 0 && <Attribution />}
    </>
  );
}
