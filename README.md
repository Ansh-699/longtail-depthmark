# Depthmark

Sector indices for long-tail Solana tokens, weighted by **sellable value**: the dollars a holder would actually receive selling into a token's seasoned on-chain liquidity before the price falls 2%. Every index has a cap-weighted twin, and the gap between the two, what a sector is worth on paper against what could be sold, is the headline number.

Anyone can publish an index from a rule. Solana holds the rule and the weights Depthmark chose. Prices and levels live in a MagicBlock ephemeral rollup, where the level is computed on chain from a token price board and can be read by other rollup programs through a small reader crate.

Built for the Analytics, Data & Media track. Working name.

## What is verified and what is not

Verified means a command below ran and passed on 9 Dec 2026; the test suites were run again in a fresh clone. **Nothing has touched devnet or mainnet, no CoinGecko key was used, and nothing was opened in a browser.**

| Claim | How it was checked |
| --- | --- |
| The program builds for SBF and every instruction runs, refusals included | `cargo test -p depthmark --features runtime-tests`: 84 tests on the built `.so` in LiteSVM |
| A level is the buy-and-hold portfolio of its weights: exact weights, continuous across rolls and rebalances | `runtime_property`: four seeded walks of 350 steps over two indices that share a board |
| The largest index (25 constituents on 4 board pages) fits a crank's compute limit | `runtime_cu`: UpdateLevel 20,849 units, Roll 71,453, Reseed at most 52,609 |
| The checks are tested, not just present | `scripts/mutants.py`: 166 one-line mutations of the program and the reader (drop a check, flip a rule). 161 failed a test on the first run; the 5 survivors were gaps in the tests, now closed, and all 5 are caught |
| The delegated payer is created against the real delegation program | 2 of the 12 `runtime_rollup` tests, with a delegation program binary from MagicBlock's validator repository (see below) |
| Ephemeral pages, the Hydra crank and closing are well-formed calls | the other `runtime_rollup` tests, against rollup-kit's **mock** Magic program and a recorder at Hydra's address; the crank bytes equal what the official crate writes |
| Another program can read a level safely | `runtime_reader`: `programs/consumer` built for SBF, 8 tests |
| The TypeScript client and the Rust service build the same bytes as the program's tests | `clients/depthmark/fixtures/depthmark.json`, written by a LiteSVM run in which all 16 instructions succeed, is reproduced byte for byte by `pnpm test` and by `cargo test -p depthmarkd` |
| The depth method, capped weights and the rule language | `cargo test -p indexmath`: 31 tests |
| A rule becomes an index end to end; the read API; the reporter's decisions | `cargo test -p depthmarkd`: 41 tests on `services/depthmarkd/fixtures`, plus the `snapshot` and `audit` commands |
| The note guard, the relay's check, Privy token verification, the rule form, the chart, the embed | `pnpm test`: 35 tests; `pnpm typecheck` |
| The scripts | dry runs of `scripts/init.mjs` and `scripts/devnet-e2e.mjs` (they print every instruction and make no network call); `--send` was never used |

Not verified, because it needs devnet, a key or a browser:

* **Anything a real rollup does.** That an ephemeral page is created and survives, that Hydra fires `UpdateLevel` every N slots, what it costs, that a Solana `IndexSpec` is readable inside the rollup. The mocks only record what was sent.
* **Every CoinGecko response shape.** `services/depthmarkd/fixtures` is generated sample data in the documented shapes, not recordings: the onchain endpoints answer 401 without a key. The decoders have never seen a live response, the composition field names and the DEX ids that mark a pool as constant product are from memory, and the Jupiter quote sample is made up too.
* **The depth method on live data.** It was redesigned after the first version failed its check against aggregator quotes (see "Depth method" in `docs/architecture.md`). The new estimator passes `audit` on the sample data by construction; whether it passes on real pools is the next thing to run with a key.
* **The service's loops** (`services/depthmarkd/src/run.rs`): they compile and every decision in them is a tested pure function, but no transaction was ever sent and no price was ever fetched.
* **The Worker and the web app.** Never deployed, built or opened. Next, vinext and Privy are not installed; the app type-checks against a hand-written declaration of the Privy exports it uses (`app/types/privy-shim.d.ts`). The Privy token check has only seen tokens its own test signs. The Workers AI model id and its JSON mode are from memory.
* The delegation program binary is a July 2026 build from MagicBlock's test fixtures (sha256 `2d6b859d…1718`); whether devnet runs the same build was not checked. Without the binary those two tests print a notice and pass.
* A deployable program id: the program builds with a placeholder address nobody holds a key for.
* `.github/workflows/ci.yml` has never run: there is no remote.

