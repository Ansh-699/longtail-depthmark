# Cost

What running Depthmark costs and where each number comes from. Three sources, named in each section:

* **Devnet**: read on 14 Dec 2026 from Solana devnet (`https://rpc.magicblock.app/devnet`), from the live service (`GET https://api.ansht.in/depthmark/status`) and from the live relay (`GET https://depthmark.ansht.in/api/relay`). Nothing here was measured on mainnet.
* **Local**: measured on 10 and 11 Dec 2026 by `scripts/local-e2e.mjs` on MagicBlock's own software run on one machine (`rollup-kit/scripts/local-rollup.sh`, configured at 50 ms a slot).
* **LiteSVM**: compute units from the program's test suite.

## Rent on Solana devnet

Rent is the cluster's to set. Ask it:

```sh
curl -s https://rpc.magicblock.app/devnet -H 'content-type: application/json' \
  -d '{"jsonrpc":"2.0","id":1,"method":"getMinimumBalanceForRentExemption","params":[1560]}'
```

On 14 Dec 2026 devnet answers 2,575 lamports for each byte of `size + 128`.

| Account | Bytes | Lamports on devnet | Paid by | Comes back |
| --- | ---: | ---: | --- | --- |
| `Registry` | 256 | 988,800 | admin | no |
| `Payer` (delegated at creation; keeps 32 token-page and 64 level-page nonces) | 784 | 2,348,400 | admin | no |
| `IndexSpec` | 1,560 | 4,346,600 | the admin for ids 2, 3 and 4; the relayer for a visitor's index | at `CloseIndex`, to whoever paid |

The registry and the three persistent IndexSpecs hold exactly these amounts (`getMultipleAccounts`, 14 Dec 2026, about 11:00 UTC). The local test validator charges 6,960 lamports a byte, which makes an IndexSpec 11,748,480 lamports. Earlier versions of these documents used that figure for devnet. It is wrong there.

## One sponsored publish on devnet

Fees are 5,000 lamports a signature on Solana and 0 in the rollup.

