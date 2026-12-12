# Architecture

```
Solana:   Registry, IndexSpec (rule JSON + chosen weights)                     never delegated
Rollup:   Payer (delegated sponsor; keeps the pages' nonces)
          TokenBoard pages, IndexState, LevelBoard pages                       ephemeral, never committed, each at a nonce
depthmarkd (Rust): universe -> depth -> selection -> SetWeights (Solana), Reseed + PostPrices (rollup); read API
Worker:   relay for CreateIndex, proxy to the read API, daily note
Hydra:    UpdateLevel per index (160 slots, about 8 s locally), Roll (a day and an hour); the payer sponsors and may cancel each
Consumer: any rollup program, through crates/depthmark-reader
```

## Flow

1. A creator composes a rule and publishes it: `CreateIndex` writes an `IndexSpec` in status draft. The rule is canonical JSON (`crates/indexmath/src/rules.rs`): one meaning, one byte string. The program stores it verbatim and enforces only the numbers.
2. The service measures the sector's pools, selects constituents and calculates weights. Every eight seconds the reporter checks for drafts matching an active preview less than ten minutes old. It verifies canonical rule bytes and all four numeric parameters before sending `SetWeights` on Solana. A draft without a matching preview waits for the scheduled depth pass. The reporter skips unsupported `checks` and `megafilter` rules.
3. In the rollup the service names each constituent's board slot (`SetToken`), posts prices (`PostPrices`), creates the index state (`InitPage`) and loads the weights (`Reseed`). The index starts at 1,000.
4. A Hydra crank calls `UpdateLevel`. Anyone else may too. The crank is the payer's: it pays the crank's ephemeral rent and is its cancel authority, so `CancelCrank` (a reporter) can end it once a reseed replaces it or the index retires. On the local rollup a crank left behind kept failing until Hydra's runner parked it, its rent locked, and a wallet could not cancel it there.
5. Daily, `Roll` moves the base to now. Weekly, new weights: `SetWeights` at the next epoch, then `Reseed`, which values the old weights at the prices of the moment and starts the new ones from exactly that level.

## Browser data

The chart uses UTC timestamps for the horizontal scale. A seven-day return requires a closing price on that exact date. Each candle measures the constituent’s side of the pool. The direct rollup reader updates every two seconds or falls back to eight-second Worker polling when no rollup endpoint is configured. The age clock runs independently of network requests.

The editor restores only canonical rules it can reproduce byte for byte. A live preview and its pinned comparison expire ten minutes after the source measurement. An expired preview cannot start a new publish request. The browser also checks the registry owner, creation pause and remaining ids before signing.

Venue scenarios group positive sellable values by DEX id across selected constituents only. Pool scenarios remove individual pools from one token. Neither modifies the program, current weights or other pool balances.

## Addresses nobody can block

