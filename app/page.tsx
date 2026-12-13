import { Attribution } from "./components/attribution";
import { Market } from "./components/market";
import { Overview } from "./components/overview";
import { MARKET, index, indices } from "./lib/api";

export default async function Home() {
  if (MARKET) return <Market />;
  const rows = await indices();
  // Keep the comparison bounded even as more indices are published.
  const candidates = rows.filter((row) => row.status === "active" && row.sellableShare !== null)
    .sort((a, b) => (a.sellableShare ?? 0) - (b.sellableShare ?? 0)).slice(0, 3);
  const views = await Promise.all(candidates.map((row) => index(row.id)));
  return <><Overview rows={rows} views={views} />{!rows.length && <Attribution />}</>;
}
