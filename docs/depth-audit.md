# Depth audit on live data

Statistics only: no CoinGecko or Jupiter data is kept here or anywhere in the repository. Every number below is a count, a share or a ratio that `depthmarkd audit` printed during the runs described (piped through a filter that dropped every dollar figure before anything was written), or one read from Solana's public RPC.

## 11 Dec 2026: concentrated pools read from chain (method version 4)

**16 of 20 audited tokens are within 2x of Jupiter (19 could be compared), against 12 of 17 on 10 Dec.** Every xStock Jupiter could quote is within 2x (3 of 5 on 10 Dec). Read as 10 Dec read it, every audited token within 2x, the gate is still not met: two tokens sold mostly through private market makers read low, and one token's Meteora pairs read high because of their fees (below). Read as the plan words it (in each of three sectors, five tokens within 2x), meme coins (6) and xStocks (7) pass and AI agents cannot: only 4 of its coins clear the entry floor.

### How it was run

The same command as on 10 Dec without `--pools` (it prints dollars), at two commits, on 11 Dec between 18:49 and 19:06 IST:

```sh
(set -a; . <file holding the CoinGecko key>; set +a
 depthmarkd audit --rule docs/audit-rules/solana-meme-coins.json --rule docs/audit-rules/ai-agents.json \
     --rule docs/audit-rules/xstocks-ecosystem.json --jupiter --universe 15 --audit-tokens 8 --control)
```

