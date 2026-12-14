export default function Methodology() {
  return (
    <article className="method">
      <h1>How we measure liquidity</h1>
      <h2>Which tokens</h2>
      <p>A rule names one or more CoinGecko categories. Membership is CoinGecko’s list for each category at the time of the measurement. Depthmark keeps no token list of its own. The tokens are Solana mainnet tokens. Devnet holds no copies of them: the program stores each mint address as an identifier next to its posted price.</p>
      <h2>Sellable value</h2>
      <p>We estimate what one seller could receive before a token’s spot price falls by the index’s chosen amount, usually 2%. We add up to five pools per token. A second seller following the first would likely receive less.</p>
      <p>We consider pools quoted in USDC, USDT or SOL. A pool needs at least 72 hours of history, $10,000 on its quote side and $1,000 of volume over the last day. Recently added liquidity in older pools can still count. Each pool’s depth comes from one of three methods, and a token page names the method beside every pool:</p>
      <ul>
        <li><strong>Constant-product formula.</strong> For a constant-product pool such as PumpSwap, we multiply its quote reserve by 1 − √(1 − impact). The formula is exact only for pools of this kind.</li>
        <li><strong>Walked on chain.</strong> For Orca Whirlpools, Raydium CLMM and Meteora DLMM we read the pool’s liquidity from Solana mainnet accounts and sum what each tick or bin would pay.</li>
        <li><strong>Measured from trades.</strong> For other concentrated pools, or when the chain read fails, we estimate depth from up to 300 trades. If the relationship between size and price movement is too uncertain, we leave the pool out and say why.</li>
      </ul>
      <h2>How close is the estimate?</h2>
      <p>Every depth figure on this site is an estimate. On 11 Dec 2026, 16 of 20 tokens across three sectors were within 2× of Jupiter’s quotes. One token had no quote. Private market makers can provide extra liquidity, and high fees can reduce what a seller receives. We exclude both. To rerun the comparison, follow <code>docs/depth-audit.md</code> in the repository.</p>
      <h2>Weights</h2>
      <p>A token enters at the rule’s sellable floor and leaves below half that amount. The sellable-weighted and cap-weighted portfolios apply the same weight cap. A token whose share would exceed the cap is held at the cap. What it gives up is shared among the other tokens in proportion to their own values, and this repeats until no token is above the cap. With five tokens and a 25% cap, for example, every token worth more than a quarter of the total sits at exactly 25%, and the others split what is left. Weights are whole basis points and each set sums to exactly 100%.</p>
      <p>Solana devnet holds the rule and the weights of each index in its IndexSpec account. The weights of a persistent index are set once a week: at the first depth measurement after Monday 00:00 UTC that is at least six days after the last set. A visitor’s index keeps the weights of its preview. Depth is measured more often than weights are set, and an estimate can change a lot between two measurements. An index page therefore shows the stored weights with their epoch and date, and when the latest measurement would choose different ones it says so and prints under each stored weight what it would be if weights were set now.</p>
      <h2>Prices and levels</h2>
      <p>Prices are GeckoTerminal token prices in dollars, posted to a MagicBlock rollup once a minute. The program refuses a post that moves a price by more than 0.5% plus 0.1% for each second since the previous post, and never accepts a move above 10%. A price counts as fresh for a limit each index carries in its state in the rollup: two minutes for the three persistent indices, and three price intervals (three minutes) for weights the service loads from now on.</p>
      <p>The program computes both levels in the rollup from those prices. Each starts at 1,000 when the index is activated and tracks the value of holding its tokens until the next rebalance. Above 10% stale weight the index degrades. Above 30%, or with too few fresh prices, the level freezes. Emergency rebalances remove dead tokens at their last posted prices. An index page reads its level from the rollup account and links to it.</p>
      <p>The backtest applies a set of weights to up to 30 daily closes. It is not the on-chain level history. Each date needs a price for every constituent. A seven-day change needs a close exactly seven calendar days earlier. The chart window changes which dates you see and keeps the original starting level.</p>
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
