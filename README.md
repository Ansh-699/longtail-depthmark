<p align="center">
  <img src="docs/media/banner.jpg" alt="Depthmark: what could you really sell?" width="860">
</p>

<h1 align="center">Depthmark</h1>

<p align="center">
  <b>CoinGecko Long Tail · Analytics, Data & Media track</b><br>
  Two indices from the same Solana tokens: one weighted by market cap, one by what a seller could take out of the pools before a 2% drop.<br>
  Solana devnet and a MagicBlock rollup, measured with the CoinGecko API.
</p>

<p align="center">
  <a href="https://depthmark.ansht.in"><b>Live app</b> ↗</a> ·
  <a href="https://youtu.be/N95nDPLC644"><b>Demo video</b> ↗</a> ·
  <a href="docs/README.md"><b>Docs</b></a> ·
  <a href="https://depthmark.ansht.in/docs">Docs on the site ↗</a> ·
  <a href="#how-it-works-in-short">How it works</a> ·
  <a href="#setup">Setup</a> ·
  <a href="#how-coingecko-api-is-used">CoinGecko</a> ·
  <a href="#how-solana-is-used">Solana</a>
</p>

**How much of a sector could you sell before its pools move 2%?** Depthmark builds two indices from the same Solana tokens. One weights each token by market cap. The other weights it by the dollars a seller could take out of its liquidity pools before the price falls 2%. The gap between the two shows where market cap is not backed by liquidity.

It runs on Solana devnet with real mainnet tokens, measured from CoinGecko and GeckoTerminal data. Solana holds each index's rule and weights. Prices and levels live in a MagicBlock rollup, where the program computes every level on chain about every 8 seconds. A visitor can publish an index of their own with a wallet that holds no SOL.

