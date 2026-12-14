# Compare modeled depth with Jupiter

The Rust service can check a basket against live, read-only swap quotes. The hosted site shows the measurements of the same code, so the audit is the accuracy check behind the site's depth figures. It is a sample: it says nothing about a token it did not audit.

## Last result

11 Dec 2026, method version 4, the command below at commit `cb77d94`. Counts and ratios only: no CoinGecko or Jupiter figure is kept in this repository.

* 16 of 20 audited tokens were within 2x of Jupiter's quote. 19 could be compared; Jupiter gave no quote for one.
* By sector: meme coins 6 of 8, AI agents 3 of 4, xStocks 7 of 8.
* Over the 19 comparable tokens the median ratio of the aggregator's dollars to Depthmark's estimate was 1.08, and 10 were within 25%.
* The four not within 2x: one had no quote, two that are sold mostly through private market makers read low, and one read high because of the fees of its Meteora pairs.
* The run before it (10 Dec 2026, version 3, trades only) put 12 of 17 within 2x.

The audit has not been run again since, and not for the tokens the three persistent indices hold on 14 Dec 2026. The per-token table of that run was removed from this file on 13 Dec 2026.

## Reproduction

Load the service environment from a private file. Run from the repository root after installing `depthmarkd`. Use an API plan that supports the requested data, skip storage of responses and do not log credentials.

```sh
depthmarkd audit --rule docs/audit-rules/solana-meme-coins.json --rule docs/audit-rules/ai-agents.json \
    --rule docs/audit-rules/xstocks-ecosystem.json --jupiter --universe 15 --audit-tokens 8 --control
```

* Orca Whirlpools and Raydium CLMM pools walked on chain (`services/depthmarkd/src/onchain.rs`): from the current price through each initialized tick's liquidity to a 2% fall of the token's price; the quote paid out is the pool's sellable value.
* Meteora DLMM pairs walked too, bin by bin: the other token in the active bin and in every bin within 2% of it.
* A pool the chain does not answer for, or of any other program, keeps version 3's regression over its trades. Pool accounts came from Solana's public mainnet RPC (two batched reads a pass); CoinGecko took 161 calls a run (53, 33 and 75 for the three sectors, every eligible pool's trades read as well for the comparison columns); Jupiter 6 quotes a token.
* The yardstick is unchanged: Jupiter's dollars at 1.005% execution impact against a small reference sale, the impact that matches a 2% fall of spot in a constant-product pool.

## Interpreting a miss

A quoted route can aggregate liquidity outside the observed pools. Concentrated liquidity can be much deeper near the current price or disappear at a tick boundary. Private market makers, route changes and stale reference prices can move the estimate in either direction. Report unquoted tokens separately. Several observations in development missed the factor-of-two goal. Re-run the comparison for current results. No provider price or historical depth tables are bundled here.
