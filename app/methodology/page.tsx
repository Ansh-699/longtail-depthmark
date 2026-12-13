export default function Methodology() {
  const market = process.env.NEXT_PUBLIC_MARKET_DATA === "1";
  return (
    <article className="method">
      <h1>How we measure liquidity</h1>
      {market && <p>We track 28 tokens and 60 Solana pools across meme coins, DeFi and xStocks. CoinGecko supplies prices, market caps and daily closes. GeckoTerminal supplies pool balances and trading volume. The watchlist covers a subset of each sector.</p>}
      <h2>Sellable value</h2>
      <p>We estimate what one seller could receive before a token’s spot price falls by the index’s chosen amount, usually 2%. We add up to five pools per token. A second seller following the first would likely receive less.</p>
      <ul>
        <li>We consider pools quoted in USDC, USDT or SOL. A pool needs at least 72 hours of history, $10,000 on its quote side and $1,000 of volume over the last day. Recently added liquidity in older pools can still count.</li>
        {market ? <li>We multiply each pool’s quote reserve by 1 − √(1 − impact). This constant-product approximation can miss liquidity concentrated near the current price. Actual proceeds depend on the active ranges, fees and other orders.</li> : <>
        <li>For a constant-product pool such as PumpSwap, we multiply its quote reserve by 1 − √(1 − impact).</li>
        <li>For Orca Whirlpools, Raydium CLMM and Meteora DLMM we read liquidity directly from Solana and sum what each price range or bin would pay.</li>
        <li>For other concentrated pools, or when the chain read fails, we estimate depth from up to 300 trades. If the relationship between size and price movement is too uncertain, we leave the pool out.</li>
        </>}
      </ul>
      {market ? <>
        <h2>Weights and levels</h2>
        <p>We check current reserves and market prices every three minutes while you browse. The timestamp shows the oldest accepted token price. We drop stale quotes. Missing prices or thin pools can leave a sector with too few tokens to calculate weights.</p>
        <p>The two portfolios start at 1,000 and use the same cap per token. They differ in how much weight goes to each token. These are read-only estimates. You can test rules without a wallet.</p>
      </> : <>
      <h2>How close is the estimate?</h2>
      <p>On 11 December 2026, 16 of 20 tokens across three sectors were within a factor of two of Jupiter’s quotes. One token had no quote. Private market makers can provide extra liquidity, and high fees can reduce what a seller receives. We exclude both from the estimate. See <code>docs/depth-audit.md</code> in the repository for the comparisons.</p>
      <h2>Weights and levels</h2>
      <p>A token enters at the rule’s sellable floor and leaves below half that amount. The two portfolios apply the same weight cap. Each starts at 1,000 and tracks the value of holding its tokens until the next rebalance.</p>
      <p>Solana holds the rule and weekly weights. MagicBlock computes the levels. Above 10% stale weight the index degrades. Above 30%, or with too few fresh prices, the level freezes. Emergency rebalances remove dead tokens at their last posted prices.</p>
      </>}
      <p>The backtest applies the current weights to up to 30 daily closes. Each date needs a price for every constituent. A seven-day change needs a close exactly seven calendar days earlier. The chart window changes which dates you see and keeps the original starting level.</p>
      <h2>Reading a comparison</h2>
      <p>The gap compares the sellable-weighted level to the cap-weighted level. Active share is half the sum of absolute weight differences. The shift for one token is its sellable weight minus its cap weight, expressed in percentage points.</p>
      <h2>Testing a basket exit</h2>
      <p>For a target of $100,000 and a 5% weight, that token must supply $5,000. If its pools can supply $3,000, the shortfall is $2,000. Total covered dollars sum the smaller of each allocation and its available depth. The first limit divides each token’s depth by its weight and takes the smallest result. A token with zero weight imposes no limit.</p>
      <p>The outage test removes each venue in turn. It chooses the largest increase in uncovered dollars for the sellable-weighted basket. The checkboxes let you combine outages. We keep weights fixed and assume independent pools, with no replacement trades, fees or price updates between legs.</p>
      <p>Pin a preview to compare two rules. Turnover is the portion of the sellable-weighted portfolio that would need to change. On an index page you can remove a trading venue from every constituent at once. On a token page you can remove individual pools. Both calculations keep other liquidity fixed and exclude tokens outside the selected sector.</p>
      <p><a href="/create">Try the rule editor</a></p>
    </article>
  );
}
