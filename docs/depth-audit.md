# Depth audit on live data (10 Dec 2026)

Statistics only: no CoinGecko or Jupiter data is kept here or anywhere in the repository. Every number below is a count, a share or a ratio that `depthmarkd audit` printed during the runs described, read off the terminal.

## How it was run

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

## The first run, and why the method changed

The first run (one sector, round-1 code, 20 coins) found two faults:

1. **One pool per token.** `tokens/multi` with `include=top_pools` names a single top pool, so a token's other pools were never seen. FARTCOIN (2.38) and USELESS (3.56) failed for that reason alone: Jupiter routed through pools the pass had not looked at. Pools now come from each token's own pool list.
2. **The measurement read constant-product pools at about 4% of their depth.** Round 1 measured each sell against the execution price of the trade just before it. After a buy, that price sits a whole fee above a sell's at the same spot, so a sale of a few hundred dollars into a pool of millions showed up as a move of twice the fee. On the round-1 code, 11 of 16 measured pools fell outside the composition bound and were replaced by their quote side, which is why the constant-product tokens still passed (BOME 1.16, MEW 1.02, WIF 1.06, ZEREBRO 0.99).

The brief named the known error as upward (a small buy just before the sell makes its price too low a reference, by up to a third). On live data the error ran the other way and was far larger: a median of 4% of the known depth on constant-product pools (next section).

## Ways of reading a tape, on the control group

Median of measured depth over quote side, on constant-product pools (where the answer is 1):

| Reading | Meme coins: Raydium (pools) | Meme coins: PumpSwap | AI agents: Raydium | AI agents: PumpSwap |
| --- | --- | --- | --- | --- |
| Round 1: each sell against the trade before it (`median`) | 0.04 (8) | 0.11 (1) | 0.05 (4) | 0.37 (1) |
| A sell against a sell just before it (`pairs`) | 0.35 (10) | 0.53 (1) | 0.30 (5) | 0.65 (1) |
| **Regression with a fee-bounce term (`regression`)** | **0.93 (8)** | **0.78 (1)** | **0.99 (4)** | **1.37 (1)** |

The regression read 14 of the 18 constant-product tapes. Its 14 ratios run from 0.78 to 3.34 with a median of 0.98; 13 of 14 are within 2x and 10 of 14 within 25%. Pairs cancel the bounce but still read about a third of the depth; a likely cause, not checked further, is the 0.05% floor on what counts as a move, which keeps only the pairs whose move looks largest if prices carry any noise.

So the method became (version 3, `crates/indexmath/src/depth.rs`): a constant-product pool is its quote side, without reading its trades, and any other pool is the regression over its last 300 trades: each change between consecutive execution prices, regressed on the two trades around it (dollars, signed) and on the change of side (the fee bounce), with an intercept. The slope on dollars is one over the quote reserve the pool trades like. A pool the regression cannot read (fewer than 30 changes, or an impact less than two standard errors above zero) is not counted; a reading above 25 times the quote side is capped there.

## Coverage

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

## Sellable value against the aggregator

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

## Verdict

**The gate is not met.** 12 of the 17 audited tokens are within 2x of the aggregator under the method now in the code, against 8 of 17 for the composition formula (the first version) and for round 1's measurement. BOME, POPCAT, ZEREBRO, ARC, PIPPIN and SWARMS, whose counted liquidity is all in constant-product pools, are within 15%.

What the five failures are:

* **PENGU 5.5, NVDAX 5.6, CRCLX 3.8, TRUMP 2.2: liquidity Depthmark cannot see.** Each of those routes runs through private market makers (BisonFi, GoonFi V2, Scorch) that are not pools in CoinGecko's on-chain data, and NVDAX and CRCLX each have several concentrated pools whose tapes the regression could not read (not counted). Depthmark's estimate is low there: it counts what can be sold into listed, seasoned pools, and says so. Counting a market maker's quote as sellable depth would need a source of those quotes, which is not CoinGecko data.
* **CLAUDIA 0.37: an overestimate**, the direction that matters most for an exit-liquidity index. Its three Meteora bin pools read about twice their quote side from the small trades on their tapes (together about two thirds of its estimate), while the aggregator pays little more than its PumpSwap pool alone would. The likely reading: the liquidity sits in a few bins next to the price, so the depth a small trade meets is not the depth over a 2% move. Reading bin pools needs their bin distribution, which no CoinGecko endpoint gives.

What would move it further, in order of expected effect: read concentrated pools from their liquidity distribution on chain (an RPC read, not CoinGecko); weight the regression towards the larger trades of a tape, or require a tape that reaches a set fraction of the target impact; and decide in the product whether private market makers' quotes count as sellable depth.

## Shapes confirmed on the live API

`cargo test -p depthmarkd live -- --ignored` (4 tests, 10 Dec 2026): `coins/list?include_platform=true`, `coins/markets?category=`, `onchain/.../tokens/multi`, `.../pools/multi?include_composition=true`, `.../pools/{pool}/trades` (newest first by block), `.../pools/{pool}/ohlcv/day`, `.../dexes` and `coins/categories/list` decode with every field the service reads present, and one Jupiter quote has `inAmount`, `outAmount`, `priceImpactPct` and `routePlan`. One field name from memory was wrong: GeckoTerminal has no `raydium-cpmm` DEX id (Raydium's constant-product pools of both programs come as `raydium`); it was removed from the constant-product list.
