import { Attribution } from "../../components/attribution";
import { CopyButton } from "../../components/copy-button";
import { Pools } from "../../components/pools";
import { token } from "../../lib/api";
import { bps, short, usd } from "../../lib/format";

export default async function TokenPage({ params, searchParams }: {
  params: Promise<{ mint: string }>;
  searchParams: Promise<{ index?: string | string[] }>;
}) {
  const { mint } = await params;
  const context = (await searchParams).index;
  const found = Array.isArray(context) ? null : await token(mint, context);
  if (!found) return <p>Token unavailable for this index. <a href="/">Browse all indices</a></p>;
  const { token: row, impactBps, indexId, indexName } = found;
  return (
    <>
      <a className="back" href={`/i/${indexId}`}>‹ {indexName}</a>
      <div className="headline">
        <h1>{row.symbol || short(row.mint)} <span className="subtitle">{row.name}</span></h1>
        <CopyButton text={mint} label={`Copy mint ${short(mint)}`} />
      </div>
      <p className="lede">
        {usd(row.marketCapUsd)} {row.fdvAsCap ? "fully diluted value (market cap unavailable)" : "market cap"} at measurement. The exit ratio estimates the share sellable before a {bps(impactBps)} drop in spot price.
      </p>
      <Pools row={row} impact={bps(impactBps)} />
      <Attribution />
      <p className="muted">Depth is the equivalent quote reserve at this price impact. Fees and private liquidity are excluded. <a href="/methodology">How we estimate depth</a></p>
    </>
  );
}