| Who | Pays | Lamports | Comes back |
| --- | --- | ---: | --- |
| Relayer | the IndexSpec's rent | 4,346,600 | yes, at `CloseIndex` |
| Relayer | two signatures of `CreateIndex` (its own and the creator's) | 10,000 | no |
| Reporter | `SetWeights`, the first weights | 5,000 | no |
| Reporter | `SetWeights` with no constituents, the suspension at the end of the time-to-live | 5,000 | no |
| Admin | `RetireIndex` and `CloseIndex` (`scripts/reclaim.mjs`) | 10,000 | no |
| Visitor | nothing | 0 | |

`GET /api/relay` reports `perPublishLamports` 4,356,600: the rent the cluster names plus the two signatures.

The four publishes of 14 Dec 2026 (index ids 5, 6, 7 and 8, see the README's journey record) show these amounts on chain. The relayer went from 100,000,000 lamports to 95,643,400, then to 91,286,800. Both closes returned 4,346,600 each, which left 99,980,000. Index 7 (12:11:00 UTC) took it to 95,623,400 and its close (12:22:31 UTC) back to 99,970,000, read from the two transactions and from `getBalance` at 16:52 UTC. Index 8 (20:24:47 UTC) took it to 95,613,400 and its close (20:31:31 UTC) back to 99,960,000, read from the two transactions and from `getBalance` at 22:33 UTC. Four publishes cost it 40,000 lamports. The reporter paid 5,000 for each `SetWeights`. All four indices were retired before their time-to-live, so none paid the suspension. One visitor index cost all keys together 25,000 lamports.

In the rollup the payer rents an index state and one crank while the index is served and gets both back when the service closes them. The payer's rollup balance was 201,558,448 lamports at 09:22 UTC and at 10:52 UTC on 14 Dec 2026. In between, three cranks ran every 8 seconds and the state and crank of index 6 were made and closed. What Hydra charges for a crank run over a longer period was not measured.

## The relayer per day

The limits are in `deploy/cloudflare/wrangler.json`: `RELAY_MAX_PER_DAY` 5, `RELAY_MAX_PER_WALLET` 2, `RELAY_MIN_LAMPORTS` 20,000,000.

| Per UTC day, at most | Lamports | SOL |
| --- | ---: | ---: |
| Fees, gone for good (5 publishes) | 50,000 | 0.00005 |
| Rent locked until the indices are closed (5 publishes) | 21,733,000 | 0.021733 |

* The relayer was funded with 0.1 SOL on 14 Dec 2026 and holds 99,960,000 lamports (14 Dec 2026, 22:33 UTC). With nothing reclaimed it can pay for 19 publishes before its balance is under the 20,000,000 floor: the 19th starts at 21,541,200. The relay then answers 503 "Sponsor wallet is empty today".
* The daily limit is seldom the binding one. The service serves at most 5 indices (`maxLive` on `/status`), 3 of them persistent, so 2 visitor indices at a time. `POST /v1/admit` refuses a third before the relayer pays. A place frees when a visitor index reaches its time-to-live (`VISITOR_TTL_S`, 48 hours by default) or is retired.
* The rent comes back only when someone runs `scripts/reclaim.mjs`. Nothing does that on a schedule.
* The per-wallet limit is not a spending bound. Wallets are free to make.

## CoinGecko calls on devnet

From `GET https://api.ansht.in/depthmark/status` on 14 Dec 2026, 10:52 UTC:

| Field | Value | Meaning |
| --- | ---: | --- |
| `budget.monthly` | 330,000 | the service's allowance for 30 days (`CG_MONTHLY_BUDGET`) |
| `budget.plannedPerMonth` | 270,000 | the most its own polling may spend. `Budget::plan` refuses to start on a plan above the allowance |
| `budget.perMinute` | 200 | calls a minute |
| `budget.usedThisMonth` | 399 | calls counted so far. The count is kept in memory and starts again when the service restarts |
| `preview.callsPerMonth` | 60,000 | what the plan leaves for previews: 330,000 less 270,000 |
| `preview.callsPerHour` | 300 | previews' hourly allowance. The floor of 300 applies, because 60,000 over 720 hours is 83 |
| `preview.usedThisMonth` | 58 | calls previews have made, counted the same way |

How the plan is built (`Config::polls` in `services/depthmarkd/src/run.rs`):

* **Prices.** One `tokens/multi` call for every 30 distinct mints of the served indices, every price tick. The plan assumes the worst case: 5 served indices of 25 tokens with none shared, which is 5 calls a tick. At one tick a minute that is 216,000 calls in 30 days.
* **Depth.** 300 calls for each persistent index, every depth pass: 900 a pass for three. A visitor's index is not measured again after its preview.
* 270,000 planned less 216,000 for prices leaves 54,000 for depth, which is 60 passes in 30 days: one every 12 hours (`DEPTH_EVERY_S=43200`). The VM's env file was not read for this document, so the depth interval is inferred. The price interval was measured: between 17:12:47 and 17:15:58 UTC on 14 Dec 2026 each of the 43 live board slots took 3 posts, and their publish times moved on by 180 seconds. With prices once a minute, 5 calls a tick and 900 calls a pass, only a depth interval of 43,200 to 43,932 seconds gives 270,000. A service built from commit `5cfdbec` or later reports the interval itself, as `depthEveryS` on `/status`.
* A preview is counted at 200 calls before it runs and at what it made afterwards. A preview's result is kept for 600 seconds and reused for the same rule. By 10:52 UTC the `depin` previews of the day's journey runs had made 58 calls in total.

The three persistent indices hold 44 constituents today (5, 19 and 20), 43 distinct tokens, so a price tick makes 2 calls, not the planned 5.

### One more visitor place

A visitor's index costs CoinGecko calls in two places, both in `Config::polls` and `admit.rs`.

* **Prices, planned.** The plan counts `MAX_LIVE_INDICES` indices of 25 tokens, 30 tokens a call: `ceil(MAX_LIVE_INDICES * 25 / 30)` calls a tick, 43,200 ticks in 30 days. Depth stays at 54,000, because a visitor's index is never measured again.
* **Its preview, not planned.** One measurement, counted at 200 calls before it runs and at what it made afterwards (the `depin` previews of 14 Dec made 58 calls in all). It comes out of the previews' allowance: 300 calls an hour, and in 30 days whatever the plan leaves.

| `MAX_LIVE_INDICES` | Visitor places | Price calls a tick | Prices in 30 days | Planned in all | Left for previews of 330,000 |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 5 (today) | 2 | 5 | 216,000 | 270,000 | 60,000 |
| 6 | 3 | 5 | 216,000 | 270,000 | 60,000 |
| 7 | 4 | 6 | 259,200 | 313,200 | 16,800 |
| 8 | 5 | 7 | 302,400 | 356,400 | none: the service refuses to start |

So a sixth index costs nothing in the plan, a seventh costs 43,200 calls in 30 days, and an eighth needs a larger `CG_MONTHLY_BUDGET` (at least 356,400) or rarer depth passes. What the indices really spend is less: a tick asks once for every 30 distinct tokens that served indices hold.

Three other limits move with the number of places. Each index needs a board slot for every token no other served index holds, up to 25: `freeBoardSlots` on `/status` was 107 on 14 Dec 2026, and the service makes no new token page for a visitor's index. Each publish locks 4,346,600 lamports of the relayer's until the index is closed. And `RELAY_MAX_PER_DAY` (5) caps the publishes of one UTC day. A shorter `VISITOR_TTL_S` frees places sooner without any of this: at 21,600 (6 hours) the two places turn over four times a day.

Earlier audit runs (11 Dec 2026, `depthmarkd audit ... --universe 15 --control`, `docs/depth-audit.md`): a pass over a 15-coin sector took 53 calls (meme coins), 33 (AI agents) and 75 (xStocks). Those passes also read the trades of every eligible pool for comparison.

## Pool accounts

A depth pass reads its concentrated pools from a mainnet RPC (`POOLS_RPC_URL`, else Solana's public endpoint): two batched `getMultipleAccounts` reads, the pools and then the tick or bin arrays their walks reach, 100 accounts a call. Reads only, no fee.

## In the rollup (local)

The payer rents every rollup-only account at `(len + 60) * 32` lamports; each was measured to the lamport on 10 Dec and on 11 Dec, and again at the nonces (`local-e2e.mjs`, 11 Dec, late: see the README for the runs).

| Account | Bytes | Lamports | Comes back |
| --- | ---: | ---: | --- |
| `TokenBoard` page (150 tokens) | 9,616 | 309,632 | no: pages stay |
| `LevelBoard` page (128 levels) | 9,232 | 297,344 | no |
| `IndexState` (with its cranks' nonces) | 1,464 | 48,768 (48,256 at 1,448 bytes before) | at `CloseState`, exactly |
| A Hydra crank of `UpdateLevel` over one board page | 322 | 12,224 (11,168 at 289 bytes before the scheduled instruction carried the payer) | at `CancelCrank`, exactly (over four pages it would be 421 bytes and 15,392, computed) |

* Fees: 5,000 lamports a signature on Solana; 0 for every rollup transaction the script sent.
* Commits: none. Depthmark never commits; its only delegated account is the payer, still delegated at the end of every run.
* The payer's top-up (MagicBlock's delegated lamports transfer): 406 to 408 ms to confirm on Solana and 0.2 to 0.4 s more to reach the payer in the rollup: 614 and 620 ms from send on 11 Dec, 816 to 821 ms on 10 Dec. The service looks at the payer once a minute and, with feed-kit's in-flight check, sends nothing more while one is on its way.
* A crank runs once an interval: one every 20 slots ran in 4 slots 20 apart, the first one interval after it was made (11 Dec). Cancelled after those 4 runs, it refunded its whole rent (11,168 lamports): the runs took nothing from it. At the nonces (11 Dec, late) the same: 4 runs in slots 207 to 267, then 12,224 lamports back, its whole rent. What the runner itself pays per run was not measured.
* A refused make costs the payer nothing: in the `--squat` run five creates were refused with `AddressTaken` before the one that landed, and the payer still paid exactly one rent for each account.

These local runs still scheduled a `Roll` crank. The service no longer does: it sends `Roll` itself once a state's base is 24 hours old, so an index has one crank.

## Compute units (LiteSVM)

`REQUIRE_REAL_DLP=1 cargo test -p depthmark --features runtime-tests --test runtime_cu -- --nocapture`, for the largest index the program takes (25 constituents on 4 board pages), local mode, 11 Dec 2026. Since the rollup-only accounts moved to nonces (`0c128ec`) the level instructions also load the payer, which keeps the pages' nonces: about 300 units more each.

| Instruction | Units, nonces | Before them |
| --- | ---: | ---: |
| `InitPage`, a token page | 8,172 | not measured |
| `InitPage`, a level page | 5,171 | not measured |
| `InitPage`, a state | 3,962 | not measured |
| `ScheduleCrank`, checks only (local mode) | 5,465 | not measured |
| `SetWeights` | 5,375 | 5,375 |
| `Reseed`, a new state | 29,403 | 29,088 |
| `UpdateLevel` (what the crank sends) | 21,166 | 20,849 |
| `Roll` | 71,787 | 71,453 |
| `Reseed`, a rebalance over 8 pages | 52,992 | 52,609 |

A crank's instruction runs with the default 200,000 units: `UpdateLevel` fits with room to spare. `InitPage` pays the bump search over a random nonce, about 1,500 units a try (rollup-kit's README); the three above are one draw each.
