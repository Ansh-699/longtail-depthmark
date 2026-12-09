# Sample data

Every `*.sample.json` here is written by `make_samples.py`. **None of it was recorded from an API.** CoinGecko's onchain endpoints answer 401 without a key and no key was available in this round, so the files hold a made-up sector in the documented response shapes. The decoders in `src/cg.rs` have therefore only ever seen these shapes, not a live response.

The sector is nine Solana tokens and one coin that is not on Solana, chosen so that one snapshot goes through every branch of the depth method:

| Token | Pools | What it shows |
| --- | --- | --- |
| AAA | constant product, $2M quote side; concentrated, $300k that trades like $2.4M | a measured concentrated pool, 8 times what composition says |
| BBB | concentrated, 30 days old | a rule that asks for older pools drops it |
| CCC | constant product, no trades | falls back to composition |
| DDD | bin pool, $500k by composition that pays like $6k | composition 100 times too high; left out |
| EEE | constant product, 3 sells | too few sells, composition |
| FFF | no market cap (FDV stands in); a second pool 10 hours old | the flag, and a young pool not counted |
| GGG | concentrated, 3 sells | cannot be measured, not counted; left out |
| HHH, III | constant product against SOL and USDT | small caps that are easy to exit |

`jupiter-quotes.sample.json` is in Jupiter's quote shape and is likewise made up: each token's quotes are what a pool of its true depth would pay at four sizes. `depthmarkd audit` reads it.