[Live site](https://depthmark.ansht.in) · [AI agents](https://depthmark.ansht.in/i/ai-agents-2) · [Solana meme coins](https://depthmark.ansht.in/i/solana-meme-coins-3) · [xStocks](https://depthmark.ansht.in/i/xstocks-4) · [Publish an index](https://depthmark.ansht.in/create) · [Method](https://depthmark.ansht.in/methodology)

Docs: [docs/README.md](docs/README.md), the end-to-end docs hub with diagrams.

Built for the Analytics, Data & Media track.

## How it works, in short

1. **Measure.** The service reads a sector's coins and market caps from CoinGecko (`coins/markets` by category), then each token's pools, depth, age and trades from the onchain endpoints, and estimates the dollars a seller could take out before the price falls 2%.
2. **Weigh.** It writes two sets of weights, by market cap and by sellable value, into each index's `IndexSpec` on Solana devnet.
3. **Price.** It posts prices from `tokens/multi` once a minute to a board in the MagicBlock rollup.
4. **Compute.** A Hydra crank runs `UpdateLevel` on chain in the rollup about every 8 seconds, and the browser reads the level every 2 seconds. The gap between the two levels shows where market cap is not backed by liquidity.
5. **Publish.** A visitor previews a rule without a wallet, then signs one `CreateIndex` transaction. The relayer pays the fee and the rent, so the wallet needs no SOL.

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

More diagrams, covering the user journey, the data path, the program and the deployment, are in [the docs hub](docs/README.md) and on the site at https://depthmark.ansht.in/docs.

## What you can do on the live site

As of 14 Dec 2026. Each step below was run that day by a script driving headless Chrome on the live site. In step 4 the wallet was one the script injected into the page. **Nobody has published with a wallet extension (Phantom, Solflare, Backpack) yet.** The record is under [The journey](#the-journey-recorded-on-14-dec-2026).

1. **Read an index and its gap against cap weighting.** Open [xStocks](https://depthmark.ansht.in/i/xstocks-4). The page shows the sellable-weighted level, the cap-weighted level and the gap between them. Your browser reads the level from the rollup account every 2 seconds and links to the accounts on the explorer. The table lists the weights stored on Solana for each token beside its estimated sellable value and market cap. Enter a dollar amount under "Can the whole basket exit?" to see how much of a sale each weighting covers and which token runs out first.
2. **Open a token's pools.** Select a token in the table. Its page lists every pool Depthmark looked at, what the pool is worth at the index's impact, and how that was found: by the constant-product formula, walked on chain tick by tick or bin by bin, measured from trades, or not counted, with the reason. Untick a pool to see the token's exit ratio without it.
3. **Preview a rule.** On [/create](https://depthmark.ansht.in/create) pick one or more CoinGecko categories (862 on 14 Dec 2026), set the cap, the impact and the filters, and select "Preview rule". The service measures the sector and answers with the tokens and both sets of weights. No wallet and no login. One network address gets 12 previews an hour.
4. **Publish it with a wallet that holds no SOL.** Connect a Wallet Standard wallet set to devnet, name the index and select "Publish". The wallet signs one `CreateIndex` transaction as its creator. The site's relayer pays the fee and the rent. In the recorded run the index was active on Solana 7 seconds after it was published and had a level in the rollup after 14 seconds.

A published index gets a page at `/i/<id>` and a row in the home page's table. The service posts its prices and the program computes its level for its time-to-live (`VISITOR_TTL_S`, 48 hours by default). It keeps the weights of its preview. Then the service suspends it and the operator reclaims its rent. The relayer pays for 5 publishes a day and 2 per wallet, and the service serves 2 visitor indices at a time. `/create` says how many of those 2 places are free when it opens, before any wallet is asked to sign.

## What is running

| Piece | Where | Does |
| --- | --- | --- |
| Program [`4n32ENps…kcpvb`](https://explorer.solana.com/address/4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb?cluster=devnet) | Solana devnet and MagicBlock's `devnet-as` rollup | Stores rules and weights on Solana. Holds prices and computes levels in the rollup |
| `depthmarkd` (Rust) | a VM, behind `https://api.ansht.in/depthmark` | Measures depth from CoinGecko and from mainnet pool accounts, sets weights on Solana, posts prices to the rollup once a minute, answers the read API, previews and the relay's admission question |
| Worker `longtail-depthmark` | Cloudflare, `https://depthmark.ansht.in`, with a D1 database | Serves the page shells, proxies `/api` to the service, and relays a visitor's `CreateIndex` |
| One Hydra crank per served index | the rollup | Runs `UpdateLevel` every 800 slots, about 8 seconds at the measured slot time of 10 ms |
| The browser | | Reads `/api` from the Worker and the level page from the rollup and, when publishing, the registry and the status of its transaction from Solana devnet |

| Account | Address |
| --- | --- |
| Registry | [`EhV8LGu8…nduJh`](https://explorer.solana.com/address/EhV8LGu8KvaRMnZgJsAGGfUGozudrEbX9qnUtWhnduJh?cluster=devnet) |
| IndexSpec 2, AI agents (5 tokens) | [`GijopP6x…g9AF5`](https://explorer.solana.com/address/GijopP6xYZXRcjrKQUn9dA3rUJ2mM1gaaJo5tSNg9AF5?cluster=devnet) |
| IndexSpec 3, Solana meme coins (19 tokens) | [`AGc9xvEX…Emj9v`](https://explorer.solana.com/address/AGc9xvEXjNHgEsLLS9koL3aVNLmRZjjR7CxKZ6PEmj9v?cluster=devnet) |
| IndexSpec 4, xStocks (20 tokens) | [`prZw2a4j…mkZMZ`](https://explorer.solana.com/address/prZw2a4jCaiHSoULG8nf4xmmUEX4hSoxnutxYamkZMZ?cluster=devnet) |
| Level page 0, in the rollup only | [`26fwxfPw…ta3Gcw`](https://explorer.solana.com/address/26fwxfPwBmGW7KbohBN66gNEp1mkSEBEx68KrAta3Gcw?cluster=custom&customUrl=https%3A%2F%2Fdevnet-as.magicblock.app) |
| Relayer, pays for visitors' publishes | [`DfGZ1sSV…AHF1r`](https://explorer.solana.com/address/DfGZ1sSVUGdrXkTR3V2h6QYJq6S4YVmjD9cpskbAHF1r?cluster=devnet) |
| Reporter, signs weights and prices | [`dSjk7nEM…yX9v1`](https://explorer.solana.com/address/dSjk7nEME1LPchHL7EsqgNdaAw7YKpEej83PJuyX9v1?cluster=devnet) |

The tokens are mainnet tokens. Devnet holds no copies of them: the program stores each mint address as an identifier next to its posted price. The SOL involved is devnet SOL.

Live state, without a browser:

```sh
curl -s https://depthmark.ansht.in/api/indices
curl -s https://api.ansht.in/depthmark/status
curl -s https://depthmark.ansht.in/api/relay
```

* `/api/indices` lists the indices, their levels and slugs.
* `/status` gives the served ids, `slotMs`, the CoinGecko budget, and the payer and reporter balances.
* `/api/relay` gives the relayer, its balance and the publishes left today.

`lastError` on `/status` holds the service's latest warning, which can be a notice from a depth pass (a feed price and a pool price that disagree, for instance) and not a failure.

The site and the Worker were last deployed on 14 Dec 2026 at 23:06 UTC from commit `3ff44a7`, as Worker version `7d5dc2bc-a20b-4f9d-9d3c-8e2a4b8d5b72`. The time, the commit and the version id are the operator's record. `node deploy/cloudflare/verify.mjs https://depthmark.ansht.in` passed at 23:08 UTC, right after that deploy. That is the operator's log, and the check was not run again for this document. The log's 10 lines show indices 2, 3 and 4 each with on-chain weights and a level updated within 10 seconds, previews open, the relay with 1 publish left that day and 2 of 2 visitor places free, and the pages `/`, `/create`, `/methodology`, `/i/2` and one token page.

Read again for this document on 14 Dec 2026 at 23:16 UTC with the three commands above: indices 2, 3 and 4 are served and live, the relayer holds 99,960,000 lamports, 1 of the 5 publishes of 14 Dec is left (the relay counts a day from 00:00 UTC), 2 of 2 visitor places are free, and the service's last price post landed at 23:16:15 UTC. Loaded in headless Chrome between 23:17 and 23:18 UTC, the pages `/`, `/create`, `/methodology`, `/i/xstocks-4`, `/i/ai-agents-2` and one token page carried no "next pass" line, and none logged an error or a failed request. The labels that commit introduced were on them: the home table's columns "On-chain level (devnet)" and "On-chain gap vs cap", and on both index pages "On-chain gap vs cap" beside the level, "Dec 14 backtest gap" on the chart and the heading "Weights on Solana devnet". Fetched at 23:19 UTC, the page shell of `/` was byte for byte the one the operator's build wrote at 23:05 UTC.

## Pending on 14 Dec 2026: the service upgrade

**This section holds only what is not live yet. It goes once the service is upgraded. Nothing else in these documents waits on the upgrade.** Written on 14 Dec 2026 at 18:38 UTC. Its reads were repeated at 23:16 UTC the same day.

The audit fixes of 14 Dec 2026 are live on the site and the Worker. The service is not upgraded: `depthmarkd` on the VM is still the build from before those fixes. The build from `5cfdbec` exists and is not installed (the operator's record).

Read on 14 Dec 2026 at 23:16 UTC, `https://api.ansht.in/depthmark/status` has none of `depthEveryS`, `nextDepthAt`, `visitorPlaces`, `visitorPlacesFree`, `visitorTtlS` and `visitorPlaceFreeAt`, and `/api/index/4` has no `nextDepthAt` and no `maxAgeS`. Both reads gave the same at 18:28 and 18:31 UTC. [`docs/runbook.md`](docs/runbook.md) lists those fields as the new build reports them. This is what a visitor sees until the upgrade. The pages were loaded in headless Chrome at 23:17 UTC.

| Where | Until the service is upgraded | Once it is |
| --- | --- | --- |
| The first line of the home, index and token pages | "Depth measured 22:06:15 UTC · CoinGecko", with no time for the next measurement. The site prints a planned time only when the service names one | "next measurement planned HH:MM:SS UTC" follows, from the service's `nextDepthAt` |
| The places line on `/create` | "2 of 2 visitor places are free." The Worker counts the places itself, from `maxLive`, `pinned`, `served` and `admitted` on `/status`. `GET /api/relay` answers `visitorTtlS: null` and `visitorPlaceFreeAt: null`, so the page does not say how long a published index is served. With both places taken it would say so without the time one comes back (read from the source, not seen live) | The sentence "A published index is served for 48 hours, then suspended." follows. With both places taken the page names the time one comes back |
| The stale badge on an index page | Every index is given 120 seconds, the limit indices 2, 3 and 4 hold. That is the site's default, read from the source | Each index is given its own limit, `maxAgeS` |

The 48 hours and the 12 hours between depth passes are what these documents expect the upgraded service to report, as `visitorTtlS` 172,800 and `depthEveryS` 43,200. Neither has been read from the live service. Installing the build restarts the service. A restart starts a depth pass at once, moves the 12 hour schedule, and forgets the previews and admissions on record.

## Screenshots

Taken from the live site on 14 Dec 2026 with headless Chrome, 1280 px wide, each page at its full height. The home page, the token page and the xStocks index page were taken at 23:17 UTC, after the last deploy and the depth measurement of 22:06:15 UTC. `/create` was taken at 18:32 UTC. Captured again at 23:17 UTC, it was pixel for pixel the same.

| Home: the three persistent indices with their on-chain levels | `/create` as it opens: the three steps, who pays, the free visitor places and the rule form |
| --- | --- |
| ![The home page with the sellable share of three sectors and the index table](docs/screenshots/live-home.png) | ![The publish page before a preview: who pays, 2 of 2 visitor places free, and the rule form](docs/screenshots/live-create.png) |

| A token's pools and how each was measured | The xStocks index page |
| --- | --- |
| ![Estimated exit ratio, pool availability and pool measurements of one constituent](docs/screenshots/live-token-pools.png) | ![Level, gap, basket exit test and the weights stored on Solana, with what each would be if set now](docs/screenshots/live-index-xstocks.png) |

**Until the service is upgraded** the first line of the home, token and index pages gives the time of the last depth measurement and no planned time for the next, and `/create` does not say how long a published index is served. [Pending on 14 Dec 2026](#pending-on-14-dec-2026-the-service-upgrade) has the reason.

## The journey, recorded on 14 Dec 2026

`scripts/real-journey.mjs` ran against the deployed site, the live service, Solana devnet and the rollup. Nothing was mocked. It ran in two parts: the chain part from 09:22 to 09:24 UTC and the browser part from 10:36 to 10:38 UTC. All 18 steps passed. `docs/runbook.md` has the commands.

| Step | What was checked | Result |
| ---: | --- | --- |
| | **The chain (reads only)** | |
| 1 | The registry belongs to the program and is in rollup mode. The rollup's identity is the registry's validator | PASS |
| 2 | Indices 2, 3 and 4 are active on Solana with weights. The service reports the same accounts and weights | PASS |
| 3 | All 44 constituents are mints that exist on Solana mainnet, under the Token or Token-2022 program | PASS |
| 4 | Each level slot is fresh and live. The level page exists in the rollup and not on Solana | PASS |
| 5 | Two samples 91 seconds apart: every index's `seq` rose by 11, and prices were posted | PASS |
| 6 | The level recomputed from the index state and the token board equals the level slot, 0 atoms apart, for all three | PASS |
| 7 | Three board prices per index are within 3% of GeckoTerminal's token price | PASS |
| 8 | The last 20 transactions on the level page: 20 `UpdateLevel` runs by a Hydra crank, 0 by the reporter | reported |
| | **Preview and publish (headless Chrome on the live site)** | |
| 9 | `/create` talks only to the site, Solana devnet and the rollup, and loads no Privy code | PASS |
| 10 | Preview of a `depin` rule: the answer carries the form's rule byte for byte and selects 5 tokens. 20 pools were walked on chain, 3 valued by formula, 123 not counted | PASS |
| 11 | A wallet holding 0 lamports connects and publishes. It is asked to sign once: one `CreateIndex` with the relayer as fee and rent payer. The relay answers 200 with a signature | PASS |
| 12 | On Solana the transaction is finalized, paid by the relayer and created by the wallet. The index is a draft, then active after 7 seconds, with the preview's 5 tokens and weights | PASS |
| 13 | In the rollup the index has a level (1,000.00, `seq` 1) 14 seconds after the publish, and `seq` rises again. The wallet still holds 0 lamports | PASS |
| 14 | The same signed request sent again gets the same signature. The registry's count stays at 6: no second index | PASS |
| | **Pages** | |
| 15 | `/i/6` and `/i/2` show the level slot's level and `seq`, and link the IndexSpec and the level page on the explorer | PASS |
| 16 | The constituents tables show the IndexSpec's weights, basis point for basis point | PASS |
| 17 | Every page credits CoinGecko, and none calls its data a sample, an estimate of reserves or a backtest close. 102 requests in the visit, none to another origin | PASS |
| 18 | The home page lists indices 2, 3 and 4 at their level slots' levels (989.15, 1,006.16 and 993.26) | PASS |

Two notes on the record. In step 2 the service's category route was not deployed yet at 09:22 UTC, so the rules' categories were not checked against CoinGecko's list in that run; the route is live now. In step 10 the answer came in 2 seconds because the service reused the measurement it had made for the same rule at 10:34:54 UTC.

What that run left on chain:

| What | Explorer |
| --- | --- |
| The wallet, 0 lamports before and after | [`FS3mjqHE…pS7Bg`](https://explorer.solana.com/address/FS3mjqHE4YeZuLu9RDCj1qubaAoh1vMoDFjF6FHpS7Bg?cluster=devnet) |
| `CreateIndex` for index 6, 10:37:22 UTC. Fee payer: the relayer. Fee: 10,000 lamports | [`5DJUyTVJ…1j6AW`](https://explorer.solana.com/tx/5DJUyTVJXCdrQPUdZbuP2HDLiuE4cZDn99HYeqKtNo71xYXTrjD8apAF4NhyQPoDGcSReCVazk9QGZRFPct1j6AW?cluster=devnet) |
| Its IndexSpec, 4,346,600 lamports of rent paid by the relayer | [`2hLwYmWv…RQyrx`](https://explorer.solana.com/address/2hLwYmWvW3zHob5G6KAd8EyWM8eE9Hm8XcQpADSRQyrx?cluster=devnet) |
| Its first weights: `SetWeights` by the reporter, 10:37:28 UTC | [`3sogmSjq…9MdwQ`](https://explorer.solana.com/tx/3sogmSjqTrm2fdDiNWpEmxi7nNzkAkZoZSw3k8poDKvxLKDJE4XttE8ba45yYtbD6BfjhYggYskaCz5p2fH9MdwQ?cluster=devnet) |
| Its index state, in the rollup | [`G36trdYj…REJvnD`](https://explorer.solana.com/address/G36trdYjVdomfodunkPkXMN8JzvCyZ7VsBp1hLREJvnD?cluster=custom&customUrl=https%3A%2F%2Fdevnet-as.magicblock.app) |

**Both test indices were retired the same hour.** The table on the live site shows ids 2, 3 and 4. Index 6 came from the recorded run. Index 5 came from an earlier run of the same script at 10:35 UTC, with another throwaway wallet; its evidence file was overwritten by the recorded run, so only its transactions are listed. The registry's admin sent `RetireIndex` and `CloseIndex` for both, the two steps `scripts/reclaim.mjs` sends. Each close returned 4,346,600 lamports to the relayer. The IndexSpec accounts and the state of index 6 no longer exist (read at 11:00 UTC), so their explorer pages show empty accounts.

| Index | `CreateIndex` | `SetWeights` | `RetireIndex` | `CloseIndex` |
| ---: | --- | --- | --- | --- |
| 5 | [10:35:01](https://explorer.solana.com/tx/3MiGcB5AzXS7RaJFQM9w1qhWXgP3wcDWRjtXHCA58x7tJNtgcMbbFWgzxDMHnbBNvieLrCGQcdA8tQDoCKRYa8ga?cluster=devnet) | [10:37:03](https://explorer.solana.com/tx/4oWYxSeLc431wXtm2eAXusyTYxTjcRQGVziVrFnFN84BbzCZyAg6676Hpez5vkH1zfhxbw3DWGJ5qLoXtQbB6vWY?cluster=devnet) | [10:45:40](https://explorer.solana.com/tx/656ozdZUacwPcv62CoR9Ra8iQBVkJ2L3ge9m5yrQ8uyqfuPqv1sp2yPvks2GJCN3n1ThnEqixKDYWp4ykBvCHhvW?cluster=devnet) | [10:45:41](https://explorer.solana.com/tx/3Mojc6fnTtw64rZXhNvufiYSt8WGGxyPMrdia7wnQ4xjsqRhQ5tfdfTC5wzkbGzZ4qN7kMf5JC7JE1PSXyaFAiiD?cluster=devnet) |
| 6 | [10:37:22](https://explorer.solana.com/tx/5DJUyTVJXCdrQPUdZbuP2HDLiuE4cZDn99HYeqKtNo71xYXTrjD8apAF4NhyQPoDGcSReCVazk9QGZRFPct1j6AW?cluster=devnet) | [10:37:28](https://explorer.solana.com/tx/3sogmSjqTrm2fdDiNWpEmxi7nNzkAkZoZSw3k8poDKvxLKDJE4XttE8ba45yYtbD6BfjhYggYskaCz5p2fH9MdwQ?cluster=devnet) | [10:45:43](https://explorer.solana.com/tx/46exos9tbz44bm5mNXrVzn361oMavCXagM9FMbHfhirDHqQ2LqdoyJa7aWr4XottBpF1E24B4Cv1ZDNCvi5K1HG7?cluster=devnet) | [10:45:45](https://explorer.solana.com/tx/5w4w5KKcaFQBvVDQFXeNSXV7MykwfJsyJMY3B9cgMnJNahK5emuUSf32uJqicoQiS14exuyjF74kbJ9q67cu1SV8?cluster=devnet) |

Times are UTC on 14 Dec 2026, read from the transactions through public RPC. The relayer was funded with 100,000,000 lamports at 10:09 UTC and held 99,980,000 after both publishes and both closes: the two publishes cost it 20,000 lamports in fees.

**Three more visitor indices, 7, 8 and 9, were published and closed afterwards: two later that day and one on 15 Dec.** Each came from a run of the script that films the walkthrough: headless Chrome on the live site with an injected wallet named "Test Wallet", through the same relay. Index 7: [`CreateIndex`](https://explorer.solana.com/tx/4UWezJqCCAnpuCWCihkvaqDosZUXcj86FXTsM43UjnQ8jqbT4eSUixc1yEDRwAkzPguR7dwf8Rqegh6pi2JhQBKE?cluster=devnet) landed at 12:11:00 UTC with the relayer as fee payer (10,000 lamports) and rent payer (4,346,600). The admin's [`CloseIndex`](https://explorer.solana.com/tx/5QJoYztKMJ7SAzoV2ccHMFCjSDXteTVMXfPiewA3JChsdQP9Qf3NAPGtEaX6NiJC9Fq7yQBZhm3VnVA97twDYUKN?cluster=devnet) at 12:22:31 UTC returned the rent. Index 8: [`CreateIndex`](https://explorer.solana.com/tx/2NdfY1YhpFRJSUomEoMuE22eZUFy892q5KRPpk8v9rMPPKTTWz4nkuuPTytdekMi1enNGvgG5cwhcgzsKVphbyXr?cluster=devnet) landed at 20:24:47 UTC with the same fee and rent, both paid by the relayer. The admin's [`RetireIndex`](https://explorer.solana.com/tx/3uzBQZ1mvcjMdemrtpFtbx2UrLAw4wGmuMs7MTy4XUDYYKQAPSedZ5iyyysCMA4r57SKBon65BFsn5Pw2ZkWvHFV?cluster=devnet) at 20:31:30 UTC and [`CloseIndex`](https://explorer.solana.com/tx/3C4et5kQjcF99dnnk9zmRRQhyENNCgWcYEvjqNoc3PkoEBtCRaJTxtxtDPywuMkp4H95sMVN4Z1raw2xw6k4mQCP?cluster=devnet) at 20:31:31 UTC returned the rent. Index 9 is the one in the demo video: [`CreateIndex`](https://explorer.solana.com/tx/4wtX7H7mmsYZZFtQAJkexcSruhCtJ4T4GjSW8GttfNX75cgBPPhegSgPYr6oA53iLqzWXdW5zwq33FTBS5MN3Jv4?cluster=devnet) landed at 00:05:09 UTC on 15 Dec 2026 with the same fee and rent, both paid by the relayer, and the admin's [`RetireIndex`](https://explorer.solana.com/tx/cCHep7GyUY8xMUrMH34mQLX9VBJQTsxyX3HwWDhzWfWTzek7hTd3Y23xCTJr3gdjNGyKxhfmbRny1vFEZA5N7eh?cluster=devnet) at 00:12:56 UTC and [`CloseIndex`](https://explorer.solana.com/tx/3tPpmq1iDCiaAz46nAWvwxbxWnNieXyqKfV75qZm1rSAATtW8rZm5pqv4XbBNq3aUknkg5tUnP9GSJ386gD3agj5?cluster=devnet) at 00:12:57 UTC returned the rent. Read on 15 Dec 2026 at 00:13 UTC with `scripts/status.mjs` and `GET /api/relay`: the registry has counted 9 indices, 3 specs are open (2, 3 and 4), and the relayer holds 99,950,000 lamports. Five publishes have cost it 50,000 lamports in fees. The six price slots that indices 7, 8 and 9 used in turn still hold their last prices: see [How CoinGecko API is used](#how-coingecko-api-is-used).

## What is verified and what is not

### Verified on the live deployment, 14 and 15 Dec 2026

* The 18 steps above.
* The costs in [`docs/cost.md`](docs/cost.md): devnet's rent for each account, the relayer's and the reporter's balances before and after each transaction, and the CoinGecko budget the service reports.
* `slotMs` on `/status` was 10.004. The crank period follows from it: 800 slots for 8 seconds.
* A second depth pass, 12 hours after the first. All three indices were measured at 10:06:15 UTC and again at 22:06:15 UTC on 14 Dec 2026 (`asOf` on `/api/indices`, read at 18:28 UTC and at 22:30 UTC). The 12 hours are the difference between the two times. The running service does not report its interval yet.
* The first daily `Roll` of each index, on 15 Dec 2026. The service's reporter sent it as soon as each base was 24 hours old, and the rollup accepted it: index 2 at [09:09:51 UTC](https://explorer.solana.com/tx/2pLJYh8Y6zxa83kEWUAhvmXd2dVHLcJ5WQY6Vb4jYqQDkcBjZvWtg9p8CnQpD9564PFz7vvK2cLXtHSU67358CDr?cluster=custom&customUrl=https%3A%2F%2Fdevnet-as.magicblock.app), index 4 at [09:10:55 UTC](https://explorer.solana.com/tx/5kKX63TmcKTtWPpJghgZkZxsGkASVnFU41zMfri1Y8gmGGv6ca8eMJgUBH9h7M6hFhgmmuJZQUJL31WnFEn233Xp?cluster=custom&customUrl=https%3A%2F%2Fdevnet-as.magicblock.app) and index 3 at [09:19:51 UTC](https://explorer.solana.com/tx/3YWxtCLspr7BZNWHNHsPPqzX5o8jdZis85xd7p226d6mB82QzGkZojN8ZXub4DzT8NLN6swQTAw8WCtY9Rb2fTYV?cluster=custom&customUrl=https%3A%2F%2Fdevnet-as.magicblock.app). Each state's `base_time` moved from 14 Dec to that time, read from the rollup at 09:25 UTC, and the levels went on without a jump.

### Checked from this source tree, 14 Dec 2026

| Command | Result |
| --- | --- |
| `pnpm typecheck` | exit 0 |
| `pnpm test` | 112 tests in 13 files passed: the relay's checks, limits, replays and lost answers, the visitor places it reports, the Worker's routes and page policy, the publish flow, the rule form, categories, the basket analysis, the home table's count and share, the next-measurement line, attribution, the client against the program's ABI fixtures |
| `cargo test -p indexmath` | 35 passed |
| `cargo test -p depthmarkd` | 121 passed, 6 ignored (the network tests: 3 need a CoinGecko key, 1 asks Jupiter's public quote API, 2 read Solana's public mainnet RPC): the read API, the status with the depth schedule and the visitors' places, previews, admission and capacity, visitor expiry, the sweep, the slot-time and crank arithmetic, the budget plan, recovery after a wipe against a mock RPC |
| Fixture build, then `node scripts/smoke-app.mjs --demo` | 93 checks passed |
| Fixture build, then `pnpm test:browser` (headless Chrome) | passed, with the phone-width table: a symbol on one line, and the edge cue until the last column is in view |
| `python3 prepare.py` in `deploy/cloudflare` (the hosted build and its five shells) | exit 0 |
| Fixture build and hosted build, each followed by `bash scripts/check-bundle.sh` | no secret name and nothing shaped like a key |
| The six operator scripts as dry runs (the CI step) | exit 0 each |
| `bash scripts/secret-scan.sh` | exit 0 |

The program has not changed since 12 Dec 2026. Its LiteSVM suite (92 tests) was last run that day and is in the table further down.

### Not verified

* **Publishing with a wallet extension.** Nobody has published with Phantom, Solflare or Backpack. All five publishes up to 15 Dec 2026, 00:13 UTC (indices 5 to 9) used a Wallet Standard wallet that a script injected into headless Chrome. What is unproven is an extension signing a devnet transaction whose fee payer is another key. `docs/runbook.md` has the three-step test.
* **A visitor index living out its time-to-live.** Both test indices were retired within 11 minutes. The suspension at the end of the 48 hours has run in tests only. The sweep after a retirement did run on devnet: the state of index 6 was gone from the rollup by 11:00 UTC.
* **A full rollup restart.** Recovery after the rollup loses its pages has passed LiteSVM and mock RPC tests. MagicBlock's behaviour in a real restart is unobserved.
* **A day of operation.** The service has run for a little over a day, since 14 Dec 2026. The first daily `Roll` ran on 15 Dec 2026 between 09:09:51 and 09:19:51 UTC, one per index, a day and a second after each was seeded (see Verified above); more than one has not yet been seen. The weekly rebalance has not happened either: the first is due at the first depth pass after Monday 21 Dec 2026, 00:00 UTC.
* **Daily notes.** The note writer is in the repository and is not deployed.
* **Time from publish to active.** It was 7 seconds in the recorded run and 122 seconds for index 5. The cause of the longer one was not investigated.
* **The audit against an aggregator for today's tokens.** See the first limit below.

### Known limits

* **Depth is an estimate.** It leaves out fees and liquidity at private market makers. In the last audit (11 Dec 2026) it was within a factor of two of Jupiter's quote for 16 of 20 tokens; Jupiter gave no quote for one of the four others. [`docs/depth-audit.md`](docs/depth-audit.md) has the result and the command. The audit has not been run for the tokens the three indices hold today.
* **AI agents holds exactly its minimum of 5 tokens.** An index halts when fewer than its minimum have a fresh price, so one stale price halts it. Indices 2, 3 and 4 hold a price fresh for 120 seconds (`max_age_s` in their states, read from the rollup on 14 Dec 2026 at 16:53 UTC) and prices are posted every 60, so one missed post can be enough.
* **Stored weights can disagree with the latest measurement, and on AI agents they do.** Weights are set once a week; depth is measured more often. The weights of index 2 were written at 09:09:01 UTC on 14 Dec 2026 ([`SetWeights`](https://explorer.solana.com/tx/22qXiaX55fPr4yZEFbBfoUeWdN23u7XurTi1GMQNStcUzhHrb2cS18sS1pAX66oaBwAHuu5ksSpUtXiojYceAiqA?cluster=devnet)): VIRTUAL, ARC and PIPPIN at the 25% cap, CLAUDIA and SWARMS at 12.5% each. The measurement of 10:06:15 UTC ranks VIRTUAL last of the five and would give it the smallest weight. The table on the live page therefore shows a 25% sellable weight beside the lowest sellable value. Nothing is mismatched: the transaction carries exactly the weights the page prints. The page explains it: it gives the time the weights were set and the time of the measurement beside them, states the cap rule, and prints under each stored weight what it would be if set now. Loaded on 14 Dec 2026 at 18:33 UTC, it printed 10.85% under VIRTUAL's 25%, 21.26% under CLAUDIA's 12.5% and 17.89% under SWARMS's 12.5%. The rule explains the size of the change. A token at the cap beside two tokens that had just passed the $5,000 entry floor must have been measured above $10,000, which is more than three times the later figure. VIRTUAL's estimate rests on one pool measured from trades, the method that agreed least with Jupiter in the audit (`docs/depth-audit.md`). What the measurement of 09:09 UTC read token by token is not recorded anywhere: the service keeps only its latest measurement, in memory. So why CLAUDIA and SWARMS came out exactly equal cannot be reconstructed.
* **An estimate measured from trades can move by a factor of three within an hour**, as the case above shows. A pool walked on chain or valued by formula moves with its liquidity.
* **`maxPerCreator` is stored and not enforced.** The registry holds the value 3. The program does not check it.
* **Index ids are finite and `CreateIndex` is permissionless.** There are 8,191 ids and none is reused. The registry has counted 9 (`scripts/status.mjs`, 15 Dec 2026, 00:13 UTC). Anyone can use the rest up for fees alone. The service prices only the indices it admitted, so such indices cost it nothing, but the ids are gone. Fixing this needs a program upgrade.
* **The limits on sponsored publishing are small on purpose.** 5 a day, 2 per wallet, 2 visitor indices served at a time, each for 48 hours unless the operator ends it earlier. The per-wallet limit is not a security bound: wallets are free to make.
* **The count of free places on `/create` is read when the page opens, and the relay decides again later.** With no place free the page says so and offers no wallet and no Publish. The sentence it prints then is tested in `app/lib/places.test.ts`. The case was not seen on the live site, where both places were free. Two visitors can still read "1 free" at the same moment. The relay asks the service after it has the signed transaction, and the second visitor gets 409 "The service is pricing as many indices as it can" after signing. Nothing is published and nothing is charged.
* **Rent comes back to the relayer only when the operator runs `scripts/reclaim.mjs`.** Nothing runs it on a schedule.
* **A visitor's index is never re-measured or rebalanced.** It keeps the weights of its preview until it ends.
* **The 30-day chart is a backtest** of a set of weights over daily closes. It is not the on-chain level history. Levels start at 1,000 when an index is activated, which for the three persistent indices was 14 Dec 2026.
* **No `/embed` on the hosted site.** The route exists in the app and the Worker does not serve it.
* **Devnet only.** Nothing here has been deployed to or measured on mainnet. A public launch redistributes a derived index and needs an agreement with CoinGecko first.

### Earlier runs, 10 to 13 Dec 2026

On 13 December 2026, [Depthmark deployed on devnet](https://explorer.solana.com/tx/35d3XqbHNESBouY8QXAAbRshRkkJdtHMh8je69qthY1m3iqS2LZFkQ32WxX83fhwqHCWhAUyY52HSa4aFrHF7Ecq?cluster=devnet) after 91 deployment-specific checks. The downloaded binary matched the local build. On MagicBlock devnet-as a scripted lifecycle (`scripts/devnet-e2e.mjs`) passed 17 checks with five invented mints at controlled prices. The script [created index 1](https://explorer.solana.com/tx/5qitEgsbm4X2K8Upr5HMawtsmpVCh6hJC8vAzfn1irYzgRLrbHFzA1S5ZUy27JUw6LrvVUpXhe1V329ywJSyQpeQ?cluster=devnet), read the ephemeral level, [rebalanced it](https://explorer.solana.com/tx/5qRHt1p1emtsFGUV4UUiRYWZwba2x5RWZf8xM9zgNyNmu8fp4d6jmjv6JVkcgY5HwrHmi4tUZnQsbPAxRdtbTX8r?cluster=devnet), retired it and [closed it](https://explorer.solana.com/tx/4QJPjf1uQ3qYsFQYwpNLEjfcdoHgGLzjt56yyF1CJEWN27p7ykSFCo6NfNJfYqmNk2mB8RpyDoGcPKNDnK6UcCUT?cluster=devnet). It verified that the level page never existed on Solana. That was a rehearsal: index 1 is closed and is not one of the indices the site shows.

The following results come from local runs on 10 to 12 Dec 2026. The live data checks read public pool accounts and market APIs. Those local runs submitted no devnet or mainnet transactions. The local rollup uses `rollup-kit/scripts/local-rollup.sh`, a Solana test validator with MagicBlock's programs, `@magicblock-labs/ephemeral-validator` 2.0.3 and, for the crank tests, Hydra's runner.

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
| The depth method, capped weights and the rule language | `cargo test -p indexmath`, including simulated trade tapes with a 0.25% fee on which the regression recovers the depth within 10% |
| Concentrated pools valued from their liquidity on chain: Orca Whirlpools, Raydium CLMM and Meteora DLMM | `cargo test -p depthmarkd onchain`: 14 tests on 11 Dec, the walks against hand calculations, the decoders on fixtures in the real layouts with invented values, the real tick- and bin-array addresses, an RPC answering fewer accounts than asked refused rather than panicking; `-- --ignored the_sol_usdc`: the SOL/USDC pools of all three programs read from mainnet through the public RPC, decoded and walked |
| Live market data | The four `depthmarkd live` tests passed on 12 Dec. They cover CoinGecko coins, categories, DEX ids, markets, token and pool batches, trades, candles and one Jupiter quote. The tests retain no responses. |
| Comparing depth with Jupiter | 16 of 20 audited tokens within 2x on 11 Dec. [The result, the command and the model's limits](docs/depth-audit.md). |
| `/healthz` does not flap | It did: feed-kit's route answered 503 after 30 s without a landed post while the service posts once a minute, so a healthy reporter read as down for half of every minute. The service now builds feed-kit's router with the price age it gives the indices (three intervals since 14 Dec) and nests its API under it: `run::tests::health_holds_through_one_missed_price_tick` |

### What the local rollup measured

10 and 11 Dec 2026, local (see above), not devnet. The local rollup is configured at 50 ms a slot. `devnet-as` makes a slot about every 10 ms, so the slot counts below do not carry over to the deployment. From `scripts/local-e2e.mjs` and one exploratory run of the same calls on 10 Dec; on 11 Dec two runs at `1eb0e8c` (rollup-kit's crank start slot and cancel, `InitRegistry` by the upgrade authority, `@solana/kit` 8.6.0) and, late, three at `0c128ec` (every rollup-only account and crank at a nonce, on rollup-kit `6885d94`).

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
| `Roll`'s crank period | 86,400 s of 50 ms slots (1,728,000) lands up to two minutes either side of a day at the measured slot times. When early, `Roll` refuses (less than a day) and the runner parks the crank after 10 failures in about 13 s, so it does not roll again until a reseed schedules a new one. **Superseded on 14 Dec**: there is no `Roll` crank. The service sends `Roll` itself once a state's base is 24 hours old |

## Setup

Three ways in, shortest first.

**Use the live site.** Nothing to install: the links at the top.

**Run the web app on this machine.** Rust (stable), Node 24, pnpm 10 and, for the browser test, Chrome. Clone the two repositories into sibling directories, with the kit at the commit CI tests; the crates depend on rollup-kit by path and the client on its built `dist/`.

`pnpm install` in rollup-kit builds rollup-kit-web's `dist/`.

```sh
git clone https://github.com/Ansh-699/rollup-kit.git rollup-kit
git -C rollup-kit checkout 653b91a022e0a3da1eba3ff4c58be076f8f50b1f
git clone https://github.com/Ansh-699/depthmark.git depthmark
(cd rollup-kit && pnpm install)
cd depthmark && pnpm install
pnpm typecheck && pnpm test
```

Then the commands under [The fixture demo](#the-fixture-demo-sample-data). That build shows invented sectors and cannot sign. It is how the interface is tested without a key or a network; it is not the deployed site.

**Build and test everything.** Add rustfmt and clippy, and an Agave release that provides `cargo-build-sbf` (`toolchain/runtime.env` has the pins and what was used).

What the commands below do:

* `pnpm run build:program` builds `depthmark.so` and the consumer test program.
* The `npm i -g` line gets the real delegation program for the rollup tests (or put it at `target/deploy/dlp.so`).
* `pnpm run snapshot` runs the method on the fixture rule. The `audit` command runs its audit against fixture quotes.
* `scripts/secret-scan.sh` checks that there is no keypair, key or `.env` file in the tree. The web app's two builds, as CI runs them, are in the next section.
* The four lines after it run the scripts as dry runs: nothing is sent and no key file is read.
* `scripts/status.mjs` reads what is deployed from both layers, and only reads.
* From `mkdir -p target/e2e` on, the commands run one index's whole life on MagicBlock's own validators, on this machine. One local rollup runs at a time: the launcher, `local-rollup.sh`, waits for the lock in arrival order, wants 8.1 GB + 0.17 GB a minute + 0.3 GB free and stops at 0.3 GB. A run is under 2 minutes. The throwaway program key and the upgrade authority (`InitRegistry` takes only that key) stay in the ignored `target/`. `target/deploy` keeps the placeholder build the tests use. The last run is the same with a stranger who funds the old fixed addresses, and the address of each first nonce, before the accounts are made.

```sh
export CARGO_INCREMENTAL=0
export PATH="$HOME/.local/share/solana/install/active_release/bin:$PATH"
pnpm run build:program

npm i -g @magicblock-labs/ephemeral-validator@2.0.3

cargo test -p indexmath
REQUIRE_REAL_DLP=1 cargo test -p depthmark --features runtime-tests
cargo test -p depthmarkd
pnpm test && pnpm typecheck

pnpm run snapshot
cargo run -p depthmarkd -- audit --rule services/depthmarkd/fixtures/rule.sample.json \
    --fixtures services/depthmarkd/fixtures --quotes services/depthmarkd/fixtures/jupiter-quotes.sample.json --control

bash scripts/secret-scan.sh

pnpm run build:client && node scripts/init.mjs && node scripts/devnet-e2e.mjs && node scripts/local-e2e.mjs
node scripts/set-roles.mjs --reporter 11111111111111111111111111111111
node scripts/seed-indices.mjs
node scripts/reclaim.mjs --relayer 11111111111111111111111111111111

DEPTHMARK_PROGRAM_ID=4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb node scripts/status.mjs

mkdir -p target/e2e
solana-keygen new --no-bip39-passphrase --silent -o target/e2e/depthmark-keypair.json
solana-keygen new --no-bip39-passphrase --silent -o target/e2e/authority.json
ID=$(solana-keygen pubkey target/e2e/depthmark-keypair.json)
DEPTHMARK_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/depthmark/Cargo.toml --features bpf-entrypoint --sbf-out-dir target/e2e
../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/depthmark.so@target/e2e/authority.json" -- \
    node scripts/local-e2e.mjs --program "$ID" --authority target/e2e/authority.json --send
LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/depthmark.so@target/e2e/authority.json" -- \
    node scripts/local-e2e.mjs --program "$ID" --authority target/e2e/authority.json --send --require-crank
LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh "$ID=target/e2e/depthmark.so@target/e2e/authority.json" -- \
    node scripts/local-e2e.mjs --program "$ID" --authority target/e2e/authority.json --send --require-crank --squat
```

Expected test counts: 35 for `indexmath`, 92 for `depthmark` on 12 Dec, 121 for `depthmarkd` with 6 network tests ignored, and 112 for `pnpm test`. The launcher's exit codes: 73 or 74 means disk, 75 that it gave up waiting, 70 that a validator did not come up.

With a CoinGecko key (`COINGECKO_API_KEY`, `COINGECKO_PLAN=pro`; never committed): `cargo test -p depthmarkd live -- --ignored --test-threads=1` checks the response shapes, and the live audit is

```sh
cargo run -p depthmarkd -- audit --rule docs/audit-rules/solana-meme-coins.json --rule docs/audit-rules/ai-agents.json \
    --rule docs/audit-rules/xstocks-ecosystem.json --jupiter --universe 15 --control
```

which spends about 160 CoinGecko calls (`CG_MONTHLY_BUDGET` caps a run). `depthmarkd run` is the service and needs the depthmarkd section of `.env.example`; [`docs/runbook.md`](docs/runbook.md) says how it is deployed and operated, and how to run the journey against the live site.

After changing a layout, an error or an instruction: `pnpm run generate:fixtures`. `scripts/mutants.py` edits source files in place and rebuilds for each mutant: run it in a clean working tree (`python3 scripts/mutants.py <numbers>` for some).

## The fixture demo (sample data)

The web app has two builds. They are kept apart, and only the second is deployed.

| | Fixture demo | Hosted site |
| --- | --- | --- |
| Build setting | `NEXT_PUBLIC_DEMO=1` | `NEXT_PUBLIC_CLIENT_DATA=1`, set by `deploy/cloudflare/frontend.py` |
| Data | three invented sectors from `depthmarkd demo`: invented tokens, prices and pools | the chain and the live service |
| Chain | none. Levels are sample closes | Solana devnet and the rollup |
| Publishing | off. Nothing can be signed | through the relayer |
| Says so | a "Sample data" flag in the header, "(sample data)" after each name, "Invented prices and pools. Signing is disabled." in the footer | "Levels computed on MagicBlock devnet." in the footer |
| Where it runs | a developer's machine and CI | `https://depthmark.ansht.in` |

The fixture demo exists so that the interface can be tested and photographed the same way every time, without a key, a wallet or a network. `frontend.py` refuses to build the hosted site with `NEXT_PUBLIC_DEMO` set, and stops if a captured page carries the label "Sample data".

`depthmarkd demo` answers at `127.0.0.1:8788/api`. `pnpm test:browser` is Playwright with headless Chrome. With `DEPTHMARK_SCREENSHOTS=1` it also writes nine sample images to the ignored `target/screenshots/`.

```sh
cargo run -p depthmarkd -- demo &
NEXT_PUBLIC_DEMO=1 NEXT_PUBLIC_API_URL=http://127.0.0.1:8788 pnpm build:app
bash scripts/check-bundle.sh
pnpm start:app -p 3100 -H 127.0.0.1 &
for i in $(seq 600); do curl -fs http://127.0.0.1:8788/api/indices >/dev/null && break; sleep 1; done
for i in $(seq 30); do curl -fs http://127.0.0.1:3100/ >/dev/null && break; sleep 1; done
node scripts/smoke-app.mjs --demo --app http://127.0.0.1:3100 --api http://127.0.0.1:8788
pnpm test:browser
DEPTHMARK_SCREENSHOTS=1 pnpm test:browser
```

The two loops wait until each server answers. The first `cargo run` compiles `depthmarkd`, so the API's loop allows up to 10 minutes. The app's loop allows 30 seconds.

Its three sample sectors are AI agents (7 tokens), Cloud compute (6) and Data networks (5), at `http://127.0.0.1:3100/i/1` to `/i/3`. Shared tokens use the same mint and prices across sectors. The browser test walks them: sector selection, sorting and search, the chart windows by keyboard, venue and pool scenarios, pinning a preview and comparing rules, draft links, the script-free embed, and widths from 320 to 1336 px. The images in this README are not from the fixture demo.

The hosted build, as CI checks it:

```sh
NEXT_PUBLIC_CLIENT_DATA=1 NEXT_PUBLIC_API_URL= NEXT_PUBLIC_SITE_URL=https://depthmark.ansht.in \
NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID=4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb \
NEXT_PUBLIC_L1_RPC_URL=https://api.devnet.solana.com NEXT_PUBLIC_ER_RPC_URL=https://devnet-as.magicblock.app \
NEXT_PUBLIC_RELAYER=DfGZ1sSVUGdrXkTR3V2h6QYJq6S4YVmjD9cpskbAHF1r pnpm build:app
bash scripts/check-bundle.sh
```

[`deploy/cloudflare/README.md`](deploy/cloudflare/README.md) has the build that is deployed and its checks.

## Environment reference

[`.env.example`](.env.example) lists every variable by name, with the public values the devnet deployment uses in comments. No secret is in the repository.

| Section | Read by | Secrets among them |
| --- | --- | --- |
| depthmarkd | the service; on the VM from `/etc/longtail/depthmark.env` | `COINGECKO_API_KEY`, `SERVICE_TOKEN`, and the reporter's key file named by `REPORTER_KEYPAIR_FILE` |
| Scripts | `scripts/*.mjs`, beside their `--flags` | the admin's key file named by `KEYPAIR`, read only with `--send` |
| Worker | `workers/src`, from `deploy/cloudflare/wrangler.json` and wrangler secrets | `SERVICE_TOKEN`, `RELAYER_KEYPAIR_JSON` |
| Web app | `app/` at build time. All public | none |

## How CoinGecko API is used

CoinGecko is the only market data source. `depthmarkd` reads it through rollup-kit's `feed-kit` client (the key in a header, a per-minute and monthly call budget, retries with backoff, a `User-Agent`) and decodes the documents with feed-kit's decoders, whose field names its live tests check. The service refuses to start on a polling plan its budget cannot carry. The Worker and the browser never call CoinGecko.

| Endpoint | What for |
| --- | --- |
| `coins/categories/list` | the categories a visitor can pick on `/create`, asked for at most once in six hours |
| `coins/markets?category=` | the coins of a sector, with market cap and FDV: the universe and the cap-weighted twin |
| `coins/list?include_platform=true` | coin id to Solana mint |
| `onchain/networks/solana/tokens/multi/{mints}` | price (posted to the board once a minute), decimals, market cap and FDV |
| `onchain/networks/solana/tokens/{mint}/pools` | the pools each token trades in |
| `onchain/networks/solana/pools/multi/{pools}?include_composition=true` | each pool's quote side, age, volume and DEX |
| `onchain/networks/solana/pools/{pool}/trades` | the tape a concentrated pool's depth is measured from, where its liquidity cannot be read from chain |
| `onchain/networks/solana/pools/{pool}/ohlcv/day` | closes for the 30-day backtest |

**Sellable value** is the core of the product. CoinGecko says which pools a token trades in, how deep and old they are and what each token is worth; a constant-product pool is worth its quote side times `1 - sqrt(0.98)`, which is exact for `x * y = k`. A concentrated pool of Orca, Raydium CLMM or Meteora DLMM is read from Solana itself (its account and its tick or bin arrays, through a mainnet RPC, reads only) and walked from the current price to a 2% fall: what its liquidity pays out is its depth. Any other concentrated pool is measured from its last 300 trades: every change between two consecutive trade prices is fitted against the size of the two trades around it and the fee a change of side adds, and the fit gives the reserve the pool trades like. A token's sellable value at 2% is summed over its five deepest pools that are at least 72 hours old. `docs/architecture.md` has the derivation, and `docs/depth-audit.md` the check against Jupiter.

The budget: on 14 Dec 2026 the service reports a monthly allowance of 330,000 calls, 270,000 of them planned for its own polling and 60,000 left for previews, at 300 an hour. [`docs/cost.md`](docs/cost.md) shows how the plan is built.

CoinGecko's terms forbid keeping API data beyond a 24-hour cache. **Depthmark does not meet that everywhere.** This is what is kept, where and for how long, read from the program, the service and both ledgers on 14 Dec 2026.

| What | Where | How long it stays |
| --- | --- | --- |
| API responses | the service's memory, never on disk | 30 seconds for whatever sets prices or weights, up to 15 minutes for the documents a preview reuses, 6 hours for the category list. An index's latest depth measurement until the next one replaces it; the read API drops it after 23 hours. A preview's result 10 minutes, an admission 30 |
| Token prices | `TokenBoard` slots, rollup only | Overwritten once a minute while a served index holds the token. After that the slot keeps its mint and its **last price, with no time limit**. While the ended index still has a state (a suspended index, until the operator retires it) the slot stays held. Once the state is closed the slot is free to reuse, and it still keeps the price until the page has no empty slot left and the service names another token into it. The program zeroes a slot only when a new mint is written into it (`SetToken`); nothing clears a price on a timer |
| Base prices, drifted weights, base levels | `IndexState`, rollup only | Rewritten by `Roll` once the base is 24 hours old and every constituent has a fresh price, and by `Reseed` at a rebalance. So **24 hours, and longer** when a `Roll` is late or refused. A suspended index's state is not rolled and stays until the index is retired |
| Levels, averages, confidence | `LevelBoard` slots, rollup only | Overwritten about every 8 seconds for a served index. A suspended index's slot keeps its last level until its state is closed |
| Weights in basis points, both columns, and the list of constituents | `IndexSpec` on Solana | Until the next `SetWeights`: **at least 6 days** for a persistent index (`REBALANCE_INTERVAL`), and for the whole life of a visitor's index, which is never rebalanced. A suspended index keeps its last weights on record. Every `SetWeights` transaction also stays in the cluster's ledger history |
| Publish reservations, preview counts | the Worker's D1 database | No market data |
| Past levels | nowhere | The chart recomputes a backtest from fresh candles |

Both weight columns are computed from this data: the cap weights from CoinGecko market caps, the sellable weights from GeckoTerminal pool data and from mainnet pool accounts. They are Depthmark's own numbers, and they are also derived from CoinGecko's. Nothing is committed from the rollup to Solana: the program has no commit instruction and only the payer is delegated. Fixtures in this repository keep the real response shapes with invented values.

Two cases on devnet today. Board slots 0.38 to 0.43 hold the last prices of index 9, which was closed at 00:12:57 UTC on 15 Dec 2026. Indices 7 and 8 used the same six slots on 14 Dec. Read at 00:13 UTC on 15 Dec they were about one minute old, held by no index and not retired, and 101 of the page's 150 slots were empty, so nothing will write over them soon. The base prices of indices 2, 3 and 4 were rewritten by their first `Roll` between 09:09:51 and 09:19:51 UTC on 15 Dec 2026, when they turned 24 hours old, so a base price on devnet is at most a day old while the `Roll` keeps running.

So prices and base prices can sit in rollup accounts for longer than 24 hours, and weights derived from CoinGecko data sit on Solana for a week and in its ledger after that. On devnet, with test indices, this is what runs. A public launch needs an agreement with CoinGecko that covers a derived index and its weights on chain, or a second source for what is written on chain, and a sweep that clears the slots of indices that have ended. None of the three exists today.

Every page, card and chart that shows this data says "Data by CoinGecko API" (linked to coingecko.com/en/api) and "On-chain data provided by GeckoTerminal" (linked to geckoterminal.com); a test fails when a data page lacks it (`app/lib/attribution.test.ts`), and the API's answers carry the same line. A public launch redistributes a derived index and needs an agreement with CoinGecko first.

## How Solana is used

One Pinocchio program (`programs/depthmark`), 17 instructions, built on rollup-kit. It is deployed on Solana devnet in rollup mode with MagicBlock's `devnet-as` validator.

| Account | Where | Holds |
| --- | --- | --- |
| `Registry` | Solana | roles, pause flags, the validator (all zeros = local mode) |
| `IndexSpec` | Solana | creator, name, the rule as canonical JSON, up to 25 constituents with both weights, epoch |
| `Payer` | delegated | sponsors the rollup-only accounts and the cranks; topped up from Solana; keeps the nonce of every page |
| `TokenBoard` pages | rollup only | 150 token price slots a page, at `["board", page, nonce]` |
| `IndexState` | rollup only | base levels, base prices, drifted weights, its cranks' nonces; at `["state", id, nonce]` |
| `LevelBoard` pages | rollup only | 128 published levels a page, each slot also keeping its index's state nonce; at `["levels", page, nonce]` |

* A creator publishes a rule with `CreateIndex`. For a visitor the site's relayer is the fee and rent payer and the visitor's wallet signs as creator, so the wallet needs no SOL. The relayer signs nothing but that (rollup-kit's `decodeRelayRequest` and `coSign`, plus Depthmark's own check of the instruction), and only after the service has agreed to activate the index.
* A reporter sets weights with `SetWeights`: both columns must sum to exactly 10,000, every sellable weight under the index's cap, at least 6 days apart unless flagged as an emergency.
* The delegated payer is topped up in the rollup with MagicBlock's delegated lamports transfer: by `scripts/init.mjs` right after it is created, and by `depthmarkd` whenever its rollup balance falls under `PAYER_MIN_SOL`. Its balance is on the service's `/status`.
* In the rollup the reporter posts token prices in batches of up to 40 (`PostPrices`); each is checked on its own against a move cap, a confidence cap and its timestamp, and a refused post is flagged while the rest land.
* **Levels are computed on chain**, by `UpdateLevel`, which anyone (in practice a Hydra crank) may call: `level = base_level * sum(weight_i * price_i / base_price_i)`, for both weightings. Reporter load therefore grows with tokens, not with indices. A stale price keeps contributing its last value and widens the confidence; more than 10% stale weight marks the level degraded, more than 30% halts it at its last value.
* `Roll` (daily) and `Reseed` (at a rebalance) move the base without moving the level: continuity is enforced by the program, to the atom. `Roll` takes no signer; the service sends it once a state's base is 24 hours old.
* `ScheduleCrank` has Hydra run `UpdateLevel` for one index every 8 seconds of wall time. The service measures the rollup's slot time at startup and converts: 800 slots at the 10 ms `devnet-as` measures, 160 on the local rollup at 50 ms. The first run is one interval on. The payer sponsors the crank and is its authority: `CancelCrank` ends it and returns its rent. The service cancels a crank once a reseed replaces it or its index ends; left alone it would keep running, or fail until the crank runner parks it, with its rent locked.
* Nothing is committed from the rollup to Solana. The program has no commit instruction, and only the payer is delegated.
* Nobody can block what the rollup makes: every page, state and crank is made at a nonce the reporter picks at random for that transaction, which the transaction writes into the account's parent (the payer, the index's level slot, the state), and every reader finds the account through the parent. A stranger who funds an address on Solana before the rollup creates an account there could otherwise stop it for good. [`docs/architecture.md`](docs/architecture.md) has the table.
* `crates/depthmark-reader` is what a consumer program imports: it checks the owner, the page (at the nonce the payer keeps, so a consumer passes the payer too), the index id, halted, age and confidence before returning a level. The web app's index page reads the same account straight from the rollup with the TypeScript client.

Rent and fees on devnet are in [`docs/cost.md`](docs/cost.md). An IndexSpec's rent is 4,346,600 lamports there on 14 Dec 2026.

## Built from 1 Dec 2026

Everything in this repository was built between 9 and 14 December 2026. This submission is a source snapshot. The common rollup client is a separate dependency. Commit ids in these documents (`0c128ec`, `acfb2a0` and the like) are those of the development repository. The published snapshot does not carry that history, so they cannot be looked up there.

* 9 Dec: the depth maths, capped weights and the rule language; the program and its LiteSVM suites, the reader crate and a consumer program; the TypeScript client with Rust-written ABI fixtures; the service (snapshot, audit, reporter, rebalance, read API, loops); the Worker; the web app pages.
* 10 Dec, evening: the runs on the local rollup, and what they showed fixed: `ScheduleCrank`'s first run, `CancelCrank` with the payer as the cranks' authority, the service cancelling replaced cranks, `Roll`'s crank period.
* 10 Dec: the kit's round-2 additions adopted (decoders, relay helpers, crank scheduling); the payer top-up in the init script and the service; `scripts/local-e2e.mjs`; live shape tests; the live audit against Jupiter and depth method version 3; the web app installed, built and smoke-tested, with the attribution everywhere data is shown.
* 11 Dec: the kit's round-4 changes adopted (its crank start slot and cancel, refusals by error code, `InitRegistry` only by the upgrade authority, `@solana/kit` 8.6.0); `/healthz` no longer flaps; depth method version 4 (Orca, Raydium CLMM and Meteora DLMM pools read from chain) and the live audit re-run; the local rollup runs repeated at the new code.
* 11 Dec, late: the kit's round-5 changes adopted (feed-kit's status router with the service's own silence, a Jupiter client named as such); a LiteSVM test showed every rollup-only account and both cranks blockable by a stranger's lamports, and all of them moved to a nonce their parent keeps; the local rollup runs repeated, once with a stranger funding the old addresses.
* 12 Dec: page recovery with proof, eight-second reconciliation, a signing-free fixture demo, responsive charts, sector comparison, venue outage scenarios, reproducible rule links, and a note writer that is not deployed.
* 13 Dec: the program deployed and initialised on devnet; the scripted lifecycle on `devnet-as`; basket exit tests, the limiting token and the worst single venue outage. The site that day was a preview that estimated depth by one formula from a hand-picked list. It has been replaced.
* 14 Dec: the service hosted on a VM with its own reporter key, measuring the rollup's slot time and rolling without a crank; three persistent indices from CoinGecko categories seeded on devnet (ids 2, 3 and 4, created at 09:07 UTC); the site rebuilt to read the chain and the service; one Worker for the page shells, the proxy and the relay; publishing with a Wallet Standard wallet that holds no SOL, with admission by the service; operator scripts for roles, seeding, status and reclaim; the journey script and its run; these documents.

## Web app and Worker

`app/` is the App Router layout: `/` (the sellable share of the persistent indices, a backtest chart and the sortable index table), `/i/[slug]` (live level, two-line chart with the gap shaded, the basket exit test, venue outages, the weights stored on Solana, the rule), `/create` (rule form, preview, wallet connection, publish), `/token/[mint]` (pools and how each was measured), `/methodology`. `/embed/[id]` is a route handler in the app that the hosted Worker does not serve. The app builds with `next build --webpack`, which maps the client's `.js` imports to its `.ts` sources.

`workers/src` is the site's one Worker: captured page shells with a content security policy, a cached proxy to the service's read API, the preview route with its hourly limit, and the relay. Its entry and deployment are in `deploy/cloudflare`. `workers/src/notes.ts` and `workers/src/auth.ts` (a note writer and a Privy token check) are in the repository and the Worker's entry does not use them.

## Verification

`scripts/secret-scan.sh` checks that there is no keypair, key or `.env` file in tracked files or the tree. `deploy/cloudflare/verify.mjs` checks the deployed Worker against the live service.

```sh
bash scripts/secret-scan.sh
pnpm build:app && bash scripts/check-bundle.sh
node deploy/cloudflare/verify.mjs https://depthmark.ansht.in
```

`scripts/check-bundle.sh` greps the built app (`.next/static`, what browsers get, and `.next/server`) for the name of every secret (`COINGECKO_API_KEY`, `COINGECKO_PLAN`, `SERVICE_TOKEN`, `PRIVY_APP_SECRET`, `PRIVY_VERIFICATION_KEY`, `RELAYER_KEYPAIR_JSON`, `REPORTER_KEYPAIR_JSON`, `ANTHROPIC_API_KEY`, the `x-cg-*-api-key` headers) and for anything shaped like a key (a `CG-` key, an Anthropic key, a PEM private key, a 64-byte JSON array that is not all zeros), and exits 1 on any hit. On 14 Dec 2026 it found nothing in the fixture build or in the hosted build.

## Layout

```
programs/depthmark/      src/{lib,state,error,registry,spec,board,level}.rs   tests/{runtime_*,abi_fixtures}.rs
programs/consumer/       the test program that reads a level through the reader
crates/depthmark-reader/ no_std: the level board layout and the consumer's read
crates/indexmath/        depth.rs (sellable value, the tape regression, audit), weights.rs, rules.rs
services/depthmarkd/     src/{main,cg,chain,onchain,source,snapshot,jupiter,rebalance,reporter,history,http,admit,run,log,live}.rs   fixtures/   deploy/
clients/depthmark/       src/{constants,pda,accounts,instructions,errors}.ts   test/   fixtures/depthmark.json
workers/                 src/{index,pages,proxy,limits,relay,sponsor}.ts (deployed)  src/{notes,guard,auth}.ts (not deployed)   test/   migrations/0001_init.sql
deploy/cloudflare/       worker.mjs  wrangler.json  prepare.py  frontend.py  verify.mjs  README.md
app/                     page.tsx  i/[slug]  create  token/[mint]  methodology  embed/[id]  lib/  components/
scripts/                 deploy.mjs  init.mjs  set-roles.mjs  seed-indices.mjs  status.mjs  reclaim.mjs  real-journey.mjs  journey-lib.mjs
                         local-e2e.mjs  devnet-e2e.mjs  smoke-app.mjs  browser.mjs  check-bundle.sh  mutants.py  secret-scan.sh
docs/                    architecture.md  cost.md  depth-audit.md  runbook.md  audit-rules/  pinned-rules/  screenshots/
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
* `ScheduleCrank` schedules one crank a call (kind and nonce), for a set number of runs or forever, its first run one interval on (rollup-kit's `crank::schedule_at`). The payer is each crank's authority, and `CancelCrank` (not in the design) ends one through the kit's `crank::cancel`: in the rollup a wallet cannot. The service schedules only the `UpdateLevel` crank and sends `Roll` itself.
* **The service chooses which indices it keeps alive.** The program lets anyone create an index. The service prices the persistent ones and the visitors' indices it admitted, for a limited time, and leaves every other spec alone.
* Liquidity added in the last 72 hours is not subtracted: no CoinGecko endpoint lists liquidity events. Seasoning rests on pool age.
* The history endpoint is a backtest of the current weights, not past levels: those may not be stored.
* Depth is refreshed on a schedule of hours for the persistent indices (every 12 hours on the devnet deployment, as its CoinGecko plan implies), not every ten minutes: a pass over a 60-coin universe is planned at 300 calls. The price cross-check compares the feed with the deepest pool's price at each measurement.
* The live preview and reporter reject rules requesting `megafilter` or `checks` because the service cannot yet verify those filters.
* Previews need no sign-in. The Worker limits them to 12 an hour for one network address and the service to its preview allowance. Equivalent rules reuse one measurement for ten minutes. A publish is accepted only while such a measurement of its rule is on record, and that measurement supplies the first weights.
* Email sign-in through Privy and the daily notes are not part of the deployment.

### Private CI

GitHub Actions checks out [rollup-kit](https://github.com/Ansh-699/rollup-kit) as a sibling directory at `653b91a022e0a3da1eba3ff4c58be076f8f50b1f`. The repository secret `ROLLUP_KIT_SSH_KEY` holds a dedicated read-only key. Three jobs: `rust` (format, host tests, the SBF build, the LiteSVM suite, the sample snapshot and audit), `depthmarkd-release` (the binary the VM runs) and `typescript` (typecheck, tests, the fixture build with its smoke and browser tests, the hosted build with the bundle check, the scripts as dry runs). To reproduce locally, clone the kit beside this project, check out the pinned revision and run `pnpm install --frozen-lockfile` in the kit first.
