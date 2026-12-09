# Architecture

```
Solana:   Registry, IndexSpec (rule JSON + chosen weights)                     never delegated
Rollup:   Payer (delegated sponsor)
          TokenBoard pages, IndexState, LevelBoard pages                       ephemeral, never committed
depthmarkd (Rust): universe -> depth -> selection -> SetWeights (Solana), Reseed + PostPrices (rollup); read API
Worker:   relay for CreateIndex, proxy to the read API, daily note
Hydra:    UpdateLevel per index, Roll daily
Consumer: any rollup program, through crates/depthmark-reader
```

## Flow

1. A creator composes a rule and publishes it: `CreateIndex` writes an `IndexSpec` in status draft. The rule is canonical JSON (`crates/indexmath/src/rules.rs`): one meaning, one byte string. The program stores it verbatim and enforces only the numbers.
2. The service runs the rule (`snapshot::build`): the sector's coins, their pools, depth, selection, weights. It sends `SetWeights` on Solana, which makes the index active at epoch 1.
3. In the rollup the service names each constituent's board slot (`SetToken`), posts prices (`PostPrices`), creates the index state (`InitPage`) and loads the weights (`Reseed`). The index starts at 1,000.
4. A Hydra crank calls `UpdateLevel`. Anyone else may too.
5. Daily, `Roll` moves the base to now. Weekly, new weights: `SetWeights` at the next epoch, then `Reseed`, which values the old weights at the prices of the moment and starts the new ones from exactly that level.

## Where each value lives

| Value | Account | Layer | Why |
| --- | --- | --- | --- |
| Rule, weights in bps, epoch, status | `IndexSpec` | Solana | Depthmark's own decisions; permanent |
| Token prices | `TokenBoard` | rollup, ephemeral | CoinGecko data: overwritten each post, cannot be committed |
| Base prices, drifted weights, base levels | `IndexState` | rollup, ephemeral | derived from prices |
| Levels, averages, confidence, flags | `LevelBoard` | rollup, ephemeral | derived from prices |

Nothing in the program commits: the only delegated account is the fee payer, and no instruction schedules a commit. A rollup reset therefore loses every level. The service recovers by reseeding with a resume level it reads before the reset or recomputes; `Reseed` accepts one only for a state that holds no weights.

## Level maths

```
r_i       = price_i * 1e9 / base_price_i                      (rounded down)
level     = base_level * sum(dw_sell_i * r_i) / 1e18          (cap_level with dw_cap)
conf_bps  = sum(dw_sell_i * (fresh_i ? conf_i : 10,000)) / 1e9
DEGRADED  more than 10% of the sellable weight has no fresh price
HALTED    more than 30%, or fewer than min_n constituents are fresh: only the status fields change
ema       closes elapsed / (300 + elapsed) of the gap to the level at each update
```

Weights are basis points on Solana and billionths in the rollup. Both columns of a state always sum to exactly 1e9: `Reseed` multiplies bps by 100,000, and `Roll` rounds each drifted weight down and gives what rounding dropped to the largest. So at unchanged prices a level equals its base level exactly, which is what makes a roll and a rebalance continuous to the atom. The property test holds a floating-point buy-and-hold portfolio next to the program through 1,400 steps; the largest gap seen is far below one part in a million.

A dead token: its price goes stale, its contribution freezes at the last posted price, confidence widens. The service then retires the slot and sends emergency weights without it, so the rug is taken as a loss at the last price rather than dropped from history.

## Depth method

**Definition.** Sellable value at impact `d` is the dollars received selling a token until each pool's spot price has fallen by `d`. One definition of impact everywhere: the fall of spot. (An aggregator reports average execution against the starting price, which for the same sale is about half: 1.005% for a 2% fall.)

