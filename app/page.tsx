import { Attribution } from "./components/attribution";
import { Leaderboard } from "./components/leaderboard";
import { indices } from "./lib/api";
import { level, pct, signedPct } from "./lib/format";

export default async function Home() {
  const rows = await indices();
  // The widest gaps between worth and sellable lead the page.
  const featured = [...rows].filter((row) => row.status === "active" && row.sellableShare !== null).sort((a, b) => (a.sellableShare ?? 0) - (b.sellableShare ?? 0)).slice(0, 3);
  return (
    <>
      <h1>What a sector is worth, and what could actually be sold</h1>
      <p className="lede">
        Each index weights its tokens by sellable value: the dollars a holder would receive selling into seasoned on-chain liquidity before the price falls 2%. The cap-weighted twin is alongside. The gap is the point.
      </p>
      {featured.length > 0 && (
        <section className="cards">
          {featured.map((row) => (
            <article key={row.id} className="card">
              <h2>
                <a href={`/i/${row.slug}`}>{row.name}</a>
              </h2>
              <p className="big">{pct(row.sellableShare)}</p>
              <p className="muted">of its market cap is sellable at 2% impact</p>
              <p>
                {level(row.level)} <span className="muted">{signedPct(row.gap)} against cap-weighted</span>
              </p>
              <Attribution />
            </article>
          ))}
        </section>
      )}
      <Leaderboard rows={rows} />
      {rows.length > 0 && <Attribution />}
    </>
  );
}
