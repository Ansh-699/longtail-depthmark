# Compare modeled depth with Jupiter

The Rust service can check a basket against live, read-only swap quotes. The public Cloudflare reader uses a simpler constant-product estimate. A result from the Rust audit cannot be used as an accuracy claim for the website.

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
