import { Attribution } from "./attribution";
import { Landscape } from "./landscape";
import { Leaderboard } from "./leaderboard";
import type { IndexView, Summary } from "../lib/api";

export function Overview({ rows, views }: { rows: Summary[]; views: (IndexView | null)[] }) {
  const sectors = views.flatMap((view) => {
    if (!view?.snapshot) return [];
    const { sellableUsd, sellableShare, marketCapUsd, constituents } = view.snapshot.selection;
    return [{
      id: view.id, name: view.name, slug: view.slug, impactBps: view.snapshot.impactBps,
      sellableUsd, sellableShare, marketCapUsd, count: constituents.length, history: view.history,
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