* `1065f87`: Orca Whirlpools and Raydium CLMM pools walked on chain (`services/depthmarkd/src/onchain.rs`): from the current price through each initialized tick's liquidity to a 2% fall of the token's price; the quote paid out is the pool's sellable value.
* `cb77d94`: Meteora DLMM pairs walked too, bin by bin: the other token in the active bin and in every bin within 2% of it.
* A pool the chain does not answer for, or of any other program, keeps version 3's regression over its trades. Pool accounts came from Solana's public mainnet RPC (two batched reads a pass); CoinGecko took 161 calls a run (53, 33 and 75 for the three sectors, every eligible pool's trades read as well for the comparison columns); Jupiter 6 quotes a token.
* The yardstick is unchanged: Jupiter's dollars at 1.005% execution impact against a small reference sale, the impact that matches a 2% fall of spot in a constant-product pool.

### Coverage at `cb77d94`

| | Meme coins | AI agents | xStocks |
| --- | --- | --- | --- |
| Coins with a Solana mint looked at | 15 | 15 | 15 |
| ...with at least one counted pool | 15 | 7 | 14 |
| Constituents (enter at $5,000) | 12, active | 4, **suspended** (5 needed) | 12, active |
| Pools looked at | 117 | 76 | 110 |
| Eligible (quote token, 72 h, $10k quote side, $1k volume) | 31 | 12 | 58 |
| ...constant product: valued by quote side | 12 | 6 | 0 |
| ...concentrated, among a token's five deepest: **walked on chain** | **16 of 19** | **5 of 6** | **43 of 58** |
| ...measured from trades instead | 0 | 1 | 3 |
| Valued at all (10 Dec: measured from trades) | 84% (61%) | 100% (100%) | 79% (25%) |
| Sellable value over market cap | 0.022% | 0.066% | 0.100% |
| Active share: sellable weights against cap weights | 39.0% | none (suspended) | 23.4% |

At `1065f87`, before Meteora pairs were walked, 11 of 19, 1 of 6 and 38 of 57 concentrated pools were walked.

What the walk read, as depth over quote side (median, pools), next to what the regression read from the same pools' trades:

| | Walked on chain | Regression |
| --- | --- | --- |
| Meme coins: Orca / Raydium CLMM / Meteora | 4.47 (9) / 3.89 (2) / 3.16 (5) | 12.12 (4) / 5.18 (2) / 1.45 (2) |
| AI agents: Raydium CLMM / Meteora | 0.85 (1) / 1.84 (4) | 1.15 (1) / 1.79 (5) |
| xStocks: Raydium CLMM / Orca / Meteora | 9.07 (30) / 20.86 (8) / 13.01 (5) | 10.62 (4) / 3.98 (2) / 38.38 (2) |

The control group (constant-product pools, where the answer is 1) read by the regression: 0.93 (7) on meme coins' Raydium pools, 1.02 (3) on AI agents'.

### Against the aggregator

Aggregator over estimate, per audited token. "Regression" is version 3 on the same quotes as the last column (POPCAT's on `1065f87`'s); a dash means the regression valued none of the token's pools, or Jupiter gave no quote.

| Sector | Token | Regression (v3) | Ticks walked (`1065f87`) | **Ticks and bins walked (`cb77d94`)** | Jupiter's route (`cb77d94`) |
| --- | --- | --- | --- | --- | --- |
| Meme coins | BOME | 1.12 | 1.19 | **1.12** | Archer, BisonFi, Deriverse, GoonFi V2, Raydium, Scorch |
| | USELESS | 2.62 | 1.74 | **1.94** | BisonFi, Raydium CP, Scorch, Whirlpool |
| | TRUMP | 0.74 | 2.04 | **0.83** | BisonFi, Meteora DLMM, Raydium CLMM, Scorch, Whirlpool |
| | MEW | 1.01 | 1.01 | **1.01** | BisonFi, Deriverse, Raydium |
| | FARTCOIN | 1.89 | 1.90 | **1.93** | BisonFi, Deriverse, Raydium, Scorch, Whirlpool |
| | WIF | 1.11 | 1.02 | **1.05** | BisonFi, Byreal, Deriverse, Raydium, Scorch, Whirlpool |
| | BONK | - | (below the floor) | **2.33** | Archer, GoonFi V2, Meteora DLMM, Scorch, Whirlpool |
| | PENGU | 11.57 | 3.01 | **2.91** | BisonFi, Deriverse, GoonFi V2, Meteora DLMM, Scorch, Whirlpool |
| | POPCAT | 0.99 | 0.99 | (not among the 8) | |
| AI agents | PIPPIN | 0.95 | 0.99 | **0.95** | BisonFi, Deriverse, Meteora DLMM, PancakeSwap, Raydium, Raydium CLMM, Whirlpool |
| | ARC | 1.05 | 0.99 | **1.05** | Archer, BisonFi, Byreal, Deriverse, GoonFi V2, Raydium, Raydium CLMM, Scorch, Whirlpool |
| | CLAUDIA | 0.24 | 0.44 | **0.33** | BisonFi, Byreal, Deriverse, Meteora DLMM, Pump.fun Amm |
| | SWARMS | 1.00 | 1.01 | **1.00** | BisonFi, Byreal, Deriverse, Meteora DLMM, PancakeSwap, Raydium, Scorch |
| xStocks | NVDAX | 3.19 | 1.28 | **1.27** | BisonFi, GoonFi V2, Meteora DLMM, Raydium CLMM |
| | SPCXX | - | 1.53 | **1.58** | Byreal, GoonFi V2, Raydium CLMM, Scorch |
| | SPYX | - | 1.39 | **1.43** | BisonFi, Byreal, GoonFi V2, Raydium CLMM |
| | QQQX | 134.79 | 1.08 | **1.08** | Byreal, GoonFi V2, Raydium CLMM, Whirlpool |
| | CRCLX | 15.08 | 1.02 | **1.02** | BisonFi, Raydium CLMM, Scorch |
| | TSLAX | - | 1.62 | **1.48** | GoonFi V2, Raydium CLMM |
| | GOOGLX | - | - | **-** | Jupiter answered HTTP 400 to every quote, twice a minute apart |
| | AMZNX | 2.14 | 0.84 | **0.86** | Byreal, Denali, Raydium CLMM, Whirlpool |
| **Within 2x** | | **8 of 20** | **16 of 20** | **16 of 20** | |

At `cb77d94` the median ratio over the 19 comparable tokens is 1.08, and 10 of 19 are within 25%. By sector: meme coins 6 of 8, AI agents 3 of 4, xStocks 7 of 8 (7 of 7 that Jupiter could quote).

### What the four left out are

* **BONK 2.33, PENGU 2.91: liquidity Depthmark cannot see**, as on 10 Dec. Their routes run through private market makers (Archer, BisonFi, GoonFi V2, Scorch) that are not pools in CoinGecko's data. Both read low, the safe direction for an exit-liquidity index. BONK entered the index only once its Meteora pairs were walked (its trades had valued none of them).
* **GOOGLX: not comparable.** Jupiter answered HTTP 400 to its quotes, and again a minute later.
* **CLAUDIA 0.33: the fees of its Meteora pairs.** Its estimate is a PumpSwap pool (29%) and four Meteora DLMM pairs (71%, the largest 51%). Read from the public RPC on 11 Dec: the largest pair (bin step 50) spreads its 2% range over 5 bins of 19% to 21% each, so a sale of all of it executes 1.01% below the active price, and the 1.005% yardstick counts 0.99 of it; the yardstick counts 0.75 to 1.00 of the other pairs. Jupiter does route through the two largest pairs. But the pairs charge a base fee of 0.50% to 1.50%, plus a variable fee that grows as a sale crosses bins, by up to 1.08% to 2.64% more at each pair's cap, all taken from the seller's tokens: a sale through those pairs alone, half the size of the largest pair's walk, executed 1.63% below the price of a 1-token sale routed anywhere. The walk counts what the bins pay out and leaves fees out, as the method does for every pool; the yardstick counts a pool's fee above the reference venue's as impact. So this is a definition gap, not a misread: a fee-aware definition (bins count only while their price less the pool's fee is within the impact) would shrink high-fee pools, and to stay consistent would also shrink constant-product pools by their 0.25% to 1% fees and measure the yardstick against the market price rather than the reference sale. Not done.

