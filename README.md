# Depthmark

Sector indices for long-tail Solana tokens, weighted by **sellable value**: the dollars a holder would actually receive selling into a token's seasoned on-chain liquidity before the price falls 2%. Every index has a cap-weighted twin, and the gap between the two, what a sector is worth on paper against what could be sold, is the headline number.

Anyone can publish an index from a rule. Solana holds the rule and the weights Depthmark chose. Prices and levels live in a MagicBlock ephemeral rollup, where the level is computed on chain from a token price board and can be read by other rollup programs through a small reader crate.

Built for the Analytics, Data & Media track. Working name.

## What is verified and what is not

Verified means a command below ran and passed on 9 Dec 2026. **Nothing has touched devnet or mainnet, and no CoinGecko key was used**: there were none.

| Claim | How it was checked |
| --- | --- |
| The program builds for SBF and every instruction runs, refusals included | `cargo test -p depthmark --features runtime-tests`: 80 tests on the built `.so` in LiteSVM |
| A level is the buy-and-hold portfolio of its weights, exact weights, continuous across rolls and rebalances | `runtime_property`: four seeded walks of 350 steps over two indices that share a board |
| The largest index (25 constituents on 4 board pages) fits a crank's compute limit | `runtime_cu`: UpdateLevel 20,849 units, Roll 71,453, Reseed at most 52,609 |
| The delegated payer is created against the real delegation program | 2 of the 12 `runtime_rollup` tests, with a delegation program binary from MagicBlock's validator repository (see "Not verified") |
| Ephemeral pages, the Hydra crank and closing are well-formed calls | the other `runtime_rollup` tests, against rollup-kit's **mock** Magic program and a recorder at Hydra's address; the crank bytes equal what the official crate writes |
| Another program can read a level safely | `runtime_reader`: `programs/consumer` built for SBF, 6 tests |
| The TypeScript client and the Rust service build the same bytes as the program's tests | `pnpm test` (10 tests) and `cargo test -p depthmarkd` against `clients/depthmark/fixtures/depthmark.json`, which a LiteSVM run writes |
| The depth method, capped weights and the rule language | `cargo test -p indexmath`: 31 tests |
| A rule becomes an index end to end | `depthmarkd snapshot` and `depthmarkd audit` on `services/depthmarkd/fixtures` |

Not verified, because it needs devnet, a key or a browser:

* **Anything a real rollup does.** That an ephemeral page is created and survives, that Hydra fires `UpdateLevel` every N slots, what it costs, that a Solana `IndexSpec` is readable inside the rollup. The mocks only record what was sent.
* **Every CoinGecko response shape.** `services/depthmarkd/fixtures` is generated sample data in the documented shapes, not recordings: the onchain endpoints answer 401 without a key. The decoders have never seen a live response, and the DEX ids that mark a pool as constant product are from memory.
* **The depth method on live data.** It was redesigned after the first version failed its check against aggregator quotes (see "Depth method" in `docs/architecture.md`). The new estimator passes `audit` on the sample data by construction; whether it passes on real pools is the next thing to run with a key.
* The delegation program binary is a July 2026 build from MagicBlock's test fixtures; whether devnet runs the same build was not checked. Without the binary those two tests print a notice and pass.
* A deployable program id: the program builds with a placeholder address nobody holds a key for.

## Setup

```sh
export CARGO_TARGET_DIR=<a shared target directory>   # optional
export CARGO_INCREMENTAL=0
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"

# The program and the consumer test program (same command shape as rollup-kit)
pnpm run build:program

# Tests
cargo test -p indexmath                              # 31
cargo test -p depthmark --features runtime-tests     # 80, needs both .so files
cargo test -p depthmarkd                             # service
pnpm install && pnpm test && pnpm typecheck          # client

# One pass of the method on the sample sector
cargo run -p depthmarkd -- snapshot --rule services/depthmarkd/fixtures/rule.sample.json \
    --fixtures services/depthmarkd/fixtures
cargo run -p depthmarkd -- audit --rule services/depthmarkd/fixtures/rule.sample.json \
    --fixtures services/depthmarkd/fixtures --quotes services/depthmarkd/fixtures/jupiter-quotes.sample.json
```

`rollup-kit` must sit next to this repository (`../rollup-kit`): the crates depend on it by path and the client on its built `dist/` (`pnpm install` there first). After changing a layout, an error or an instruction: `pnpm run generate:fixtures`. Without `--fixtures`, `snapshot` reads the live API and needs `COINGECKO_API_KEY`.

Built and tested with cargo-build-sbf 4.5.0, platform-tools v1.57, host rustc 1.100.0 and LiteSVM 0.16.0. Equinox pins cargo-build-sbf 4.1.0 and platform-tools v1.54; those were not tried here.

`scripts/mutants.py` applies 166 one-line mutations to the program and the reader (drop a check, flip a rule) and reports any that no test notices.

## How CoinGecko API is used

