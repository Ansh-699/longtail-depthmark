import { Attribution } from "./components/attribution";
import { IndexChart } from "./components/index-chart";
import { Leaderboard } from "./components/leaderboard";
import { index, indices } from "./lib/api";
import { bps, pct, usd } from "./lib/format";

export default async function Home() {
  const rows = await indices();
  const lead = rows.filter((row) => row.status === "active" && row.sellableShare !== null)
    .sort((a, b) => (a.sellableShare ?? 0) - (b.sellableShare ?? 0))[0];
  const featured = lead && await index(lead.id);
  const selection = featured?.snapshot?.selection;
  const impact = bps(featured?.snapshot?.impactBps ?? 200);
  return (
    <>
      <h1>What a sector is worth</h1>
      <p className="lede">Compare the market cap of Solana tokens with the cash their liquidity pools could pay out.</p>
      {lead && selection && (
        <section className="feature">
          <div className="summary">
            <h2><a href={`/i/${lead.slug}`}>{lead.name}<span aria-hidden="true">↗</span></a></h2>
            <p>Sellable at {impact} price impact</p>
            <strong className="big">{usd(selection.sellableUsd)}</strong>
            <p className="explain">A seller could access {pct(selection.sellableShare)} of the sector’s value before spot prices fall {impact}.</p>
            <dl className="metrics">
              <div><dt>Market cap</dt><dd>{usd(selection.marketCapUsd)}</dd></div>
              <div><dt>Constituents</dt><dd>{selection.constituents.length}</dd></div>
            </dl>
          </div>
          <IndexChart points={featured.history} />
        </section>
      )}
      <h2>Sector indices</h2>
      <Leaderboard rows={rows} />
      {rows.length > 0 && <Attribution />}
    </>
  );
}