Anyone who knows the address of an account the rollup is about to create can stop it for good: they send it lamports on Solana first, the rollup then shows a system account there, and the Magic program and Hydra refuse to create over it (rollup-kit's spike 4; about 0.001 SOL a block). Until 11 Dec every rollup-only account of Depthmark had such an address (`["board", page]`, `["levels", page]`, `["state", id]`), and so did both cranks, whose nonce the service set to the spec's epoch (`runtime_rollup.rs` at `acfb2a0` shows each refused). Now each one takes a nonce the reporter picks at random for the transaction that makes it, and that transaction writes the nonce into the account's parent:

| Made | At | Nonce kept by |
| --- | --- | --- |
| Token board page `p` (`p` below 32) | `["board", p, nonce]` | the payer, `boards[p]` |
| Level board page `p` (`p` below 64) | `["levels", p, nonce]` | the payer, `levels[p]` |
| The state of index `id` | `["state", id, nonce]` | the index's level slot, `state_nonce` (the slot names the index from then on) |
| A crank of index `id` | `["crank", payer, seed]` under Hydra, the seed `depthmark`, kind, id and the nonce in its last 8 bytes (the service's: four random bytes, then the epoch of the weights it runs) | the state, `cranks[kind]` |

The program, reader crate, service, browser and scripts derive addresses from the current parent nonce. A live page or state cannot be replaced. `CloseState` clears the slot. An occupied target returns `AddressTaken` and the next attempt uses a new random nonce. The payer has room for 32 token pages (4,800 tokens) and 64 level pages (index ids to 8,191).

## Where each value lives

| Value | Account | Layer | Why |
| --- | --- | --- | --- |
| Rule, weights in bps, epoch, status | `IndexSpec` | Solana | Depthmark's own decisions; permanent |
| Token prices | `TokenBoard` | rollup, ephemeral | CoinGecko data: overwritten each post, cannot be committed |
| Base prices, drifted weights, base levels | `IndexState` | rollup, ephemeral | derived from prices |
| Levels, averages, confidence, flags | `LevelBoard` | rollup, ephemeral | derived from prices |

Only the payer is delegated. No instruction commits a price, level or index state to Solana.

### Recovery after a full reset

A cold payer starts with zero nonces. If the delegated payer survived with its old nonces, the reporter appends the prior board PDA as a read-only account to `InitPage`. The program derives that address from the current parent, requires the account to be system-owned and empty, and requires a new nonce. The existing reporter and pause checks apply. This cannot displace a live page or replace an individual index state.

The service rebuilds pages before assigning token slots and reseeding. It stops on partial loss when surviving states or reference counts could point to old slots. A weightless state resumes at the surviving slot's levels or, after a short outage, the most recent fresh integer pair cached in memory for ten minutes. With neither source the index starts at 1,000. Recovery passed LiteSVM and mock RPC tests. The behavior of an actual MagicBlock restart is still unverified.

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

A dead token: its price goes stale, its contribution freezes at the last posted price, confidence widens. After 30 minutes the service sends emergency weights without it (the slot is left as it is, not retired), so the rug is taken as a loss at the last price rather than dropped from history. A token the reporter could not price at all (no feed price, or pools more than 2% apart, wider than a post's confidence may be) is not chosen in the first place: the reseed that loads the weights would wait for its price forever.

## Depth method

**Definition.** Sellable value at impact `d` is the dollars received selling a token until each pool's spot price has fallen by `d`. One definition of impact everywhere: the fall of spot. (An aggregator reports average execution against the starting price, which for the same sale is about half: 1.005% for a 2% fall.)

**Version 3, in `crates/indexmath/src/depth.rs`** (10 Dec 2026, after the live audit in `docs/depth-audit.md`):

1. A token's pools come from its own pool list (`tokens/{mint}/pools`): the eight largest by reserve quoted in USDC, USDT or SOL, with their composition from `pools/multi`.
2. Eligible: quote in USDC, USDT or SOL; at least 72 hours old; at least $10k on the quote side and $1k of 24-hour volume. The five deepest eligible pools add up.
3. A constant-product pool (GeckoTerminal DEX `raydium`, `pumpswap`, `fluxbeam`) is worth its quote side times `1 - sqrt(1 - d)`. The formula is exact for `x * y = k`; its trades are not read.
4. Any other pool is measured from its last 300 trades. In a pool that is locally constant product with quote reserve `Y`, a trade of `s` dollars (positive a buy) executes at `S (1 + s / Y)` against spot `S`, plus the fee in the trader's direction, and leaves spot at `S (1 + s / Y)^2`. So between consecutive trades `ln(P_k / P_k-1) = (s_k + s_k-1) / Y + f (d_k - d_k-1)`, with `d` the side. A least-squares fit with an intercept gives `1 / Y` and the fee bounce `f`. The pool is not counted with fewer than 30 changes, or when the impact is less than two standard errors above zero; a reading is capped at 25 times the quote side.
5. A token enters an index at the rule's floor (at least $5,000) and leaves below half of it.

**Version 4, in `services/depthmarkd/src/onchain.rs`** (11 Dec 2026): a concentrated pool of three programs is read from chain instead of from its trades. A pass collects each coin's concentrated pools among its five deepest eligible ones and reads them from a mainnet RPC in two batched calls: the pool accounts, then the tick or bin arrays a sale down to the impact can reach.

* Orca Whirlpools and Raydium CLMM (Uniswap v3 style): from the current square root of the price, through each initialized tick's `liquidity_net`, down when the token is token 0 and up when it is token 1, until the token's price has fallen by the impact. A range of liquidity `L` pays `L` times the change of `sqrt(P)` (or of `1 / sqrt(P)`), so one range is the constant-product formula exactly.
* Meteora DLMM: bins of one price each; a sale empties the other token from the active bin and from every bin within the impact of it.
* What the walk pays, in dollars at the quote token's price, is the pool's sellable value. The pool carries it as the constant-product reserve that would pay the same (dollars over `1 - sqrt(1 - d)`), so selection, weights and the audit are unchanged. A pool the chain does not answer for, of another program, or whose arrays do not decode keeps the regression.
* Fees stay out, as for every pool: a fee is taken from what the seller puts in, and does not change what a pool pays for a given move of its price. Where a pool's fee is far above the cheapest venue's this reads high against an aggregator (CLAUDIA in `docs/depth-audit.md`).

The layouts were read off mainnet accounts through the public RPC, and an ignored live test repeats it (`cargo test -p depthmarkd the_sol_usdc -- --ignored`).

The trade feed lists the newest first, within a block too, and stamps whole seconds; a busy pool trades several times a second. The decoder reverses the list and sorts by block only, so the order within a block, which is the only record of which trade came just before which, survives.

**What the earlier versions got wrong.** Version 1 (M0, composition times the formula for every pool) is exact for constant-product pools and wrong by 4 to 12 times low for concentrated pools and 100 times high for a bin pool whose quote liquidity sat far from the price. Version 2 (round 1) measured each sell against the execution price of the trade just before it, kept the median over the largest sells, and bounded constant-product pools by their quote side. On live data it read constant-product pools at a median of 4% of their known depth: after a buy, the reference price sits a whole fee above the sell's, so small sales look like large moves. The composition bound hid this for constant-product pools; for concentrated pools nothing did.

**Checked how.** `depthmarkd audit --jupiter` reads Jupiter's quotes at the matching execution impact and reports the ratio per token; `--control` also reads the tapes of constant-product pools, whose depth is known, and shows what each way of reading a tape makes of them. The round-1 reading and a sell-after-sell reading are kept as `Measure::Median` and `Measure::Pairs` for that comparison only.

**Known limits** (numbers in `docs/depth-audit.md`): liquidity at private market makers (Archer, BisonFi, GoonFi, Scorch) is not in CoinGecko's pool data, so tokens traded mostly there are underestimated; a concentrated pool of any other program (Byreal, Hadron, PancakeSwap v3, Meteora's DAMM, Manifest's book) still rests on its tape, and is not counted when the tape shows no impact (21% of xStocks' concentrated pools on 11 Dec, 75% the day before); fees are left out, which flatters high-fee pools. Liquidity added in the last 72 hours is not subtracted: no CoinGecko endpoint lists liquidity events, so seasoning rests on pool age.

## Trust

* The reporter is trusted for prices inside the program's bounds: a post may move a price by 0.5% plus 0.1% a second, 10% at most, with confidence up to 2%.
* The reporter is trusted for weights inside the program's bounds: exact sums, the cap, one epoch at a time, six days apart unless flagged.
* Nobody is trusted for levels: they are arithmetic on the board, and `UpdateLevel` takes no signer.
* The guardian can pause and never unpause; the admin sets roles.

## The Worker

* **Relay.** The Worker verifies the Privy token and the creator signature and checks that the transaction only requests a sponsored `CreateIndex`, with bounded compute fees. A conditional D1 insert reserves one of three sponsored indices per Privy user before submission. Duplicate requests return the same signature. An explicit RPC refusal releases the reservation. An ambiguous transport failure keeps it, and the browser verifies the signature on Solana.
* **Notes.** The daily job reads rounded weekly facts. Workers AI or a configured Claude model supplies a structured note. The guard rejects unknown figures or malformed output and permits one retry. The Worker removes rejected or stale notes and sets KV expiry from the source snapshot's timestamp, with a one-minute margin under 24 hours.
* **Proxy.** `/api/...` to the service's `/v1/...`, cached five seconds.

## Budget

A depth pass costs, for a universe of `n` coins: one `tokens/multi` call per 30, one pool list per coin, one `pools/multi` call per 30 candidate pools (eight a coin), and one trades call per concentrated pool among each coin's five deepest that the chain could not walk. On the 10 Dec audit, before any pool was walked, that was 3.5 tapes a coin in xStocks and 1.2 in meme coins; a 60-coin universe of the first kind cost about 2 + 60 + 16 + 210, so a pass is planned at 300 calls. On 11 Dec the chain walked 74% of xStocks' concentrated pools, which leaves about one tape a coin there; the plan was not lowered. The pool accounts are two `getMultipleAccounts` reads (100 accounts a call) on a mainnet RPC, not CoinGecko calls. The service plans for prices once a minute for up to 60 tokens (two `tokens/multi` calls: 86,400 a month) and a depth pass every two hours (108,000 a month): 194,400 of the hackathon key's 500,000. `Budget::plan` refuses the plan at startup if the key cannot carry it; the demo plan's 10,000 a month cannot.