## Setup

```sh
export CARGO_TARGET_DIR=<a shared target directory>   # optional
export CARGO_INCREMENTAL=0
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"

pnpm install                                         # after `pnpm install` in ../rollup-kit
pnpm run build:program                               # depthmark.so and the consumer test program

cargo test -p indexmath                              # 31
cargo test -p depthmark --features runtime-tests     # 84, needs both .so files
cargo test -p depthmarkd                             # 41
pnpm test && pnpm typecheck                          # 35

pnpm run snapshot                                    # one pass of the method on the sample sector
cargo run -p depthmarkd -- audit --rule services/depthmarkd/fixtures/rule.sample.json \
    --fixtures services/depthmarkd/fixtures --quotes services/depthmarkd/fixtures/jupiter-quotes.sample.json

pnpm run build:client && node scripts/init.mjs && node scripts/devnet-e2e.mjs   # dry runs
bash scripts/secret-scan.sh
```

`rollup-kit` must sit next to this repository (`../rollup-kit`): the crates depend on it by path and the client on its built `dist/`. After changing a layout, an error or an instruction: `pnpm run generate:fixtures`. To run the two delegation tests against the real program, put its binary at `target/deploy/dlp.so` (see rollup-kit's README). Without `--fixtures`, `snapshot` reads the live API and needs `COINGECKO_API_KEY`; `depthmarkd run` is the service and needs everything in `.env.example`.

Built and tested with cargo-build-sbf 4.5.0, platform-tools v1.57, host rustc 1.100.0 and LiteSVM 0.16.0 (`toolchain/runtime.env`). Equinox pins cargo-build-sbf 4.1.0 and platform-tools v1.54; those were not tried here.

`scripts/mutants.py` edits source files in place and rebuilds for each mutant; run it in a copy of the repository (about 25 minutes for all 166).

## How CoinGecko API is used

CoinGecko is the only market data source. `depthmarkd` reads it through `feed-kit`'s client: the key in a header, a per-minute and monthly call budget, retries with backoff. The service refuses to start on a polling plan its budget cannot carry.

| Endpoint | What for |
| --- | --- |
| `coins/markets?category=` | the coins of a sector, with market cap and FDV: the universe and the cap-weighted twin |
| `coins/list?include_platform=true` | coin id to Solana mint |
| `onchain/networks/solana/tokens/multi/{mints}` | price (posted to the board once a minute) and each token's top pools |
| `onchain/networks/solana/pools/multi/{pools}?include_composition=true` | each pool's quote side, age, volume and DEX |
| `onchain/networks/solana/pools/{pool}/trades` | the sells depth is measured from |
| `onchain/networks/solana/pools/{pool}/ohlcv/day` | closes for the 30-day backtest |

**Sellable value** is the core of the product and is built entirely from this data. Each sell in a pool's recent trades shows what the pool paid and how far the price fell; `dollars out / execution impact` is the quote reserve the pool behaves as if it had, and the median over the largest sells is its depth. A token's sellable value at 2% is that depth times `1 - sqrt(0.98)`, summed over its five deepest pools that are at least 72 hours old. Pool composition is only a sanity bound. `docs/architecture.md` has the derivation and why it replaced the composition formula.

CoinGecko's terms forbid keeping API data beyond a 24-hour cache, so:

* responses live in service memory only, never longer than 24 hours and never on disk;
* values derived from them (token prices, base prices, drifted weights, index levels) are written only to **ephemeral rollup accounts**, which are overwritten every tick and cannot be committed to Solana;
* the chart is a backtest recomputed from freshly fetched candles, and the daily note is kept for 24 hours;
* Solana holds only what Depthmark itself decided: the rule and the weights in basis points.

Every page, embed and API answer that shows data carries "Powered by CoinGecko". A public launch redistributes a derived index and needs an agreement with CoinGecko first.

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

* A creator publishes a rule with `CreateIndex`; a relay pays, and signs nothing but that. A reporter sets weights with `SetWeights`: both columns must sum to exactly 10,000, every sellable weight under the index's cap, at least 6 days apart unless flagged as an emergency.
* In the rollup the reporter posts token prices in batches of up to 40 (`PostPrices`); each is checked on its own against a move cap, a confidence cap and its timestamp, and a refused post is flagged while the rest land.
* **Levels are computed on chain**, by `UpdateLevel`, which anyone (in practice a Hydra crank) may call: `level = base_level * sum(weight_i * price_i / base_price_i)`, for both weightings. Reporter load therefore grows with tokens, not with indices. A stale price keeps contributing its last value and widens the confidence; more than 10% stale weight marks the level degraded, more than 30% halts it at its last value.
* `Roll` (daily) and `Reseed` (at a rebalance) move the base without moving the level: continuity is enforced by the program, to the atom.
* `crates/depthmark-reader` is what a consumer program imports: it checks the owner, the page, the index id, halted, age and confidence before returning a level. The web app's index page reads the same account straight from the rollup with the TypeScript client.

## Web app and Worker

`app/` is written to the App Router layout for vinext: `/` (sortable leaderboard), `/i/[slug]` (live level, two-line chart with the gap shaded, the worth-against-sellable panel, constituents, the note, the rule, an embed snippet), `/create` (rule form with a live preview, Privy sign-in, publish), `/embed/[id]` (markup only, no script), `/token/[mint]`, `/methodology`. `workers/` is a second Worker: the `CreateIndex` relay, a cached proxy to the service, and the daily note, written by a language model from the index's figures and rejected if it contains any number that is not among them.

Before the first build: `pnpm add next vinext @privy-io/react-auth @cloudflare/vite-plugin wrangler` (Equinox's versions), delete `app/types/privy-shim.d.ts`, and add a `vite.config.ts` like Equinox's. None of that was installed here, to leave the shared disk to the builds that could be verified.

## Layout

```
programs/depthmark/      src/{lib,state,error,registry,spec,board,level}.rs   tests/{runtime_*,abi_fixtures}.rs
programs/consumer/       the test program that reads a level through the reader
crates/depthmark-reader/ no_std: the level board layout and the consumer's read
crates/indexmath/        depth.rs (sellable value, audit), weights.rs, rules.rs
services/depthmarkd/     src/{main,chain,cg,source,snapshot,rebalance,reporter,history,http,run}.rs   fixtures/   deploy/
clients/depthmark/       src/{constants,pda,accounts,instructions,errors}.ts   test/   fixtures/depthmark.json
workers/                 src/{index,relay,auth,notes,guard}.ts   test/   migrations/0001_init.sql
app/                     page.tsx  i/[slug]  create  embed/[id]  token/[mint]  methodology  lib/  components/
scripts/                 deploy.mjs  init.mjs  devnet-e2e.mjs  mutants.py  secret-scan.sh
docs/architecture.md     toolchain/runtime.env   .github/workflows/ci.yml   .env.example
```

## Where this differs from the design

* **Depth is measured from trades**, not computed from composition with a clamped correction (`kappa`). The original formula failed its accuracy gate. Impact means the fall of spot everywhere.
* **25 constituents, not 30**: `SetWeights` carries every mint and both weights in one transaction and a 26th does not fit a packet. `IndexSpec` is 1,560 bytes and `IndexState` 1,448.
* `cap_bps * min_n >= 10,000` (the design said `top_n`): every size the index may have must be able to reach 100% under the cap.
* A board slot counts the index states that hold it and cannot be reused while one does; `SetToken` with the zero mint retires a slot at its last price.
* `Reseed` takes the maximum price age per index, and refuses a resume level for a state that already holds weights, so a reporter cannot restate a live index.
* `ScheduleCrank` schedules one crank a call (kind and nonce), not both at once.
* Liquidity added in the last 72 hours is not subtracted: no CoinGecko endpoint lists liquidity events. Seasoning rests on pool age.
* **Notes use Cloudflare Workers AI, not the Claude API** (there is no Anthropic key), behind a one-function interface, and are kept in KV for 24 hours and rewritten daily rather than stored in D1 for good: a note is full of figures derived from CoinGecko data. D1 holds only what the relay paid for.
* The history endpoint is a backtest of the current weights, not past levels: those may not be stored.
* Depth is refreshed every two hours, not every ten minutes: a pass costs up to a hundred trade calls. The price cross-check compares the feed with the deepest pool's price from the last depth pass while that is under ten minutes old.
* A rule's `megafilter` and `checks` are stored and parsed but not applied yet; the snapshot says so in its notes.
* The preview needs a signed-in user, because each one costs CoinGecko calls.
* The embed is a route handler rather than a page, so that no script at all is sent.