CoinGecko is the only market data source. `depthmarkd` reads it through `feed-kit`'s client: the key in a header, a per-minute and monthly call budget checked at startup, retries with backoff.

| Endpoint | What for |
| --- | --- |
| `coins/markets?category=` | the coins of a sector, with market cap and FDV: the universe and the cap-weighted twin |
| `coins/list?include_platform=true` | coin id to Solana mint |
| `onchain/networks/solana/tokens/multi/{mints}` | price and each token's top pools |
| `onchain/networks/solana/pools/multi/{pools}?include_composition=true` | each pool's quote side, age, volume and DEX |
| `onchain/networks/solana/pools/{pool}/trades` | the sells depth is measured from |
| `onchain/networks/solana/pools/{pool}/ohlcv/day` | closes for the 30-day backtest |

**Sellable value** is the core of the product and is built entirely from this data. Each sell in a pool's recent trades shows what the pool paid and how far the price fell; `dollars out / execution impact` is the quote reserve the pool behaves as if it had, and the median over the largest sells is its depth. A token's sellable value at 2% is that depth times `1 - sqrt(0.98)`, summed over its five deepest pools that are at least 72 hours old. Pool composition is only a sanity bound. `docs/architecture.md` has the derivation and why it replaced the composition formula.

CoinGecko's terms forbid keeping API data beyond a 24-hour cache, so:

* responses live in service memory only, never longer than 24 hours and never on disk;
* values derived from them (token prices, base prices, drifted weights, index levels) are written only to **ephemeral rollup accounts**, which are overwritten every tick and cannot be committed to Solana;
* Solana holds only what Depthmark itself decided: the rule and the weights in basis points.

Every page and API answer that shows data carries "Powered by CoinGecko". A public launch redistributes a derived index and needs an agreement with CoinGecko first.

## How Solana is used

One Pinocchio program (`programs/depthmark`), 16 instructions.

| Account | Where | Holds |
| --- | --- | --- |
| `Registry` | Solana | roles, pause flags, the validator (all zeros = local mode) |
| `IndexSpec` | Solana | creator, name, the rule as canonical JSON, up to 25 constituents with both weights, epoch |
| `Payer` | delegated | sponsors the rollup-only accounts and the cranks |
| `TokenBoard` pages | rollup only | 150 token price slots a page |
| `IndexState` | rollup only | base levels, base prices, drifted weights |
| `LevelBoard` pages | rollup only | 128 published levels a page |

* A creator publishes a rule with `CreateIndex` (a relay pays). A reporter sets weights with `SetWeights`: both columns must sum to exactly 10,000, every sellable weight under the index's cap, at least 6 days apart unless flagged as an emergency.
* In the rollup the reporter posts token prices in batches of up to 40 (`PostPrices`); each is checked on its own against a move cap, a confidence cap and its timestamp, and a refused post is flagged while the rest land.
* **Levels are computed on chain**, by `UpdateLevel`, which anyone (in practice a Hydra crank) may call: `level = base_level * sum(weight_i * price_i / base_price_i)`, for both weightings. Reporter load therefore grows with tokens, not with indices. A stale price keeps contributing its last value and widens the confidence; more than 10% stale weight marks the level degraded, more than 30% halts it at its last value.
* `Roll` (daily) and `Reseed` (at a rebalance) move the base without moving the level: continuity is enforced by the program, to the atom.
* `crates/depthmark-reader` is what a consumer program imports: it checks the owner, the page, the index id, halted, age and confidence before returning a level.

## Layout

```
programs/depthmark/      src/{lib,state,error,registry,spec,board,level}.rs   tests/{runtime_*,abi_fixtures}.rs
programs/consumer/       the test program that reads a level through the reader
crates/depthmark-reader/ no_std: the level board layout and the consumer's read
crates/indexmath/        depth.rs (sellable value, audit), weights.rs, rules.rs
services/depthmarkd/     src/{chain,cg,source,rebalance,snapshot,main}.rs   fixtures/
clients/depthmark/       src/{constants,pda,accounts,instructions,errors}.ts   fixtures/depthmark.json
scripts/mutants.py
```

## Where this differs from the design

* **Depth is measured from trades**, not computed from composition with a clamped correction (`kappa`). The original formula failed its accuracy gate.
* **25 constituents, not 30**: `SetWeights` carries every mint and both weights in one transaction and a 26th does not fit a packet. `IndexSpec` is 1,560 bytes and `IndexState` 1,448.
* `cap_bps * min_n >= 10,000` (the design said `top_n`): every size the index may have must be able to reach 100% under the cap.
* A board slot counts the index states that hold it and cannot be reused while one does; `SetToken` with the zero mint retires a slot at its last price.
* `Reseed` takes the maximum price age per index, and refuses a resume level for a state that already holds weights, so a reporter cannot restate a live index.
* `ScheduleCrank` schedules one crank a call (kind and nonce), not both at once.
* Liquidity added in the last 72 hours is not subtracted: no CoinGecko endpoint lists liquidity events. Seasoning rests on pool age.
