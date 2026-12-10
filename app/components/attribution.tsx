/**
 * Where the data comes from, on every page, card, chart and embed that
 * shows it: market data through the CoinGecko API, pools and trades
 * through its on-chain endpoints, which are GeckoTerminal's.
 * `app/lib/attribution.test.ts` fails when a data page lacks it.
 */
export const COINGECKO_API_URL = "https://www.coingecko.com/en/api";
export const GECKOTERMINAL_URL = "https://www.geckoterminal.com";
export const DATA_BY = "Data by CoinGecko API";
export const ONCHAIN_BY = "On-chain data provided by GeckoTerminal";

export function Attribution() {
  return (
    <p className="attribution">
      <a href={COINGECKO_API_URL}>{DATA_BY}</a>. <a href={GECKOTERMINAL_URL}>{ONCHAIN_BY}</a>.
    </p>
  );
}
