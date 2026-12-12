import { Attribution } from "./components/attribution";
import { Landscape } from "./components/landscape";
import { Leaderboard } from "./components/leaderboard";
import { index, indices } from "./lib/api";

export default async function Home() {
  const rows = await indices();
  // Keep the comparison bounded even as more indices are published.
  const candidates = rows.filter((row) => row.status === "active" && row.sellableShare !== null)
    .sort((a, b) => (a.sellableShare ?? 0) - (b.sellableShare ?? 0)).slice(0, 3);
  const views = await Promise.all(candidates.map((row) => index(row.id)));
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