## 10 Dec 2026: version 3, the regression over trades

### How it was run

```sh
set -a; . <file holding the CoinGecko key>; set +a
depthmarkd audit --rule docs/audit-rules/solana-meme-coins.json \
                 --rule docs/audit-rules/ai-agents.json \
                 --rule docs/audit-rules/xstocks-ecosystem.json \
                 --jupiter --universe 15 --audit-tokens 8 --control --pools
```

* **Sectors**: CoinGecko categories `solana-meme-coins`, `ai-agents` and `xstocks-ecosystem`, each the 15 largest coins by market cap that have a Solana mint. The rule is the same for all three (`docs/audit-rules/`): enter at $5,000 sellable, pools at least 72 hours old, top 20 by sellable value, 25% cap, 2% impact.
* **Pools**: each token's list of pools (`tokens/{mint}/pools`), the 8 largest by reserve quoted in USDC, USDT or SOL, their composition from `pools/multi`, and the last 300 trades of each of a token's five deepest eligible pools.
* **Aggregator**: Jupiter's public quote API (`lite-api.jup.ag/swap/v1/quote`), selling each audited token into USDC. For each token, one small reference sale (the estimate / 64, at least $5) and a ladder of sales from a quarter to four times the estimate, widened until the quotes bracket the target. Execution impact is measured against the reference sale (`1 - price / reference price`, so fees cancel), and the aggregator's dollars are read, by interpolation, at the execution impact that matches a 2% fall of spot: 1.005%. Jupiter's own `priceImpactPct` is not used.
* **Ratio** = aggregator dollars at that impact / Depthmark's sellable value. The gate is within 2x either way.
* **Control group** (`--control`): the trades of constant-product pools are read too. Their depth is known (the quote side: `x * y = k` makes the formula exact), so they show how right each way of reading a trade tape is.
* The xStocks sector of the second run was printed past the end of a truncated terminal capture, so it was run once more on its own with the same command (same universe, no control group, since it has no constant-product pools); the table below is from that run.
* CoinGecko calls: about 260 in all this round (shape tests, a first one-sector run, the three-sector run, the xStocks repeat), of the 300 allowed.

### The first run, and why the method changed

The first run (one sector, round-1 code, 20 coins) found two faults:

1. **One pool per token.** `tokens/multi` with `include=top_pools` names a single top pool, so a token's other pools were never seen. FARTCOIN (2.38) and USELESS (3.56) failed for that reason alone: Jupiter routed through pools the pass had not looked at. Pools now come from each token's own pool list.
2. **The measurement read constant-product pools at about 4% of their depth.** Round 1 measured each sell against the execution price of the trade just before it. After a buy, that price sits a whole fee above a sell's at the same spot, so a sale of a few hundred dollars into a pool of millions showed up as a move of twice the fee. On the round-1 code, 11 of 16 measured pools fell outside the composition bound and were replaced by their quote side, which is why the constant-product tokens still passed (BOME 1.16, MEW 1.02, WIF 1.06, ZEREBRO 0.99).

The brief named the known error as upward (a small buy just before the sell makes its price too low a reference, by up to a third). On live data the error ran the other way and was far larger: a median of 4% of the known depth on constant-product pools (next section).

### Ways of reading a tape, on the control group

Median of measured depth over quote side, on constant-product pools (where the answer is 1):

