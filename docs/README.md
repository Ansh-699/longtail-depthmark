# Depthmark docs

Depthmark builds two indices from the same Solana tokens. One weights each token by market cap. The other weights it by the dollars a seller could take out of its liquidity pools before the price falls 2%. The gap between the two shows where market cap is not backed by liquidity.

It runs on Solana devnet with real mainnet tokens, measured from CoinGecko and GeckoTerminal data. Solana holds each index's rule and weights. Prices and levels live in a MagicBlock rollup, where the program computes every level on chain about every 8 seconds. A visitor can publish an index of their own with a wallet that holds no SOL.

| Link | What |
| --- | --- |
| [depthmark.ansht.in](https://depthmark.ansht.in) | The live site, on Solana devnet |
| [AI agents](https://depthmark.ansht.in/i/ai-agents-2), [Solana meme coins](https://depthmark.ansht.in/i/solana-meme-coins-3), [xStocks](https://depthmark.ansht.in/i/xstocks-4) | The three persistent indices, ids 2, 3 and 4 |
| [Publish an index](https://depthmark.ansht.in/create) | Preview a rule without a wallet, then publish it with a wallet that holds no SOL |
| [Methodology](https://depthmark.ansht.in/methodology) | How sellable value and the weights are worked out |
| [github.com/Ansh-699/longtail-depthmark](https://github.com/Ansh-699/longtail-depthmark) | This repository |

This page is the map. The deeper documents are [architecture.md](architecture.md), [depth-audit.md](depth-audit.md), [cost.md](cost.md) and [runbook.md](runbook.md). Every fact here comes from them, from the [project README](../README.md) or from the code they name.

## System overview

Five pieces run. The browser loads page shells and `/api` from one Cloudflare Worker. The Worker proxies reads to `depthmarkd`, the Rust service on a VM, and relays a visitor's `CreateIndex`. The service measures depth from CoinGecko and from mainnet pool accounts, writes weights to Solana devnet and posts prices into the MagicBlock rollup. A Hydra crank in the rollup computes the levels. The browser reads the level straight from the rollup.

```mermaid
flowchart TB
  WAL["Wallet Standard wallet, 0 SOL"] -->|"signs CreateIndex"| UI["Browser: page shells"]
  UI -->|"page shells, /api"| WK["Cloudflare Worker longtail-depthmark, D1"]
  WK -->|"/v1 reads, preview, admit"| SVC["depthmarkd on the VM, Rust"]
  WK -->|"CreateIndex, relayer pays"| SPEC["Solana devnet: Registry, IndexSpec with rule and weights"]
  CG["CoinGecko API"] -->|"categories, markets, pools, trades, prices"| SVC
  MAIN["Solana mainnet RPC"] -->|"Orca, Raydium CLMM, Meteora DLMM pool accounts"| SVC
  SVC -->|"SetWeights"| SPEC
  subgraph ER["MagicBlock rollup devnet-as"]
    TB["TokenBoard: prices"] --> HY["Hydra crank: UpdateLevel every 800 slots"]
    ST["IndexState: base prices, weights"] --> HY
    HY --> LB["LevelBoard: levels"]
  end
  SVC -->|"PostPrices, Reseed, Roll, payer top-up"| TB
  UI -.->|"reads the level every 2 s"| LB
```

| Piece | Where | Does |
| --- | --- | --- |
| Program `4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb` | Solana devnet and MagicBlock's `devnet-as` rollup | Stores rules and weights on Solana. Holds prices and computes levels in the rollup |
| `depthmarkd` (Rust) | a VM, behind `https://api.ansht.in/depthmark` | Measures depth, sets weights, posts prices once a minute, answers the read API, previews and the relay's admission question |
| Worker `longtail-depthmark` | Cloudflare, `https://depthmark.ansht.in`, with a D1 database | Serves the page shells, proxies `/api` to the service, relays a visitor's `CreateIndex` |
| One Hydra crank per served index | the rollup | Runs `UpdateLevel` every 800 slots, about 8 seconds at the measured slot time of 10 ms |
| The browser | | Reads `/api` from the Worker, the level page from the rollup and, when publishing, the registry and its transaction from Solana devnet |

## End to end

### The visitor's journey

Reading an index, previewing a rule and publishing it. The Worker caches reads for 5 s, the service keeps a preview for 600 s, and the relay checks that the transaction is one `CreateIndex` with the relayer as fee and rent payer, the publish limits and the relayer's balance before it asks the service to admit the index. The relayer pays the fee and the rent, so the wallet needs no SOL. One network address gets 12 previews an hour. The relayer pays for 5 publishes a day and 2 per wallet, and the service serves 2 visitor indices at a time, each for 48 hours by default (`VISITOR_TTL_S`).

```mermaid
sequenceDiagram
  autonumber
  actor V as Visitor
  participant B as Browser
  participant W as Worker
  participant S as depthmarkd
  participant L1 as Solana devnet
  participant ER as Rollup
  V->>B: open an index page
  B->>W: GET /api/index/4
  W->>S: GET /v1/index/4
  S-->>B: weights, sellable values
  B->>ER: read the level, every 2 s
  V->>B: /create, pick categories
  B->>W: GET /api/relay
  W-->>B: places free, publishes left
  B->>W: POST /api/preview
  W->>S: POST /v1/preview
  S-->>B: tokens, both weightings
  V->>B: connect wallet, Publish
  B->>V: sign CreateIndex as creator
  B->>W: POST /api/relay
  W->>S: POST /v1/admit
  S-->>W: ok, kept 30 min
  W->>L1: co-sign as fee payer, send
  W-->>B: signature
  B->>L1: confirm, IndexSpec is a draft
  S->>L1: SetWeights, index active
  S->>ER: prices, state, Reseed, crank
  B->>ER: read the level, starts at 1,000
```

### The data path

How CoinGecko data becomes weights on Solana and levels in the rollup. A depth pass reads `coins/markets?category=` and `coins/list?include_platform=true` for the universe, `tokens/multi`, `tokens/{mint}/pools` and `pools/multi` for the pools, the Orca, Raydium CLMM and Meteora DLMM pool accounts from a mainnet RPC, and `pools/{pool}/trades` for the concentrated pools it cannot walk. A price tick reads `tokens/multi`, one call per 30 mints, and posts up to 40 prices a batch. A Hydra crank runs `UpdateLevel` every 800 slots, about 8 seconds, and the browser reads the level from the rollup every 2 seconds. Nothing derived from prices goes back to Solana: the program has no commit instruction and only the payer is delegated. What Solana receives is the weights (`SetWeights`) and the payer's top-ups.

```mermaid
sequenceDiagram
  participant CG as CoinGecko
  participant S as depthmarkd
  participant M as Mainnet RPC
  participant L1 as Solana devnet
  participant ER as Rollup
  Note over CG,S: depth pass, every 12 h on devnet
  S->>CG: markets, coin list
  S->>CG: tokens, pools, pools/multi
  S->>M: concentrated pool accounts
  S->>CG: trades of pools not walked
  S->>L1: SetWeights, weekly
  Note over CG,S: price tick, every 60 s
  S->>CG: tokens/multi
  S->>ER: PostPrices
  ER->>ER: Hydra crank runs UpdateLevel
  S->>ER: Roll, once a base is 24 h old
```

## On chain

One Pinocchio program (`programs/depthmark`), 17 instructions, built on rollup-kit. It is deployed on Solana devnet in rollup mode with MagicBlock's `devnet-as` validator (`MAS1Dt9qreoRMQ14YQuhg8UTZMMzDdKhmkZMECCzk57`).

| What | Address |
| --- | --- |
| Program | [`4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb`](https://explorer.solana.com/address/4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb?cluster=devnet) |
| Registry | [`EhV8LGu8KvaRMnZgJsAGGfUGozudrEbX9qnUtWhnduJh`](https://explorer.solana.com/address/EhV8LGu8KvaRMnZgJsAGGfUGozudrEbX9qnUtWhnduJh?cluster=devnet) |
| Payer, delegated | `B5BhmSa8UK32sSzZf7ivS7pmRCbLWoYZTtr6nJfBoGXE` |
| IndexSpec 2, AI agents | [`GijopP6xYZXRcjrKQUn9dA3rUJ2mM1gaaJo5tSNg9AF5`](https://explorer.solana.com/address/GijopP6xYZXRcjrKQUn9dA3rUJ2mM1gaaJo5tSNg9AF5?cluster=devnet) |
| IndexSpec 3, Solana meme coins | [`AGc9xvEXjNHgEsLLS9koL3aVNLmRZjjR7CxKZ6PEmj9v`](https://explorer.solana.com/address/AGc9xvEXjNHgEsLLS9koL3aVNLmRZjjR7CxKZ6PEmj9v?cluster=devnet) |
| IndexSpec 4, xStocks | [`prZw2a4jCaiHSoULG8nf4xmmUEX4hSoxnutxYamkZMZ`](https://explorer.solana.com/address/prZw2a4jCaiHSoULG8nf4xmmUEX4hSoxnutxYamkZMZ?cluster=devnet) |
| Level page 0, rollup only | [`26fwxfPwBmGW7KbohBN66gNEp1mkSEBEx68KrAta3Gcw`](https://explorer.solana.com/address/26fwxfPwBmGW7KbohBN66gNEp1mkSEBEx68KrAta3Gcw?cluster=custom&customUrl=https%3A%2F%2Fdevnet-as.magicblock.app) |
| Relayer, pays visitors' publishes | [`DfGZ1sSVUGdrXkTR3V2h6QYJq6S4YVmjD9cpskbAHF1r`](https://explorer.solana.com/address/DfGZ1sSVUGdrXkTR3V2h6QYJq6S4YVmjD9cpskbAHF1r?cluster=devnet) |
| Reporter, signs weights and prices | [`dSjk7nEME1LPchHL7EsqgNdaAw7YKpEej83PJuyX9v1`](https://explorer.solana.com/address/dSjk7nEME1LPchHL7EsqgNdaAw7YKpEej83PJuyX9v1?cluster=devnet) |

The tokens are mainnet tokens. Devnet holds no copies of them: the program stores each mint address as an identifier next to its posted price. The SOL involved is devnet SOL.

### Accounts

| Account | Where | Holds |
| --- | --- | --- |
| `Registry` | Solana | roles, pause flags, the validator (all zeros means local mode) |
| `IndexSpec` | Solana, at `["index", id]` | creator, name, the rule as canonical JSON, up to 25 constituents with both weights, epoch, status |
| `Payer` | delegated | sponsors the rollup-only accounts and the cranks; topped up from Solana; keeps the nonce of every page |
| `TokenBoard` pages | rollup only, at `["board", page, nonce]` | 150 token price slots a page |
| `IndexState` | rollup only, at `["state", id, nonce]` | base levels, base prices, drifted weights, its cranks' nonces |
| `LevelBoard` pages | rollup only, at `["levels", page, nonce]` | 128 published levels a page, each slot also keeping its index's state nonce |

Every page, state and crank is made at a nonce the reporter picks at random, which the transaction writes into the account's parent, so nobody can block an address by funding it first. [architecture.md](architecture.md) has the table.

### Instructions

| # | Instruction | Layer, signer | Does |
| ---: | --- | --- | --- |
| 0 | `InitRegistry` | Solana, the program's upgrade authority, once | creates the registry: validator, guardian, reporters |
| 1 | `SetRoles` | Solana, the admin | sets the admin, the guardian and the reporters |
| 2 | `SetPause` | Solana, the admin or the guardian | pauses index creation or everything a reporter signs; the guardian can only add flags |
| 3 | `InitPayer` | Solana, the admin | creates the payer and, in rollup mode, delegates it |
| 4 | `CreateIndex` | Solana, any payer and creator | writes an `IndexSpec` as a draft; checks only the numbers: `5 <= min_n <= top_n <= 25`, `cap_bps * min_n >= 10,000`, `50 <= impact_bps <= 500` |
| 5 | `SetWeights` | Solana, a reporter | the next epoch's weights; both columns sum to 10,000, each sellable weight under the cap, 6 days apart unless flagged as an emergency |
| 6 | `RetireIndex` | Solana, the creator or the admin | final: no more weights, the level stops |
| 7 | `CloseIndex` | Solana, the creator or the admin | closes a retired spec; the rent goes back to whoever paid it |
| 8 | `InitPage` | rollup, a reporter | makes a token board page, a level board page or an index state at a fresh nonce |
| 9 | `SetToken` | rollup, a reporter | names a mint into a board slot |
| 10 | `PostPrices` | rollup, a reporter | 1 to 40 prices, each checked against a move cap, a confidence cap and its timestamp |
| 11 | `Reseed` | rollup, a reporter | loads weights into the state without moving the level |
| 12 | `UpdateLevel` | rollup, anyone, usually a crank | `level = base_level * sum(weight_i * price_i / base_price_i)`, for both weightings |
| 13 | `Roll` | rollup, anyone | moves the base to now, at least 24 hours after the last reseed or roll, with every price fresh |
| 14 | `ScheduleCrank` | rollup, a reporter | has Hydra run `UpdateLevel` for one index, the payer as the crank's authority |
| 15 | `CloseState` | rollup, a reporter | for a retired or closed index: frees its board slots and clears its level slot |
| 16 | `CancelCrank` | rollup, a reporter | ends a crank; its rent goes back to the payer |

### Index status

`IndexSpec.status` (`programs/depthmark/src/state.rs`). `SetWeights` with fewer constituents than the rule's minimum suspends an index and keeps its last weights on record. The service suspends a visitor's index this way at the end of its time.

```mermaid
stateDiagram-v2
  [*] --> Draft: CreateIndex
  Draft --> Active: SetWeights, n at least min_n
  Draft --> Suspended: SetWeights, n below min_n
  Active --> Active: SetWeights, next epoch
  Active --> Suspended: SetWeights, n below min_n
  Suspended --> Active: SetWeights, n at least min_n
  Draft --> Retired: RetireIndex
  Active --> Retired: RetireIndex
  Suspended --> Retired: RetireIndex
  Retired --> [*]: CloseIndex, rent returned
```

## CoinGecko usage

CoinGecko is the only market data source. `depthmarkd` reads it through rollup-kit's `feed-kit` client: the key in a header, a per-minute and monthly call budget, retries with backoff. The service refuses to start on a polling plan its budget cannot carry. The Worker and the browser never call CoinGecko.

| Endpoint | When | Decides |
| --- | --- | --- |
| `coins/categories/list` | at most once in six hours | the categories a visitor can pick on `/create` |
| `coins/markets?category=` | a depth pass or a preview | the coins of a sector with market cap and FDV: the universe and the cap-weighted twin |
| `coins/list?include_platform=true` | a depth pass or a preview | coin id to Solana mint |
| `onchain/networks/solana/tokens/multi/{mints}` | every 60 s for prices, one call per 30 mints | the price posted to the board, decimals, market cap and FDV |
| `onchain/networks/solana/tokens/{mint}/pools` | a depth pass or a preview, one call a coin | the pools each token trades in, the eight largest by reserve |
| `onchain/networks/solana/pools/multi/{pools}?include_composition=true` | a depth pass or a preview, one call per 30 pools | each pool's quote side, age, volume and DEX: which pools are eligible |
| `onchain/networks/solana/pools/{pool}/trades` | a depth pass or a preview, for pools the chain cannot walk | the tape a concentrated pool's depth is measured from |
| `onchain/networks/solana/pools/{pool}/ohlcv/day` | when the backtest chart is computed | closes for the 30-day backtest |

**Sellable value.** A constant-product pool is worth its quote side times `1 - sqrt(0.98)`. An Orca, Raydium CLMM or Meteora DLMM pool is read from Solana mainnet and walked from the current price to a 2% fall. Any other concentrated pool is measured from its last 300 trades. A token's sellable value is summed over its five deepest pools that are at least 72 hours old. [architecture.md](architecture.md) has the derivation, [depth-audit.md](depth-audit.md) the check against Jupiter (16 of 20 tokens within 2x on 11 Dec 2026).

**Budget.** On 14 Dec 2026 the service reported a monthly allowance of 330,000 calls, 270,000 planned for its own polling and 60,000 left for previews, at 300 an hour. [cost.md](cost.md) shows how the plan is built.

**Attribution.** Every page, card and chart that shows this data says "Data by CoinGecko API" (linked to coingecko.com/en/api) and "On-chain data provided by GeckoTerminal". `app/lib/attribution.test.ts` fails when a data page lacks it, and the API's answers carry the same line.

**Cache terms.** CoinGecko's terms forbid keeping API data beyond a 24-hour cache, and Depthmark does not meet that everywhere. API responses stay in the service's memory, never on disk. Prices stay in `TokenBoard` slots after an index ends, base prices in `IndexState` for 24 hours and longer, and weights derived from CoinGecko data on Solana for at least 6 days and in the ledger after that. The project README's "How CoinGecko API is used" lists each place and how long. A public launch needs an agreement with CoinGecko first.

## Off-chain services

| Service | Runs on | Does | Status routes |
| --- | --- | --- | --- |
| `depthmarkd run` | the VM, systemd unit `longtail-depthmarkd`, `127.0.0.1:8802`, public as `https://api.ansht.in/depthmark` through Caddy | three loops: prices every 60 s, depth every 12 hours on devnet, reconcile every 8 s (board slots, states, reseeds, the crank, `Roll`, visitors' drafts, expiry and the sweep). Answers the read API, previews and admissions | `GET /status`, `GET /healthz` (503 once no price post has landed for three price intervals) |
| Worker `longtail-depthmark` | Cloudflare, `depthmark.ansht.in` | page shells with a content security policy, the `/api` proxy, previews limited to 12 an hour per client, the relay | `GET /api/relay` |
| Hydra crank | the rollup | `UpdateLevel` for one index every 800 slots | the level slot's `seq` and age, on the index page |

The service's read API, which the Worker proxies as `/api/...`: `GET /v1/indices`, `/v1/index/{id}`, `/v1/index/{id}/history`, `/v1/token/{mint}`, `/v1/categories`. `POST /v1/preview` and `POST /v1/admit` need the service token, which the Worker and the service share, as a bearer token.

Live state without a browser:

```sh
curl -s https://depthmark.ansht.in/api/indices
curl -s https://api.ansht.in/depthmark/status
curl -s https://depthmark.ansht.in/api/relay
```

## Guards and failure modes

What happens when data goes stale or a piece is down. [runbook.md](runbook.md), "When something goes wrong", has the full table and what to do.

```mermaid
flowchart TD
  P["Price tick, every 60 s"] --> Q{"tokens/multi answered?"}
  Q -->|"yes"| R{"Inside the move and confidence caps?"}
  Q -->|"no"| STALE["The price goes stale: its last value counts, confidence widens"]
  R -->|"yes"| FRESH["PostPrices lands, the price is fresh"]
  R -->|"no"| STALE
  DOWN["depthmarkd down, no posts"] --> STALE
  DOWN --> H503["/healthz answers 503 after 180 s"]
  STALE --> W{"Stale share of the sellable weight"}
  W -->|"up to 10 percent"| OK["Level updates"]
  W -->|"over 10 percent"| DEG["Level degraded"]
  W -->|"over 30 percent, or under min_n fresh"| HALT["Level halted at its last value"]
  STALE -->|"30 min stale, persistent index"| EMERG["Emergency weights without the token"]
```

* **The relay refuses before anything is sent.** 429 when the wallet's 2 or the day's 5 sponsored publishes are used, 503 "Sponsor wallet is empty today" when the relayer is under its floor, 409 when the service will not admit the index. Nothing is published and nothing is charged.
* **An index halts on one stale price when it holds exactly its minimum.** AI agents (id 2) holds 5 tokens and its minimum is 5.
* **A pool read fails.** If the mainnet pool read fails, the depth pass says so in its notes and measures those pools from their trades instead.
* **A preview budget is spent.** The preview answers 429 "The preview budget is spent for now".
* **A preview is too old.** A publish needs a preview of its rule from the last 600 s; otherwise the relay answers 409 "No recent preview of this rule is on record".
* **The node's answer is lost.** The relay answers 202 and the browser confirms the signature on Solana. The same signed bytes again get the same signature back.
* **The rollup loses its pages.** The service rebuilds them at fresh nonces and resumes the last fresh levels for ten minutes. This has passed LiteSVM and mock RPC tests only.

## Deployment topology

```mermaid
flowchart TB
  DOM["depthmark.ansht.in"] --> WK["Worker longtail-depthmark"]
  WK --> AS["ASSETS: page shells"]
  WK --> D1[("D1 longtail-depthmark")]
  WK -->|"/api"| CADDY["Caddy on the VM"]
  CADDY --> UNIT["longtail-depthmarkd"]
  WK -->|"CreateIndex"| DEV["Solana devnet"]
  UNIT --> DEV
  UNIT --> ER["MagicBlock rollup"]
  UNIT --> MAIN["Solana mainnet"]
  UNIT --> CG["CoinGecko API"]
```

Cloudflare runs the Worker with its static assets (the six captured page shells and the build's files) and the D1 database. On the VM, Caddy routes `api.ansht.in/depthmark/*` to the systemd unit `longtail-depthmarkd` on `127.0.0.1:8802`. The unit reaches Solana devnet through `L1_RPC_URL`, the rollup through `ER_RPC_URL` and mainnet pool accounts through `POOLS_RPC_URL`. The Worker's page routes are `/`, `/create`, `/methodology`, `/docs`, `/i/<slug>-<id>` and `/token/<mint>`; anything else is not a page. The browser reads Solana devnet through `https://api.devnet.solana.com` and the rollup through `https://devnet-as.magicblock.app`. The page policy allows those two hosts and the site itself, nothing else. The Worker sends through `https://rpc.magicblock.app/devnet` because the public Solana devnet node refuses requests from Cloudflare Workers.

### Configuration

[`.env.example`](../.env.example) lists every variable by name, with the public devnet values in comments. No secret is in the repository. This page describes the secrets without naming their variables: the site's build fails when a page carries the name of a secret (`scripts/check-bundle.sh`), and the site's `/docs` page is built from this file.

| Section | Variables | Purpose |
| --- | --- | --- |
| depthmarkd | the CoinGecko key and plan, `CG_PER_MINUTE`, `CG_MONTHLY_BUDGET` | the key (secret), the plan and the call budget |
| | `DEPTHMARK_PROGRAM_ID`, `L1_RPC_URL`, `L1_SEND_URL`, `ER_RPC_URL`, `ER_SLOT_MS`, `POOLS_RPC_URL` | the program and the RPC endpoints: Solana, the rollup, mainnet pool accounts |
| | `PINNED_INDEX_IDS`, `MAX_LIVE_INDICES`, `VISITOR_TTL_S`, `SPONSOR_ADDRESS`, `PREVIEW_CALLS_PER_HOUR` | which indices are served, for how long, and the preview allowance |
| | `REPORTER_KEYPAIR_FILE` or the reporter's key inline, and the service token | the reporter's key and the token shared with the Worker (secrets) |
| | `HTTP_BIND`, `PRICE_EVERY_S`, `DEPTH_EVERY_S`, `PAYER_MIN_SOL`, `PAYER_TOPUP_SOL`, `RUST_LOG` | listen address, loop intervals, payer top-up, logging |
| Scripts | `VALIDATOR`, `KEYPAIR` | the rollup validator for `init.mjs`; the admin's key file, read only with `--send` |
| Worker | `DEPTHMARK_API_URL`, `DEPTHMARK_PROGRAM_ID`, `L1_RPC_URL`, `RELAY_MAX_PER_DAY`, `RELAY_MAX_PER_WALLET`, `RELAY_MIN_LAMPORTS`, `PREVIEWS_PER_HOUR_PER_IP` | in `deploy/cloudflare/wrangler.json` |
| | the service token and the relayer's key | wrangler secrets |
| Web app | `NEXT_PUBLIC_CLIENT_DATA`, `NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID`, `NEXT_PUBLIC_API_URL`, `NEXT_PUBLIC_SITE_URL`, `NEXT_PUBLIC_L1_RPC_URL`, `NEXT_PUBLIC_ER_RPC_URL`, `NEXT_PUBLIC_RELAYER`, `NEXT_PUBLIC_DEMO`, `NEXT_PUBLIC_PRIVY_APP_ID` | build time, all public. `deploy/cloudflare/frontend.py` sets them for the hosted build |

## Run it locally, tests and CI

Rust (stable), Node 24, pnpm 10 and, for the browser test, Chrome. The crates depend on rollup-kit by path and the client on its built `dist/`, so clone both into sibling directories, with the kit at the commit CI tests:

```sh
git clone https://github.com/Ansh-699/longtail-rollup-kit.git rollup-kit
git clone https://github.com/Ansh-699/longtail-depthmark.git depthmark
git -C rollup-kit checkout "$(sed -n 's/^ *ref: //p' depthmark/.github/workflows/ci.yml | head -1)"
(cd rollup-kit && pnpm install)
cd depthmark && pnpm install
pnpm typecheck && pnpm test
```

The fixture demo runs the web app against `depthmarkd demo`, with three made-up sectors and no chain or signing:

```sh
cargo run -p depthmarkd -- demo &
NEXT_PUBLIC_DEMO=1 NEXT_PUBLIC_API_URL=http://127.0.0.1:8788 pnpm build:app
bash scripts/check-bundle.sh
pnpm start:app -p 3100 -H 127.0.0.1 &
for i in $(seq 600); do curl -fs http://127.0.0.1:8788/api/indices >/dev/null && break; sleep 1; done
for i in $(seq 30); do curl -fs http://127.0.0.1:3100/ >/dev/null && break; sleep 1; done
node scripts/smoke-app.mjs --demo --app http://127.0.0.1:3100 --api http://127.0.0.1:8788
pnpm test:browser
```

The test suites, as the project README runs them:

```sh
cargo test -p indexmath
REQUIRE_REAL_DLP=1 cargo test -p depthmark --features runtime-tests
cargo test -p depthmarkd
pnpm test && pnpm typecheck
```

Expected counts: 35 for `indexmath`, 92 for `depthmark` on 12 Dec, 121 for `depthmarkd` with 6 network tests ignored, and 112 for `pnpm test`.

The hosted build, as CI checks it:

```sh
NEXT_PUBLIC_CLIENT_DATA=1 NEXT_PUBLIC_API_URL= NEXT_PUBLIC_SITE_URL=https://depthmark.ansht.in \
NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID=4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb \
NEXT_PUBLIC_L1_RPC_URL=https://api.devnet.solana.com NEXT_PUBLIC_ER_RPC_URL=https://devnet-as.magicblock.app \
NEXT_PUBLIC_RELAYER=DfGZ1sSVUGdrXkTR3V2h6QYJq6S4YVmjD9cpskbAHF1r pnpm build:app
bash scripts/check-bundle.sh
```

The deployed build and its checks, run in `deploy/cloudflare` ([its README](../deploy/cloudflare/README.md)):

```sh
NEXT_PUBLIC_RELAYER=<relayer address> python3 prepare.py
wrangler deploy --config wrangler.json --dry-run
wrangler deploy --config wrangler.json --keep-vars
node verify.mjs https://depthmark.ansht.in
```

CI (`.github/workflows/ci.yml`) has three jobs: `rust` (format, host tests, the SBF build, the LiteSVM suite, the snapshot and audit on fixtures), `depthmarkd-release` (the binary the VM runs) and `typescript` (typecheck, tests, the fixture build with its smoke and browser tests, the hosted build with the bundle check, the scripts as dry runs).

This page and the site's `/docs` page come from this file. After editing it, `python3 scripts/build-docs.py` renders the diagrams again and rewrites `app/docs/content.ts`.

## Limits

* **Devnet only.** Nothing has been deployed to or measured on mainnet. A public launch redistributes a derived index and needs an agreement with CoinGecko first.
* **Depth is an estimate.** It leaves out fees and liquidity at private market makers. The Jupiter audit has not been run for the tokens the three indices hold today.
* **Publishing with a wallet extension is untested.** All five publishes up to 15 Dec 2026 used a Wallet Standard wallet that a script injected into headless Chrome. [runbook.md](runbook.md) has the three-step test for Phantom, Solflare and Backpack.
* **A visitor index living out its 48 hours** has run in tests only.
* **A full rollup restart** has passed LiteSVM and mock RPC tests; MagicBlock's behaviour in a real restart is unobserved.
* **Stored weights can disagree with the latest measurement.** Weights are set once a week, depth is measured more often. The index page prints what each weight would be if set now.
* **Index ids are finite.** `CreateIndex` is permissionless and there are 8,191 ids, none reused. Anyone can use them up for fees alone; fixing that needs a program upgrade.
* **The 30-day chart is a backtest** of a set of weights over daily closes, not the on-chain level history.
* **No `/embed` on the hosted site.** The route exists in the app and the Worker does not serve it.

## Deeper docs

| Document | Has |
| --- | --- |
| [architecture.md](architecture.md) | the flow step by step, which indices are kept alive, addresses nobody can block, where each value lives, the level maths, the depth method, trust, the Worker, the budget |
| [depth-audit.md](depth-audit.md) | the comparison with Jupiter's quotes and how to rerun it |
| [cost.md](cost.md) | rent on devnet, the cost of a sponsored publish, the relayer per day, CoinGecko calls, compute units |
| [runbook.md](runbook.md) | what is deployed, keys, the journey against the live site, deploy, operator scripts, the service, the VM install, failure handling |
| [../deploy/cloudflare/README.md](../deploy/cloudflare/README.md) | the Worker's routes, the relay's checks, configuration, build and publish |
