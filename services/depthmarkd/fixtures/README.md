# Sample data

Every `*.sample.json` here is written by `make_samples.py`. **None of it was recorded from an API**: the files hold a made-up sector in the response shapes the live API uses.

The sector is nine Solana tokens and one coin that is not on Solana, chosen so that one snapshot goes through every branch of the depth method. Every trade on a sample tape executes at the pool's average price with a 0.25% fee against the trader.

| Token | Pools | What it shows |
| --- | --- | --- |
| AAA | constant product, $2M quote side; concentrated, $300k that trades like $2.4M | the first valued by its quote side without its trades; the second measured from its tape at 8 times what composition says |
| BBB | concentrated, 30 days old | a rule that asks for older pools drops it |
| CCC | constant product, no trades | its quote side |
| DDD | bin pool, $500k by composition that trades like $6k | composition 100 times too high; measured, then left out |
| EEE | constant product, 3 sells | its quote side (its trades are read only for the control group) |
| FFF | no market cap (FDV stands in); a second pool 10 hours old | the flag, and a young pool not counted |
| GGG | concentrated, 9 trades | too short a tape to measure: not counted; left out |
| HHH, III | constant product against SOL and USDT | small caps that are easy to exit |

`token-pools.<mint>.sample.json` is each token's list of pools as `tokens/{mint}/pools` answers it (no composition: that comes from `pools-multi`). `jupiter-quotes.sample.json` is in Jupiter's quote shape and is likewise made up: each token's quotes are what a pool of its true depth would pay at four sizes. `depthmarkd audit --quotes` reads it.

The field names of every file were checked against the live API on 10 Dec 2026 (`cargo test -p depthmarkd live -- --ignored`); the values stay invented, because CoinGecko's terms do not allow its data to be stored.