| Reading | Meme coins: Raydium (pools) | Meme coins: PumpSwap | AI agents: Raydium | AI agents: PumpSwap |
| --- | --- | --- | --- | --- |
| Round 1: each sell against the trade before it (`median`) | 0.04 (8) | 0.11 (1) | 0.05 (4) | 0.37 (1) |
| A sell against a sell just before it (`pairs`) | 0.35 (10) | 0.53 (1) | 0.30 (5) | 0.65 (1) |
| **Regression with a fee-bounce term (`regression`)** | **0.93 (8)** | **0.78 (1)** | **0.99 (4)** | **1.37 (1)** |

The regression read 14 of the 18 constant-product tapes. Its 14 ratios run from 0.78 to 3.34 with a median of 0.98; 13 of 14 are within 2x and 10 of 14 within 25%. Pairs cancel the bounce but still read about a third of the depth; a likely cause, not checked further, is the 0.05% floor on what counts as a move, which keeps only the pairs whose move looks largest if prices carry any noise.

So the method became (version 3, `crates/indexmath/src/depth.rs`): a constant-product pool is its quote side, without reading its trades, and any other pool is the regression over its last 300 trades: each change between consecutive execution prices, regressed on the two trades around it (dollars, signed) and on the change of side (the fee bounce), with an intercept. The slope on dollars is one over the quote reserve the pool trades like. A pool the regression cannot read (fewer than 30 changes, or an impact less than two standard errors above zero) is not counted; a reading above 25 times the quote side is capped there.

### Coverage