**Version 1, rejected.** `sum over pools of kappa * Qs * (1 - sqrt(1 - d))`, with `Qs` the quote side from pool composition and `kappa` a correction for concentrated pools clamped to `[1, 4]`. Checked on 9 Dec 2026 against live aggregator quotes for six tokens (run outside this repository, with a key):

| Token | Pools | Aggregator / formula |
| --- | --- | --- |
| BOME, MEW | constant product | 2.2, 2.4 |
| FARTCOIN | concentrated + constant product | 4.4 |
| CRCLX, SPYX | concentrated | 10.3, 12.1 |
| MELANIA | bin pool | 0.01 |

About 2.0 of the constant-product gap was the impact definition (the aggregator was read at 2% execution impact, the formula sells to a 2% fall of spot). The rest is real: composition says nothing about where in the price range liquidity sits.

**Version 2, in `crates/indexmath/src/depth.rs`.** In a pool that is locally constant product with quote reserve `Y`, a sale that receives `u` dollars executes at an average price `e = u / Y` below the price before it. So every sell is a measurement `Y = u / e`.

1. From a pool's recent trades take each sell whose preceding trade was at most a quarter of its size (that trade's execution price stands in for the price before), with an execution impact between 0.05% and 50%.
2. The pool's depth is the median `u / e` over its 20 largest such sells, at least 5.
3. Sellable value is `depth * (1 - sqrt(1 - d))`.
4. Composition bounds the measurement: a constant-product pool's measured depth must be within 2 times its quote side, else the quote side is used; no pool is taken to be deeper than 25 times its quote side.
5. Too few sells: a constant-product pool falls back to its quote side (the formula is exact there); any other pool is not counted.
6. Eligibility is unchanged: quote in USDC, USDT or SOL; at least 72 hours old; at least $10k on the quote side and $1k of 24-hour volume; the five deepest pools add up. A token enters an index at the rule's floor (at least $5,000) and leaves below half of it.

Known error: the price before a sell is the last trade's execution price, not spot, which overstates depth by up to a third when that trade was a buy at the size limit (about 12% at a tenth). `depth::audit` reads an aggregator's quotes at the matching execution impact and reports the ratio; an estimate passes within 2 times. `depthmarkd audit` runs it for a whole index.

Not done: liquidity added in the last 72 hours is not subtracted (no endpoint lists liquidity events), and the method has not been run on live data.

## Trust

* The reporter is trusted for prices inside the program's bounds: a post may move a price by 0.5% plus 0.1% a second, 10% at most, with confidence up to 2%.
* The reporter is trusted for weights inside the program's bounds: exact sums, the cap, one epoch at a time, six days apart unless flagged.
* Nobody is trusted for levels: they are arithmetic on the board, and `UpdateLevel` takes no signer.
* The guardian can pause and never unpause; the admin sets roles.

## The Worker

* **Relay.** A creator signs `CreateIndex`; the relayer pays the fee and the rent. The relayer's signature goes on a transaction only if it is exactly that: fee payer the relayer, one `CreateIndex` of this program with one other signer as creator, nothing else but compute budget instructions, no lookup tables (`workers/src/relay.ts`). Three indices an account, counted in D1.
* **Notes.** Once a day the Worker fetches each index's facts (`GET /v1/index/{id}/week`: every figure already rounded the way it is to be printed), asks a language model for a headline, a body and up to four captions, and rejects the answer if it is not that shape or contains any number that is not in the facts (`workers/src/guard.ts`). It asks once more, then gives up: no note is better than a wrong one. A note lives in KV for 24 hours.
* **Proxy.** `/api/...` to the service's `/v1/...`, cached five seconds.

## Budget

The service plans for prices once a minute for up to 60 tokens (two `tokens/multi` calls: 86,400 a month) and a depth pass of up to 120 calls every two hours (43,200 a month): 129,600 of the hackathon key's 500,000. One index of 20 constituents uses about half of that. `Budget::plan` refuses the plan at startup if the key cannot carry it; the demo plan's 10,000 a month cannot.
