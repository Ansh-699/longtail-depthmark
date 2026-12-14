# Sample data

`make_samples.py` generates the invented price, market, pool, trade and quote responses. `rule.sample.json` holds the starting selection rule. No market data here was recorded from an API.

The offline demo runs the rule over three overlapping categories. AI agents keeps the original nine Solana tokens and one non-Solana coin. Cloud compute uses AAA, CCC, EEE, HHH, GPU and CPU. Data networks uses CCC, FFF, III, ARC and MAP. The new tokens each have a constant-product pool with its own quote reserves and thirty daily closes. Tokens in multiple sectors share the exact same measurements. Category IDs beginning with `sample-` are local fixture names.


The original AI sector exercises every branch of the depth method in one snapshot. Every trade on a sample tape executes at the pool's average price with a 0.25% fee against the trader.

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

`coins-categories.sample.json` is the category list as `coins/categories/list` answers it: the three sample sectors and one empty category. `token-pools.<mint>.sample.json` is each token's list of pools as `tokens/{mint}/pools` answers it (no composition: that comes from `pools-multi`). `jupiter-quotes.sample.json` is in Jupiter's quote shape and is likewise made up: each token's quotes are what a pool of its true depth would pay at four sizes. `depthmarkd audit --quotes` reads it.

The field names of every file were checked against the live API on 10 Dec 2026 (`cargo test -p depthmarkd live -- --ignored`); the values stay invented, because CoinGecko's terms do not allow its data to be stored.
