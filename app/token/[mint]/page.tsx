import { Attribution } from "../../components/attribution";
import { token } from "../../lib/api";
import { bps, pct, short, usd } from "../../lib/format";

export default async function TokenPage({ params }: { params: Promise<{ mint: string }> }) {
  const { mint } = await params;
  const found = await token(mint);
  if (!found) return <p>No index holds that token.</p>;
  const { token: row, impactBps } = found;
  const ratio = row.marketCapUsd ? row.sellableUsd / row.marketCapUsd : null;
  return (
    <>
      <h1>{row.symbol || short(row.mint)}</h1>
      <section className="panel">
        <p className="big">{pct(ratio)}</p>
        <p className="muted">
          exit ratio: {usd(row.sellableUsd)} sellable at {bps(impactBps)} impact against {usd(row.marketCapUsd)} {row.fdvAsCap ? "fully diluted value (no market cap is reported)" : "market cap"}
        </p>
        <Attribution />
      </section>
      <h2>Pools</h2>
      <table>
        <thead>
          <tr>
            <th>Pool</th>
            <th>DEX</th>
            <th>How it was valued</th>
            <th>Seasoned quote side</th>
            <th>Depth</th>
            <th>Sellable</th>
          </tr>
        </thead>
        <tbody>
          {row.pools.map((pool) => (
            <tr key={pool.address}>
              <td>
                <code>{short(pool.address)}</code>
              </td>
              <td>{pool.dex}</td>
              <td>{pool.method === "measured" ? `measured from ${pool.trades} trades` : pool.method}</td>
              <td className="num">{usd(pool.seasonedUsd)}</td>
              <td className="num">{usd(pool.depthUsd)}</td>
              <td className="num">{usd(pool.sellableUsd)}</td>
            </tr>
          ))}
        </tbody>
      </table>
    </>
  );
}