| | Meme coins | AI agents | xStocks |
| --- | --- | --- | --- |
| Coins with a Solana mint looked at | 15 | 15 | 15 |
| ...with at least one counted pool | 12 | 8 | 8 |
| Constituents (enter at $5,000) | 11, active | 4, **suspended** (5 needed) | 5, active |
| Pools looked at | 119 | 80 | 108 |
| Eligible (quote token, 72 h, $10k quote side, $1k volume) | 29 | 12 | 57 |
| ...constant product: valued by quote side | 11 | 7 | 0 |
| ...concentrated: measured from their trades | 11 of 18 (61%) | 5 of 5 (100%) | 14 of 57 (25%; 5 of the 57 were beyond a token's five deepest and not read) |
| Tapes read / readable by the regression (all pools read, control group included) | 20 of 29 (69%) | 10 of 12 (83%) | 14 of 52 (27%) |
| Sellable value over market cap | 0.023% | 0.066% | 0.024% |
| Active share: sellable weights against cap weights | 34.0% | none (suspended) | 3.0% (four of five at the 25% cap both ways) |

Across the three sectors the regression read a depth from 44 of the 93 tapes it was given (47%). xStock pools are the hard case: concentrated pools that trade in small sizes and whose tapes mostly do not show an impact two standard errors above zero.

Where the regression did read a concentrated pool, it mostly found it deeper than its quote side, as concentrated liquidity should be: median ratio of depth read over quote side 3.3 (Meteora), 4.6 (Orca) and 5.5 (Raydium CLMM) in meme coins, 1.85 (Meteora) in AI agents, and 6.2 to 31 by DEX in xStocks. M0 had found aggregator over composition 4.4 to 12 for concentrated pools.

### Sellable value against the aggregator

Aggregator over estimate, per audited token (the constituents with the most sellable value). The bold column is the method now in the code; the others read concentrated pools another way on the same tapes and quotes (constant-product pools are their quote side in every column).

| Sector | Token | Quote side only (v1) | Round 1 median | Pairs | **Regression (v3)** | Jupiter's route |
| --- | --- | --- | --- | --- | --- | --- |
| Meme coins | BOME | 1.14 | 1.14 | 1.14 | **1.14** | BisonFi, Byreal, Deriverse, Raydium, Scorch, Whirlpool |
| | USELESS | 4.00 | 2.91 | 2.21 | **1.83** | BisonFi, Raydium CP, Scorch, Whirlpool |
| | TRUMP | 4.59 | 6.85 | 4.68 | **2.18** | BisonFi, Meteora DLMM, Raydium CLMM, Scorch, Whirlpool |
| | FARTCOIN | 2.29 | 2.30 | 2.09 | **1.98** | BisonFi, Raydium, Scorch, Whirlpool |
| | WIF | 0.96 | 0.97 | 0.97 | **0.93** | BisonFi, Byreal, Deriverse, Raydium, Whirlpool |
| | PENGU | 8.20 | 14.49 | 5.61 | **5.50** | BisonFi, GoonFi V2, Scorch, Whirlpool |
| | POPCAT | 0.99 | 0.99 | 0.99 | **0.99** | BisonFi, Byreal, Raydium |
| | ZEREBRO | 1.00 | 1.00 | 1.00 | **1.00** | BisonFi, Byreal, Deriverse, Meteora DLMM, Raydium, Whirlpool |
| AI agents | ARC | 1.02 | 1.02 | 1.02 | **1.02** | BisonFi, Byreal, Deriverse, Meteora DLMM (+Pro), Raydium (+CLMM), Whirlpool |
| | PIPPIN | 0.99 | 0.99 | 0.99 | **0.99** | BisonFi, Byreal, Deriverse, Meteora DLMM, Raydium, Whirlpool |
| | CLAUDIA | 0.58 | 0.67 | 0.46 | **0.37** | BisonFi, Meteora DLMM, Pump.fun Amm, Whirlpool |
| | SWARMS | 0.99 | 0.99 | 0.99 | **0.99** | BisonFi, Byreal, Deriverse, Raydium, Raydium CLMM |
| xStocks | NVDAX | 15.40 | 162.71 | 12.62 | **5.55** | BisonFi, GoonFi V2, Meteora DLMM, Raydium CLMM |
| | MSTRX | 4.49 | 26.52 | 5.48 | **1.01** | BisonFi, Meteora DLMM, Raydium CLMM |
| | CRCLX | 4.93 | 43.97 | 10.27 | **3.82** | BisonFi, Byreal, Raydium CLMM, Scorch |
| | INTCX | 19.84 | 8.48 | 5.45 | **0.82** | BisonFi, Meteora DLMM, Raydium CLMM, Whirlpool |
| | COINX | 3.69 | 2.59 | 0.99 | **1.41** | BisonFi, Byreal, Raydium CLMM, Whirlpool |
| **Within 2x** | | **8 of 17** | **8 of 17** | **9 of 17** | **12 of 17** | |

Median ratio under the regression: 1.02 over the 17 tokens.

### Verdict

**The gate is not met.** 12 of the 17 audited tokens are within 2x of the aggregator under the method now in the code, against 8 of 17 for the composition formula (the first version) and for round 1's measurement. BOME, POPCAT, ZEREBRO, ARC, PIPPIN and SWARMS, whose counted liquidity is all in constant-product pools, are within 15%.

What the five failures are:

* **PENGU 5.5, NVDAX 5.6, CRCLX 3.8, TRUMP 2.2: liquidity Depthmark cannot see.** Each of those routes runs through private market makers (BisonFi, GoonFi V2, Scorch) that are not pools in CoinGecko's on-chain data, and NVDAX and CRCLX each have several concentrated pools whose tapes the regression could not read (not counted). Depthmark's estimate is low there: it counts what can be sold into listed, seasoned pools, and says so. Counting a market maker's quote as sellable depth would need a source of those quotes, which is not CoinGecko data.
* **CLAUDIA 0.37: an overestimate**, the direction that matters most for an exit-liquidity index. Its three Meteora bin pools read about twice their quote side from the small trades on their tapes (together about two thirds of its estimate), while the aggregator pays little more than its PumpSwap pool alone would. The likely reading: the liquidity sits in a few bins next to the price, so the depth a small trade meets is not the depth over a 2% move. Reading bin pools needs their bin distribution, which no CoinGecko endpoint gives.

What would move it further, in order of expected effect: read concentrated pools from their liquidity distribution on chain (an RPC read, not CoinGecko); weight the regression towards the larger trades of a tape, or require a tape that reaches a set fraction of the target impact; and decide in the product whether private market makers' quotes count as sellable depth.

### Shapes confirmed on the live API

`cargo test -p depthmarkd live -- --ignored` (4 tests, 10 Dec 2026): `coins/list?include_platform=true`, `coins/markets?category=`, `onchain/.../tokens/multi`, `.../pools/multi?include_composition=true`, `.../pools/{pool}/trades` (newest first by block), `.../pools/{pool}/ohlcv/day`, `.../dexes` and `coins/categories/list` decode with every field the service reads present, and one Jupiter quote has `inAmount`, `outAmount`, `priceImpactPct` and `routePlan`. One field name from memory was wrong: GeckoTerminal has no `raydium-cpmm` DEX id (Raydium's constant-product pools of both programs come as `raydium`); it was removed from the constant-product list.
