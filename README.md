# Depthmark · Long Tail Analytics, Data & Media

**How much of a $100,000 sector basket could you sell before a pool moves 2%?** Depthmark builds two portfolios from the same Solana tokens. One weights tokens by market cap. The other weights them by modeled exit liquidity. A thin constituent can constrain the whole portfolio even when the sector looks deep.

[Explore the sectors](https://depthmark.ansht.in) · [Test a basket](https://depthmark.ansht.in/i/1) · [Read the method](https://depthmark.ansht.in/methodology) · [Cloudflare build](deploy/cloudflare/README.md)

## Try a venue outage

1. Pick a sector on the animated surface. Compare the charts and weight changes. Both charts apply current weights to past closes. They cannot show what a historical investor would have earned with different weights.
2. Enter a dollar amount in **Can the whole basket exit?** Each token can cover at most its own share. The two meters show how much can be covered if partial exits are allowed. **First limit** names the token that would run out first if you kept the portfolio in exact proportions.
3. Select **Test worst single outage**. Depthmark removes each exchange in turn and shows which would add the largest shortfall for the liquidity-weighted portfolio. If none adds a shortfall, try a larger amount. Remove multiple venues manually, then follow the limiting token to inspect individual pools.
4. Adjust the weighting rule, pin the result and compare turnover before sharing a script-free chart.

The read-only site measures meme coins, Solana DeFi and xStocks from live CoinGecko and GeckoTerminal data. Rust compiled to WebAssembly applies the selection rules. The site uses constant-product reserve estimates. Concentrated liquidity, fees, routing, other orders and private liquidity can change actual proceeds. These numbers are estimates, never executable quotes.

The separate program and service support publishing an index from a rule. Solana holds the rule and the weights Depthmark chose. Prices and levels live in a MagicBlock ephemeral rollup, where the level is computed on chain from a token price board and can be read by other rollup programs through a small reader crate.

Built for the Analytics, Data & Media track.

To exercise publishing with live CoinGecko measurements, follow the [signed browser rehearsal](docs/runbook.md#publish-from-chrome-on-an-isolated-rollup). It uses local Solana, MagicBlock, Hydra, Wrangler and D1. The disposable identity is confined to a temporary build. The normal login is email through Privy and the creator signs with the linked embedded Solana wallet.

The interactive 3D surface highlights up to three active sectors with the lowest sellable shares. Select a marker to compare its cash estimate, market cap and backtest. The percentages come from each snapshot. The moving waves illustrate the comparison, and the chart below applies today’s weights to historical daily closes. The controls work by keyboard, and motion pauses when the surface is offscreen or the tab is hidden. Reduced motion starts the scene paused.

## Screenshots

The local Rust demo generates synthetic snapshots for reproducible screenshots. The deployed reader requires fresh market data and has no sample fallback.

| Live interface with sample sectors | Basket coverage at both weights |
| --- | --- |
| ![Sector comparison and animated surface](docs/screenshots/leaderboard.png) | ![Both basket exit estimates](docs/screenshots/index-page.png) |
| ![Combined venue outages](docs/screenshots/venues.png) | ![Rule comparison and turnover](docs/screenshots/comparison.png) |

## Try the demo

After the dependency installs in [Setup](#setup), run `pnpm demo:api` and `pnpm demo:web` in separate terminals. Open [the leaderboard](http://127.0.0.1:3100). Search for a sector or sort by sellable share, gap against market cap, level, seven-day return, name or token count. Use the 7D, 14D or 30D window and inspect a close with the pointer, touch or arrow keys. The demo uses local fixtures, disables Privy and cannot sign transactions.

| Invented sector | Constituents | Sellable share at 2% impact |
| --- | ---: | ---: |
| [AI agents](http://127.0.0.1:3100/i/1) | 7 | 0.010% |
| [Cloud compute](http://127.0.0.1:3100/i/2) | 6 | 0.016% |
| [Data networks](http://127.0.0.1:3100/i/3) | 5 | 0.017% |

The Rust service computes all three from the same selection rule, pool measurements and daily price history. Shared tokens use the same mint and prices across sectors. In **Create index**, pin AI agents, then change **Sample sector** to Cloud compute to compare the additions, removals and allocation changes while holding the other settings fixed.

1. On the AI agents index, open **What if a trading venue goes offline?** and remove Raydium. The sample sector loses 53.01% of its measured liquidity. Select **Reset venues** to restore the original measurement.
2. Select AAA in the constituents table. Uncheck its two pools separately and together to see how each contributes to its exit ratio.
3. Select **Adjust this rule** on the index page or open the [rule editor](http://127.0.0.1:3100/create). Pin the seven-token preview and lower the maximum to five. FFF and III leave the sector and 17.91% of the sellable portfolio changes hands. Open **Rule JSON** to copy the rule or open it in another tab. Draft links contain only the rule, never the underlying prices.
4. Select **Embed this chart** on the index page to copy the script-free embed code.

## What is verified and what is not

On 13 December 2026, [Depthmark deployed on devnet](https://explorer.solana.com/tx/35d3XqbHNESBouY8QXAAbRshRkkJdtHMh8je69qthY1m3iqS2LZFkQ32WxX83fhwqHCWhAUyY52HSa4aFrHF7Ecq?cluster=devnet) after 91 deployment-specific checks. The downloaded binary matched the local build. On MagicBlock devnet-as the lifecycle passed 17 checks with five controlled prices. The script [created the index](https://explorer.solana.com/tx/5qitEgsbm4X2K8Upr5HMawtsmpVCh6hJC8vAzfn1irYzgRLrbHFzA1S5ZUy27JUw6LrvVUpXhe1V329ywJSyQpeQ?cluster=devnet), read the ephemeral level, [rebalanced it](https://explorer.solana.com/tx/5qRHt1p1emtsFGUV4UUiRYWZwba2x5RWZf8xM9zgNyNmu8fp4d6jmjv6JVkcgY5HwrHmi4tUZnQsbPAxRdtbTX8r?cluster=devnet), retired it and [closed it](https://explorer.solana.com/tx/4QJPjf1uQ3qYsFQYwpNLEjfcdoHgGLzjt56yyF1CJEWN27p7ykSFCo6NfNJfYqmNk2mB8RpyDoGcPKNDnK6UcCUT?cluster=devnet). It verified that the level page never existed on Solana. The public site remains read-only and uses live market data.

The following results come from local runs on 10–12 Dec 2026. The live data checks read public pool accounts and market APIs. Those local runs submitted no devnet or mainnet transactions. The local rollup uses `rollup-kit/scripts/local-rollup.sh`, a Solana test validator with MagicBlock's programs, `@magicblock-labs/ephemeral-validator` 2.0.3 and, for the crank tests, Hydra's runner.

| Claim | How it was checked |
| --- | --- |
| The program builds for SBF and every instruction runs, refusals included, against the real delegation program | `REQUIRE_REAL_DLP=1 cargo test -p depthmark --features runtime-tests`: 92 tests on 12 Dec against the built `.so` in LiteSVM (88 before the nonces, 90 before the round 5 review). On 11 Dec the delegation program was the copy shipped in `@magicblock-labs/ephemeral-validator` 2.0.3 (the one the local rollup runs; on 10 Dec also a July 2026 build from `target/deploy/dlp.so`) |
| Only the program's upgrade authority can `InitRegistry`, so nobody can initialise a fresh deploy first | `runtime_spec`: the wrong ProgramData account (`InvalidAccount`), the authority not signing (`MissingRequiredSignature`), another key and a program whose upgrades are disabled (`Unauthorized`); on the local rollup an outsider's `InitRegistry` is refused and creates nothing |
| **Nobody can block a page, a state or a crank by funding its address first** (rollup-kit's "Addresses nobody can block") | Until `acfb2a0` every rollup-only account and both cranks sat at an address anyone could work out, and a LiteSVM test showed each refused for good once a stranger funded it (`AddressTaken`, 0x6b0a). Now each is made at a nonce the reporter picks and its parent keeps ([`docs/architecture.md`](docs/architecture.md)). `runtime_rollup`: the old addresses funded block nothing; the address of the very nonce sent, funded, is refused with `AddressTaken` and nothing is made, and the next nonce works. `runtime_level`, `runtime_reader`: a page, level page or state at a nonce its parent does not keep is refused by every instruction and by the reader; a live page cannot be replaced. On the local rollup, `local-e2e.mjs --squat` (11 Dec, late, with Hydra's runner): a stranger funded the seven old addresses (the rollup showed its lamports at each) and, before each page, the state and the first crank were made, the address of the nonce about to be sent: each of those five was refused with `AddressTaken` and made at the next nonce, nothing was ever made at an old address, and every other check passed, 78 of 78 |
| A level is the buy-and-hold portfolio of its weights, continuous across rolls and rebalances | `runtime_property`: four seeded walks of 350 steps over two indices sharing a board; `runtime_hostile`: four seeded walks of 400 steps in which an outsider calls `UpdateLevel` and `Roll` with any pages at any moment and tries every privileged instruction, and the reporter tries what its bounds forbid |
| The largest index (25 constituents on 4 pages) fits a crank's compute limit | `runtime_cu` |
| **One index's whole life on the local rollup**: only the upgrade authority initialises, delegated payer and its top-up, every rollup-only account and its rent, each at a nonce its parent keeps, prices, levels to the atom, a rebalance onto another board page, the cranks from creation to cancellation, retirement and close | `local-rollup.sh "$ID=target/e2e/r5/depthmark.so@target/e2e/r5-authority.json" -- node scripts/local-e2e.mjs --program "$ID" --authority target/e2e/r5-authority.json --send`: 52 of 52 checks on 11 Dec, late, at `0c128ec` (the nonces; 47 of 47 at `1eb0e8c` before them). With Hydra's crank runner (`LOCAL_ROLLUP_CRANKER=1`, `--require-crank`): 55 of 55, the crank running `UpdateLevel` by itself once every 20 slots. With the runner and `--squat`: 78 of 78 (the row above). Numbers in "What the local rollup measured" below |
| The Hydra crank is created with the bytes the official crate writes, its seed ending with a nonce the state keeps, its first run one interval after the current slot and the payer as its authority, and `CancelCrank` has the program sign Hydra's Cancel as the payer | `runtime_rollup`, against a recorder at Hydra's address; both through rollup-kit's `crank::schedule_at` and `crank::cancel` |
| The checks are tested, not just present | `scripts/mutants.py`: round 1 ran all 166 one-line mutations of the program and the reader and closed the 5 survivors. After the local rollup runs ScheduleCrank changed again and CancelCrank was added: their 22 mutants (numbers 134 to 155 then) were run and all were caught. At the nonces (11 Dec, late) the 29 mutants of the code that changed or is new (numbers 63 to 71, 87, 102, 111, 136 to 141, 147 to 151, 154, 158, 161 to 163 and 165 of 174): 28 caught at once; the survivor, a page loaded for writing without being writable, showed that two tests had been probing the payer since the payer took the page's place in the account list, and once they probed the page (`54b3bd2`) it was caught too. One-line mutation passes over the depth code: 7 of version 3 (`cargo test -p indexmath`), 15 of the tick walk and 25 of the bin walk (11 Dec; the 4 that first survived were closed with a test each) |
| The depth method, capped weights and the rule language | `cargo test -p indexmath`: 35 tests, including simulated trade tapes with a 0.25% fee on which the regression recovers the depth within 10% |
| Concentrated pools valued from their liquidity on chain: Orca Whirlpools, Raydium CLMM and Meteora DLMM | `cargo test -p depthmarkd onchain`: 14 tests, the walks against hand calculations, the decoders on fixtures in the real layouts with invented values, the real tick- and bin-array addresses, an RPC answering fewer accounts than asked refused rather than panicking; `-- --ignored the_sol_usdc`: the SOL/USDC pools of all three programs read from mainnet through the public RPC, decoded and walked |
| Live market data | The four `depthmarkd live` tests passed on 12 Dec. They cover CoinGecko coins, categories, DEX ids, markets, token and pool batches, trades, candles and one Jupiter quote. The tests retain no responses. |
| Comparing depth with Jupiter | The Rust service was tested against read-only aggregator quotes. Several tokens were outside the factor-of-two target. [Reproduction instructions and model limits](docs/depth-audit.md). |
| The service and recovery | 84 offline tests passed on 12 Dec. They cover the read API, preview authentication and activation, delegated payer funding, crank replacement and reseeding at the last fresh levels after a full wipe. The recovery test decodes signed transactions sent to a mock RPC. LiteSVM separately checks page replacement and refusals. |
| `/healthz` does not flap | It did: feed-kit's route answered 503 after 30 s without a landed post while the service posts once a minute, so a healthy reporter read as down for half of every minute. The service served its own copy (round 4); feed-kit's router now takes the silence (rollup-kit round 5), and the service builds it with the price age the indices accept (two intervals) and nests its API under it, its copy deleted: `run::tests::health_holds_between_two_price_ticks` failed on the old wiring and passes on this one |
| The relay, note guard, Privy token checks, rule form, embed and attribution | `pnpm typecheck` and 58 tests passed on 12 Dec. Disposable keys sign and co-sign the exact previewed rule. A mock RPC confirms the signature after an ambiguous relay response. Worker tests include concurrent submissions and 50 structured notes with a mocked provider. |
| Production web build and browser flow | Next 16.3.5 on Node, `scripts/smoke-app.mjs --demo`, 38 checks on 12 Dec. Playwright covered all three sectors, search and sorting, chart navigation, venue and pool scenarios, draft links, pinned comparisons, invalid previews, embeds and layouts from 320 to 1336 px. |
| No secret in the built app | `bash scripts/check-bundle.sh` (see "Verification" below) |
| The other scripts build their instructions | dry runs of `init.mjs` (local and rollup mode, with the payer's top-up) and `devnet-e2e.mjs`; both were subsequently exercised on devnet |

Not verified:

* **Public validator behavior.** A full-day crank, recovery after a hosted restart and behavior on a private TEE remain unverified.
* **`Roll` run by its crank.** A Roll crank is created and cancelled on the local rollup, but its first run is a day and an hour of slots after it is made (`Roll` refuses less than a day), longer than any local run. `Roll` itself runs in LiteSVM.
* **A real rollup restart.** Both full reset cases now have local tests. A retained payer can replace a missing page only with proof at the previous address. The service refuses partial loss with surviving state references. Actual MagicBlock restart behavior remains unobserved.
* **Depth accuracy.** The deployed constant-product reader and the native on-chain tick reader are different estimators. Neither can observe all private liquidity. Repeat the [audit](docs/depth-audit.md) before using either estimate for a decision.
* **The publication Worker in production.** Public publishing needs a funded relayer, an initialized registry and production D1. The signed rehearsal uses a local Worker and local D1. The note providers still need live checks.
* **Privy sign-in.** Chrome loaded the real application configuration and email form. The signing rehearsal uses a separate test identity. Email verification and production wallet creation still need a human login.
* **The vinext (Workers) build of the app.** The app was built and served with Next on Node only.
* **Public service operation.** The rehearsal starts the actual daemon on isolated validators. Continuous operation against public validators, a full day of cranks and a public rollup restart remain unverified.
* A deployable program id: the program builds with a placeholder address nobody holds a key for. Hosted CI is separate from the local results listed here.

### What the local rollup measured

10 and 11 Dec 2026, local (see above), not devnet. From `scripts/local-e2e.mjs` and one exploratory run of the same calls on 10 Dec; on 11 Dec two runs at `1eb0e8c` (rollup-kit's crank start slot and cancel, `InitRegistry` by the upgrade authority, `@solana/kit` 8.6.0) and, late, three at `0c128ec` (every rollup-only account and crank at a nonce, on rollup-kit `6885d94`).

| 11 Dec, late (nonces) | Measured |
| --- | --- |
| Where each account was made | at the nonce its transaction sent, which its parent then held: the payer for token pages 0 and 1 and level page 0, the index's level slot for its state, the state for each crank. The script found every one through its parent |
| A stranger first (`--squat`) | 1,000,000 lamports on Solana at each of the seven old addresses (token pages 0 and 1, level page 0, the state of index 1, the cranks at nonces 1 and 2): the rollup showed a system account with those lamports and no data at each, and nothing was ever made there. Funded at the address of the nonce about to be sent, token pages 0 and 1, level page 0, the state and the first crank were each refused with `AddressTaken` (custom 27402) and made at the next nonce |
| Ephemeral rent | the state 48,768 lamports (1,464 bytes), a crank over one page 12,224 (322 bytes: its `UpdateLevel` carries the payer), each back exactly at `CloseState` and `CancelCrank`; the pages unchanged, 606,976 the pair |
| A crank at a nonce | with Hydra's runner, made in slot 187 and triggered in slots 207, 227, 247 and 267 (4 runs, 4 due); its replacement, made in slot 368, first ran in slot 388 |
| The payer's top-up | 404, 408 and 405 ms to confirm on Solana; 813, 621 and 614 ms from send to the payer in the rollup |
| Slot time | 50.00, 49.92 and 50.01 ms over the runs |
| What the launcher left running | nothing, all three runs |

| 11 Dec | Measured |
| --- | --- |
| A crank with rollup-kit's start slot | made in slot 178, Hydra's runner triggered it in slots 198, 218, 238 and 258 (its log), every 20 slots from one interval on, and the check found 4 runs with 4 due. Its replacement, made in slot 359, first ran in slot 379. Without the runner, made in slot 165, first due at 185 |
| Cancelling through rollup-kit's `crank::cancel` | the replaced crank's rent back with the payer, exactly 11,168 lamports, and both cranks of the retired index 22,336; the runner held back no crank (`/healthz parked_now` 0) |
| An outsider's `InitRegistry` | refused with rollup-kit's `Unauthorized` (0x6b04), nothing created |
| The payer's top-up | 406 to 408 ms to confirm on Solana and 202 to 203 ms more to reach the payer: 614 to 620 ms from send |
| Slot time | 50.01 and 49.97 ms over the runs (Hydra's runner estimated 33 ms from its first slots) |
| What the launcher left running | nothing, both runs ("nothing left running") |

| 10 Dec | Measured |
| --- | --- |
| Ephemeral rent, paid by the payer, `(len + 60) * 32` to the lamport | token board page 309,632; level board page 297,344 (606,976 the pair); index state 48,256; a crank over one board page 11,168 (289 bytes; over four pages it would be 388 bytes and 14,336, computed). Cancelling a crank or closing a state returned exactly its rent |
| Fees | Solana 5,000 lamports a signature; every rollup transaction the script sent, 0 |
| Commits | none: the payer is still delegated at the end and nothing derived from prices exists on Solana |
| The payer's top-up | 406 ms to confirm on Solana and 403 ms more to reach the payer in the rollup: 816 ms from send. The service looks at the payer every 60 s, so it does not send a second top-up before the first lands |
| The IndexSpec inside the rollup | read in the rollup at once (2 to 5 ms after asking); new weights and the retirement visible there within 2 ms of confirming on Solana, and used by `Reseed`, `UpdateLevel` and `ScheduleCrank` in the rollup |
| Latency | rollup transactions 1 to 3 ms from send to confirmed (up to 87 ms when they create ephemeral accounts); Solana 200 to 410 ms |
| Slot time | 49.93 to 50.02 ms averaged over a run, four runs (configured 50 ms; Hydra's runner estimated 37 to 45 ms from its first slots) |
| A crank as first built | Hydra starts a crank at its start slot and moves it on by its interval after each run that succeeds; the kit's helper sends start slot 0, so a 20-slot crank made at slot 177 ran at slots 177, 178, ... 186, then 200. **Fixed**: the first run is one interval after the slot the crank is made in (made in slot 161, ran at 181, 201, 221, 241) |
| A crank whose index moved to another board page | stays due and fails (`MissingPage`) at every attempt; Hydra's runner parked it after 10 failures in a row, about 13 s, and its rent stayed locked. A crank of a retired index fails the same way (`IndexNotActive`). A crank whose pages did not change sends an `UpdateLevel` that still succeeds, so it would run beside its replacement. The reporter, then the cranks' authority, could not cancel one: Hydra refunds a cancelled crank's rent to its authority, here the reporter's own wallet, and the rollup refused the transaction (`InvalidAccountForFee`) whether the crank's lamports went to the reporter or to the payer. **Fixed**: the payer is each crank's authority and `CancelCrank` ends one, the rent back with the payer; the service cancels a crank once a reseed replaces it or its index stops being active |
| `Roll`'s crank period | 86,400 s of 50 ms slots (1,728,000) lands up to two minutes either side of a day at the measured slot times. When early, `Roll` refuses (less than a day) and the runner parks the crank after 10 failures in about 13 s, so it does not roll again until a reseed schedules a new one. **Fixed** in the service: a day and an hour (1,800,000 slots) |

## Setup

Clone into sibling directories. The [environment example](.env.example) lists optional settings for connected services.

```sh
git clone https://github.com/Ansh-699/longtail-rollup-kit.git rollup-kit
git -C rollup-kit checkout 393ccc8f37169e34152902b6f7e5bac47e758cb0
git clone https://github.com/Ansh-699/longtail-depthmark.git depthmark
cd depthmark
```

From a clean clone. Prerequisites: Rust (stable, with rustfmt and clippy), an Agave release that provides `cargo-build-sbf` (`toolchain/runtime.env` has the pins and what was used), Node 24 and pnpm 10.

```sh
# rollup-kit must sit next to this repository: the crates depend on it by
# path and the client on its built dist/.
ls ..            # rollup-kit  depthmark
(cd ../rollup-kit && pnpm install)        # builds rollup-kit-web's dist/

export CARGO_INCREMENTAL=0
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"
pnpm install
pnpm run build:program                    # depthmark.so and the consumer test program

# The real delegation program for the rollup tests (or put it at target/deploy/dlp.so)
npm i -g @magicblock-labs/ephemeral-validator@2.0.3

cargo test -p indexmath                                       # 35
REQUIRE_REAL_DLP=1 cargo test -p depthmark --features runtime-tests   # 92
cargo test -p depthmarkd                                      # 84 (6 live tests ignored)
pnpm test && pnpm typecheck                                   # 58

# The method on the sample sector, and its audit against sample quotes
pnpm run snapshot
cargo run -p depthmarkd -- audit --rule services/depthmarkd/fixtures/rule.sample.json \
    --fixtures services/depthmarkd/fixtures --quotes services/depthmarkd/fixtures/jupiter-quotes.sample.json --control

# The web app on sample data
cargo run -p depthmarkd -- demo &                             # 127.0.0.1:8788/api
NEXT_PUBLIC_DEMO=1 NEXT_PUBLIC_API_URL=http://127.0.0.1:8788 pnpm build:app
pnpm start:app -p 3100 -H 127.0.0.1 &
node scripts/smoke-app.mjs --demo --app http://127.0.0.1:3100 --api http://127.0.0.1:8788
pnpm test:browser                       # Playwright with Chrome, fixture mode only
# DEPTHMARK_SCREENSHOTS=1 pnpm test:browser   # refresh the nine sample images
bash scripts/check-bundle.sh

# The scripts, as dry runs
pnpm run build:client && node scripts/init.mjs && node scripts/devnet-e2e.mjs && node scripts/local-e2e.mjs
bash scripts/secret-scan.sh

# One index's whole life on MagicBlock's own validators, on this machine
# (one local rollup at a time; the launcher waits for the lock in arrival
# order, wants 8.1 GB + 0.17 GB a minute + 0.3 GB free and stops at 0.3 GB:
# exit 73 or 74 means disk, 75 that it gave up waiting, 70 that a validator
# did not come up; a run is under 2 minutes). The throwaway program key
# and the upgrade authority (InitRegistry takes only that key) stay in the
# ignored target/; target/deploy keeps the placeholder build the tests use.
mkdir -p target/e2e
solana-keygen new --no-bip39-passphrase --silent -o target/e2e/depthmark-keypair.json
solana-keygen new --no-bip39-passphrase --silent -o target/e2e/authority.json
ID=$(solana-keygen pubkey target/e2e/depthmark-keypair.json)
DEPTHMARK_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/depthmark/Cargo.toml --features bpf-entrypoint --sbf-out-dir target/e2e
../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/depthmark.so@target/e2e/authority.json" -- \
    node scripts/local-e2e.mjs --program "$ID" --authority target/e2e/authority.json --send
LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/depthmark.so@target/e2e/authority.json" -- \
    node scripts/local-e2e.mjs --program "$ID" --authority target/e2e/authority.json --send --require-crank
# The same with a stranger who funds the old fixed addresses, and the
# address of each first nonce, before the accounts are made
LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/depthmark.so@target/e2e/authority.json" -- \
    node scripts/local-e2e.mjs --program "$ID" --authority target/e2e/authority.json --send --require-crank --squat
```

With a CoinGecko key (`COINGECKO_API_KEY`, `COINGECKO_PLAN=pro`; never committed): `cargo test -p depthmarkd live -- --ignored --test-threads=1` checks the response shapes, and the live audit is

```sh
depthmarkd audit --rule docs/audit-rules/solana-meme-coins.json --rule docs/audit-rules/ai-agents.json \
    --rule docs/audit-rules/xstocks-ecosystem.json --jupiter --universe 15 --control
```

which spends about 160 CoinGecko calls (`CG_MONTHLY_BUDGET` caps a run). `depthmarkd run` is the service and needs everything in `.env.example`; `docs/runbook.md` says how to deploy and operate it.

After changing a layout, an error or an instruction: `pnpm run generate:fixtures`. `scripts/mutants.py` edits source files in place and rebuilds for each mutant: run it in a clean working tree (`python3 scripts/mutants.py <numbers>` for some).

## How CoinGecko API is used

CoinGecko is the only market data source. `depthmarkd` reads it through rollup-kit's `feed-kit` client (the key in a header, a per-minute and monthly call budget, retries with backoff, a `User-Agent`) and decodes the documents with feed-kit's decoders, whose field names its live tests check. The service refuses to start on a polling plan its budget cannot carry.

| Endpoint | What for |
| --- | --- |
| `coins/markets?category=` | the coins of a sector, with market cap and FDV: the universe and the cap-weighted twin |
| `coins/list?include_platform=true` | coin id to Solana mint |
| `onchain/networks/solana/tokens/multi/{mints}` | price (posted to the board once a minute), decimals, market cap and FDV |
| `onchain/networks/solana/tokens/{mint}/pools` | the pools each token trades in |
| `onchain/networks/solana/pools/multi/{pools}?include_composition=true` | each pool's quote side, age, volume and DEX |
| `onchain/networks/solana/pools/{pool}/trades` | the tape a concentrated pool's depth is measured from, where its liquidity cannot be read from chain |
| `onchain/networks/solana/pools/{pool}/ohlcv/day` | closes for the 30-day backtest |

**Sellable value** is the core of the product. CoinGecko says which pools a token trades in, how deep and old they are and what each token is worth; a constant-product pool is worth its quote side times `1 - sqrt(0.98)`, which is exact for `x * y = k`. A concentrated pool of Orca, Raydium CLMM or Meteora DLMM is read from Solana itself (its account and its tick or bin arrays, through a mainnet RPC, reads only) and walked from the current price to a 2% fall: what its liquidity pays out is its depth. Any other concentrated pool is measured from its last 300 trades: every change between two consecutive trade prices is fitted against the size of the two trades around it and the fee a change of side adds, and the fit gives the reserve the pool trades like. A token's sellable value at 2% is summed over its five deepest pools that are at least 72 hours old. `docs/architecture.md` has the derivation, and `docs/depth-audit.md` the checks against Jupiter and why each version replaced the one before.

CoinGecko's terms forbid keeping API data beyond a 24-hour cache, so:

* responses live in service memory only, never longer than 24 hours and never on disk; fixtures in this repository keep the real shapes with invented values;
* values derived from them (token prices, base prices, drifted weights, index levels) are written only to **ephemeral rollup accounts**, which are overwritten every tick and cannot be committed to Solana;
* the chart recomputes a backtest from fresh candles. Notes expire before their source snapshot turns 24 hours old.
* Solana holds only what Depthmark itself decided: the rule and the weights in basis points.

Every page, card, chart and embed that shows this data says "Data by CoinGecko API" (linked to coingecko.com/en/api) and "On-chain data provided by GeckoTerminal" (linked to geckoterminal.com); a test fails when a data page lacks it (`app/lib/attribution.test.ts`), and the API's answers carry the same line. A public launch redistributes a derived index and needs an agreement with CoinGecko first.

## How Solana is used

One Pinocchio program (`programs/depthmark`), 17 instructions, built on rollup-kit.

| Account | Where | Holds |
| --- | --- | --- |
| `Registry` | Solana | roles, pause flags, the validator (all zeros = local mode) |
| `IndexSpec` | Solana | creator, name, the rule as canonical JSON, up to 25 constituents with both weights, epoch |
| `Payer` | delegated | sponsors the rollup-only accounts and the cranks; topped up from Solana; keeps the nonce of every page |
| `TokenBoard` pages | rollup only | 150 token price slots a page, at `["board", page, nonce]` |
| `IndexState` | rollup only | base levels, base prices, drifted weights, its cranks' nonces; at `["state", id, nonce]` |
| `LevelBoard` pages | rollup only | 128 published levels a page, each slot also keeping its index's state nonce; at `["levels", page, nonce]` |

* A creator publishes a rule with `CreateIndex`; a relay pays, and signs nothing but that (rollup-kit's `decodeRelayRequest` and `coSign`, plus Depthmark's own check of the instruction). A reporter sets weights with `SetWeights`: both columns must sum to exactly 10,000, every sellable weight under the index's cap, at least 6 days apart unless flagged as an emergency.
* The delegated payer is topped up in the rollup with MagicBlock's delegated lamports transfer: by `scripts/init.mjs` right after it is created, and by `depthmarkd` whenever its rollup balance falls under `PAYER_MIN_SOL`. Its balance is on the service's `/status`.
* In the rollup the reporter posts token prices in batches of up to 40 (`PostPrices`); each is checked on its own against a move cap, a confidence cap and its timestamp, and a refused post is flagged while the rest land.
* **Levels are computed on chain**, by `UpdateLevel`, which anyone (in practice a Hydra crank) may call: `level = base_level * sum(weight_i * price_i / base_price_i)`, for both weightings. Reporter load therefore grows with tokens, not with indices. A stale price keeps contributing its last value and widens the confidence; more than 10% stale weight marks the level degraded, more than 30% halts it at its last value.
* `Roll` (daily) and `Reseed` (at a rebalance) move the base without moving the level: continuity is enforced by the program, to the atom.
* `ScheduleCrank` has Hydra run `UpdateLevel` every 160 slots (about 8 s locally) and `Roll` every day and an hour, the first run one interval on, sponsored by the payer, which is also the crank's authority: `CancelCrank` ends a crank and returns its rent. The service cancels a crank once a reseed replaces it or its index stops being active; left alone it would keep running, or fail until the crank runner parks it, with its rent locked.
* Nobody can block what the rollup makes: every page, state and crank is made at a nonce the reporter picks at random for that transaction, which the transaction writes into the account's parent (the payer, the index's level slot, the state), and every reader finds the account through the parent. A stranger who funds an address on Solana before the rollup creates an account there could otherwise stop it for good. [`docs/architecture.md`](docs/architecture.md) has the table.
* `crates/depthmark-reader` is what a consumer program imports: it checks the owner, the page (at the nonce the payer keeps, so a consumer passes the payer too), the index id, halted, age and confidence before returning a level. The web app's index page reads the same account straight from the rollup with the TypeScript client.

## Built from 1 Dec 2026

Between 9 and 13 December we built the Pinocchio index, measurement engine, live reader, animated sector surface, rule comparisons, basket coverage and venue outage tests. This submission is a source snapshot. The common rollup client is a separate pinned dependency.

* 9 Dec: the depth maths, capped weights and the rule language; the program and its LiteSVM suites, the reader crate and a consumer program; the TypeScript client with Rust-written ABI fixtures; the service (snapshot, audit, reporter, rebalance, read API, loops); the Worker; the web app pages.
* 10 Dec, evening: the runs on the local rollup, and what they showed fixed: `ScheduleCrank`'s first run, `CancelCrank` with the payer as the cranks' authority, the service cancelling replaced cranks, `Roll`'s crank period.
* 10 Dec: the kit's round-2 additions adopted (decoders, relay helpers, crank scheduling); the payer top-up in the init script and the service; `scripts/local-e2e.mjs`; live shape tests; the live audit against Jupiter and depth method version 3; the web app installed, built and smoke-tested, with the attribution everywhere data is shown.
* 11 Dec: the kit's round-4 changes adopted (its crank start slot and cancel, refusals by error code, `InitRegistry` only by the upgrade authority, `@solana/kit` 8.6.0); `/healthz` no longer flaps; depth method version 4 (Orca, Raydium CLMM and Meteora DLMM pools read from chain) and the live audit re-run; the local rollup runs repeated at the new code.
* 11 Dec, late: the kit's round-5 changes adopted (feed-kit's status router with the service's own silence, a Jupiter client named as such); a LiteSVM test showed every rollup-only account and both cranks blockable by a stranger's lamports, and all of them moved to a nonce their parent keeps; the local rollup runs repeated, once with a stranger funding the old addresses.

* 12 Dec. Added page recovery with proof, eight-second reconciliation, authenticated preview reuse, a signing-free fixture demo, responsive charts and the optional Claude note writer. CI checks out rollup-kit at `8ee6af9`.

## Web app and Worker

`app/` is the App Router layout: `/` (sortable leaderboard), `/i/[slug]` (live level, two-line chart with the gap shaded, the worth-against-sellable panel, constituents, the note, the rule, an embed snippet), `/create` (rule form with a live preview, Privy sign-in, publish), `/embed/[id]` (a route handler: markup only, no script), `/token/[mint]`, `/methodology`. It builds with `next build --webpack`, which maps the client's `.js` imports to its `.ts` sources. `workers/` is a second Worker: the `CreateIndex` relay, a cached proxy to the service, and the daily note, written by a language model from the index's figures and rejected if it contains any number that is not among them.

## Verification

```sh
bash scripts/secret-scan.sh          # no keypair, key or .env file in tracked files or the tree
pnpm build:app && bash scripts/check-bundle.sh
```

`scripts/check-bundle.sh` greps the built app (`.next/static`, what browsers get, and `.next/server`) for the name of every secret (`COINGECKO_API_KEY`, `COINGECKO_PLAN`, `SERVICE_TOKEN`, `PRIVY_APP_SECRET`, `PRIVY_VERIFICATION_KEY`, `RELAYER_KEYPAIR_JSON`, `REPORTER_KEYPAIR_JSON`, `ANTHROPIC_API_KEY`, the `x-cg-*-api-key` headers) and for anything shaped like a key (a `CG-` key, an Anthropic key, a PEM private key, a 64-byte JSON array that is not all zeros), and exits 1 on any hit. On the 10 Dec build it found nothing; the only 64-byte array in the bundle is an all-zero constant of a library.

## Layout

```
programs/depthmark/      src/{lib,state,error,registry,spec,board,level}.rs   tests/{runtime_*,abi_fixtures}.rs
programs/consumer/       the test program that reads a level through the reader
crates/depthmark-reader/ no_std: the level board layout and the consumer's read
crates/indexmath/        depth.rs (sellable value, the tape regression, audit), weights.rs, rules.rs
services/depthmarkd/     src/{main,cg,chain,onchain,source,snapshot,jupiter,rebalance,reporter,history,http,run,live}.rs   fixtures/   deploy/
clients/depthmark/       src/{constants,pda,accounts,instructions,errors}.ts   test/   fixtures/depthmark.json
workers/                 src/{index,relay,auth,notes,guard}.ts   test/   migrations/0001_init.sql
app/                     page.tsx  i/[slug]  create  embed/[id]  token/[mint]  methodology  lib/  components/
scripts/                 deploy.mjs  init.mjs  local-e2e.mjs  devnet-e2e.mjs  smoke-app.mjs  check-bundle.sh  mutants.py  secret-scan.sh
docs/                    architecture.md  cost.md  depth-audit.md  runbook.md  audit-rules/  screenshots/
toolchain/runtime.env    .github/workflows/ci.yml   .env.example
```

## Where this differs from the design

* **Depth**: a constant-product pool is its quote side; an Orca, Raydium CLMM or Meteora DLMM pool is its liquidity read from chain and walked to the impact; any other pool is measured by a regression over its trade tape with a fee-bounce term. None uses composition with a clamped correction (`kappa`): version 1 (composition) and version 2 (round 1's median over sells) both failed their checks on live data, and against Jupiter the regression put 8 of 20 tokens within 2x where the walks put 16 (`docs/depth-audit.md`). Impact means the fall of spot everywhere, and fees are left out.
* **Pools come from each token's own pool list**, the eight largest by reserve; `tokens/multi` names only one top pool.
* **25 constituents, not 30**: `SetWeights` carries every mint and both weights in one transaction and a 26th does not fit a packet. `IndexSpec` is 1,560 bytes and `IndexState` 1,464.
* **Pages, states and cranks at nonces**, not at the design's fixed addresses, which anyone could block for good with about 0.001 SOL each. The payer keeps the pages' nonces, so it holds 32 token pages (4,800 tokens) and 64 level pages (index ids up to 8,191, not 8,388,607), and the reader takes the payer with the level page. **Open capacity limit.** Each id is allocated once. Permissionless creation can exhaust all 8,191 ids. The browser checks this limit and the registry pause before requesting a signature. Increasing or reclaiming on-chain capacity requires a program upgrade.
* `cap_bps * min_n >= 10,000` (the design said `top_n`): every size the index may have must be able to reach 100% under the cap.
* A board slot counts the index states that hold it and cannot be reused while one does; `SetToken` with the zero mint retires a slot at its last price.
* `Reseed` takes the maximum price age per index, and refuses a resume level for a state that already holds weights, so a reporter cannot restate a live index.
* `ScheduleCrank` schedules one crank a call (kind and nonce), for a set number of runs or forever, its first run one interval on (rollup-kit's `crank::schedule_at`). The payer is each crank's authority, and `CancelCrank` (not in the design) ends one through the kit's `crank::cancel`: in the rollup a wallet cannot.
* Liquidity added in the last 72 hours is not subtracted: no CoinGecko endpoint lists liquidity events. Seasoning rests on pool age.
* Notes use Workers AI by default. Set the Worker secret `ANTHROPIC_API_KEY` and optionally `ANTHROPIC_MODEL` to use Claude. Notes live only in KV, with expiry tied to the source facts. D1 stores relay reservations.
* The history endpoint is a backtest of the current weights, not past levels: those may not be stored.
* Depth is refreshed every two hours, not every ten minutes: a pass over a 60-coin universe is planned at 300 calls. The price cross-check compares the feed with the deepest pool's price from the last depth pass while that is under ten minutes old.
* The live preview and reporter reject rules requesting `megafilter` or `checks` because the service cannot yet verify those filters.
* Live previews require a signed-in user and a Worker service token. The default pro plan permits one new measurement an hour. Equivalent rules can reuse the same server-computed preview for ten minutes. An active preview can supply the first weights when the published rule and parameters match.

### Private CI

GitHub Actions checks out [rollup-kit](https://github.com/Ansh-699/rollup-kit) as a sibling directory at `be1a8d137b97467d72805eb9e292a1bfe6c7ac2d`. The repository secret `ROLLUP_KIT_SSH_KEY` holds a dedicated read-only key. To reproduce locally, clone the kit beside this project, check out the pinned revision and run `pnpm install --frozen-lockfile` in the kit first.
