import { Attribution } from "./attribution";
import { CopyButton } from "./copy-button";
import { Pools } from "./pools";
import type { TokenContext } from "../lib/api";
import { DEMO } from "../lib/mode";
import { bps, onMainnet, short, usd } from "../lib/format";

export function TokenDetail({ found }: { found: TokenContext }) {
  const mint = found.token.mint;
  const { token: row, impactBps, indexId, indexName } = found;
  return (
    <>
      <a className="back" href={`/i/${indexId}`}>‹ {indexName}</a>
      <div className="headline">
        <h1>{row.symbol || short(row.mint)} <span className="subtitle">{row.name}</span></h1>
        <CopyButton text={mint} label={`Copy mint ${short(mint)}`} />
      </div>
      {!DEMO && <p className="muted">Solana mainnet mint <a href={onMainnet(mint)}>{mint}</a>. Devnet holds no copy of this token: the program stores the mint address as an identifier next to its posted price.</p>}
      <p className="lede">
        {row.priceUsd != null && <><strong>{row.priceUsd.toLocaleString("en-US", { style: "currency", currency: "USD", maximumSignificantDigits: 6 })}</strong> per token · </>}
        {usd(row.marketCapUsd)} {row.fdvAsCap ? "fully diluted value (market cap unavailable)" : "market cap"} at measurement. The exit ratio estimates the share sellable before a {bps(impactBps)} drop in spot price.
      </p>
      <Pools row={row} impact={bps(impactBps)} />
      <Attribution />
      <p className="muted">Depth is the equivalent quote reserve at this price impact. Fees and private liquidity are excluded. <a href="/methodology">How we estimate depth</a></p>
    </>
  );
}
