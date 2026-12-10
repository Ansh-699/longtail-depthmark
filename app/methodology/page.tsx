export default function Methodology() {
  return (
    <>
      <h1>Methodology</h1>
      <h2>Sellable value</h2>
      <p>
        A token's sellable value is the dollars a holder would receive selling it into its pools until each pool's price has fallen by the index's impact, 2% by default: the pool's depth times 1 − √(1 − impact). How depth is found depends on the pool.
      </p>
      <ul>
        <li>A constant-product pool (Raydium, PumpSwap, FluxBeam) is as deep as its quote side: for x · y = k the formula is exact.</li>
        <li>
          Any other pool (concentrated liquidity, bins) is measured from its last 300 trades. Each change between two consecutive trade prices is fitted against the size of the two trades around it and the fee a change of side adds; the fit gives the reserve the pool trades like. A pool whose trades do not show a
          price impact is not counted, and no pool is taken to be more than 25 times as deep as its quote side.
        </li>
        <li>A pool counts if it is quoted in USDC, USDT or SOL, is at least 72 hours old, holds at least $10,000 on its quote side and traded at least $1,000 in 24 hours. A token's five deepest pools add up.</li>
        <li>A token enters an index at the rule's floor and leaves below half of it.</li>
      </ul>
      <p>
        Checked against Jupiter's quotes on 10 December 2026: 12 of 17 tokens across three sectors within 2 times. Where it is off it is mostly low, because liquidity held by private market makers is not in the pool data it reads. Details are in the
        repository's <code>docs/depth-audit.md</code>.
      </p>
      <h2>Weights</h2>
      <p>Weights are proportional to sellable value, capped per token, and sum to exactly 100%. The twin uses market cap with the same cap. Both are set on Solana once a week, or at once when a token dies.</p>
      <h2>Levels</h2>
      <p>
        A level is the value of a buy-and-hold portfolio of the weights, starting at 1,000. It is computed on chain in a MagicBlock rollup from a board of token prices, by an instruction anyone can call. When more than 10% of an index's weight has no
        fresh price the level is marked degraded; above 30% it halts at its last value. A token that dies is dropped at its last posted price, so the loss stays in the index.
      </p>
      <h2>What this is not</h2>
      <p>
        The chart is a backtest of today's weights over the last 30 days, not a record: market data may not be stored for longer than a day. Sellable value describes one seller at one moment; two holders selling together would each get less.
      </p>
    </>
  );
}
