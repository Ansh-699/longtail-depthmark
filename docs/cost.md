# Cost

What running Depthmark costs and where each number comes from. Nothing here was measured on devnet or mainnet. **Local** means measured by `scripts/local-e2e.mjs` on MagicBlock's own software run on this machine (`rollup-kit/scripts/local-rollup.sh`: a Solana test validator carrying MagicBlock's programs, the rollup from `@magicblock-labs/ephemeral-validator` 2.0.3 with 50 ms slots, and Hydra's crank runner when asked); devnet's fees, free allowances and timings may differ.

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

A crank's instruction runs with the default 200,000 units: `UpdateLevel` and `Roll` fit with room to spare. `InitPage` pays the bump search over a random nonce, about 1,500 units a try (rollup-kit's README); the three above are one draw each.

## Rent on Solana

`(size + 128) * 6,960` lamports.

| Account | Bytes | Lamports | Paid by | Comes back |
| --- | ---: | ---: | --- | --- |
| `Registry` | 256 | 2,672,640 | admin | no |
| `Payer` (delegated at creation; keeps 32 token-page and 64 level-page nonces) | 784 | 6,347,520 (1,002,240 at 16 bytes before the nonces) | admin | no |
| `IndexSpec` | 1,560 | 11,748,480 (the same measured, local) | the relayer, for the creator | at `CloseIndex`, to whoever paid: exactly, local |

## In the rollup (local)

The payer rents every rollup-only account at `(len + 60) * 32` lamports; each was measured to the lamport on 10 Dec and on 11 Dec, and again at the nonces (`local-e2e.mjs`, 11 Dec, late: see the README for the runs).

| Account | Bytes | Lamports | Comes back |
| --- | ---: | ---: | --- |
| `TokenBoard` page (150 tokens) | 9,616 | 309,632 | no: pages stay |
| `LevelBoard` page (128 levels) | 9,232 | 297,344 | no |
| `IndexState` (with its cranks' nonces) | 1,464 | 48,768 (48,256 at 1,448 bytes before) | at `CloseState`, exactly |
| A Hydra crank of `UpdateLevel` or `Roll` over one board page | 322 | 12,224 (11,168 at 289 bytes before the scheduled instruction carried the payer) | at `CancelCrank`, exactly (over four pages it would be 421 bytes and 15,392, computed) |

* Fees: 5,000 lamports a signature on Solana; 0 for every rollup transaction the script sent.
* Commits: none. Depthmark never commits; its only delegated account is the payer, still delegated at the end of every run.
* The payer's top-up (MagicBlock's delegated lamports transfer, 0.1 SOL by default): 406 to 408 ms to confirm on Solana and 0.2 to 0.4 s more to reach the payer in the rollup: 614 and 620 ms from send on 11 Dec, 816 to 821 ms on 10 Dec. The service looks at the payer once a minute and, with feed-kit's in-flight check, sends nothing more while one is on its way.
* A crank runs once an interval: one every 20 slots ran in 4 slots 20 apart, the first one interval after it was made (11 Dec). Cancelled after those 4 runs, it refunded its whole rent (11,168 lamports): the runs took nothing from it. At the nonces (11 Dec, late) the same: 4 runs in slots 207 to 267, then 12,224 lamports back, its whole rent. What the runner itself pays per run was not measured.
* A refused make costs the payer nothing: in the `--squat` run five creates were refused with `AddressTaken` before the one that landed, and the payer still paid exactly one rent for each account.

## CoinGecko calls

From the live audit of 11 Dec 2026 (`depthmarkd audit ... --universe 15 --control`, `docs/depth-audit.md`): a pass over a 15-coin sector took 53 calls (meme coins), 33 (AI agents) and 75 (xStocks). Those passes also read the trades of every eligible pool for comparison. Without `--control` a pool walked on chain needs no trades call, so the xStocks pass would take about 41 (75, less its 53 tapes, plus the 19 concentrated pools it could not walk; computed, not run).

The service plans prices once a minute for up to 60 tokens (two `tokens/multi` calls: 86,400 a month) and a depth pass every two hours planned at 300 calls (108,000 a month): 194,400 of a pro key's 500,000. `Budget::plan` refuses a plan the key cannot carry. Previews get what is left.

## Pool accounts

A depth pass reads its concentrated pools from a mainnet RPC (`POOLS_RPC_URL`, else Solana's public endpoint): two batched `getMultipleAccounts` reads, the pools and then the tick or bin arrays their walks reach, 100 accounts a call. Reads only, no fee.
