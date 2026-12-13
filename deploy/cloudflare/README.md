# Depthmark on Cloudflare

[Depthmark](https://depthmark.ansht.in) compares meme coins, Solana DeFi and xStocks. The public site is read-only. It uses current market data, including when the visitor changes the selection rule. The separate local demo uses fixtures.

## What the measurements mean

* `markets.json` lists the CoinGecko IDs and Solana mints for 28 tokens plus 60 monitored pool addresses. This curated watchlist covers part of each sector. It contains no prices.
* `feed.mjs` requests CoinGecko Pro market caps, USD prices and two batches of GeckoTerminal pool compositions. The Worker reads the opposite asset’s liquidity for each pool. It rejects token prices over ten minutes old at collection. The UI shows the oldest included token timestamp and drops snapshots after fifteen minutes.
* Rust compiled to WebAssembly applies the native service’s minimum volume, reserve, age, dispersion, eligibility and weight rules. Sellable value uses the quote reserve times `1 − √(1 − impact)`. This treats every pool as constant product. Concentrated pools can pay materially different amounts. New liquidity in old pools can count. Fees, private orders and individual tick ranges are excluded.
* Both backtests apply current weights to up to 30 actual daily USD closes from CoinGecko. Each point needs a midnight UTC observation for every constituent. The chart omits incomplete dates. Historical performance is hypothetical. Pinning a rule and changing another recalculates both from the same observation.
* The edge cache is shared by all routes at each location. Spot data lives for three minutes, closes for four hours. A cold location takes up to 31 upstream calls. A partial history retries only missing series. The client receives no provider credential. A failed market read returns an error and the UI offers a retry.

The Worker serves Next.js page shells, JSON and script-free embeds. Browser requests stay on this host. A POST to `/api/preview` accepts up to 16 KiB, with a maximum of 510 bytes per rule. The optional `pinned` rule uses the same restrictions as `rule`. The Worker accepts only a single known sector per rule. No input selects an upstream URL. The hosted build disables publishing and wallet access.

## Build and verify

Install Node 24, pnpm 10, Python 3, Chrome, Rust stable and Wrangler 4.136.3. Follow the project README for the sibling rollup-kit checkout and dependencies. Run these commands in `deploy/cloudflare` with port 3123 free. The build replaces generated files under `src/` and `public/`. Each page shell contains only layout and loading state.

```sh
rustup target add wasm32-unknown-unknown
python3 prepare.py
wrangler dev --local --port 8923 --config wrangler.json --env-file "$HOME/.config/depthmark/market.env"
```

The restricted local environment file needs only `COINGECKO_API_KEY` for the Pro API. Run `node verify.mjs` in a second terminal. It checks actual market responses, daily closes, embeds, invalid rules, navigation, simulated pool removal, stale quotes and recovery. Restart Wrangler after rebuilding the generated assets.

## Publish

Set `COINGECKO_API_KEY` as a Worker secret for `longtail-depthmark`. Deploy from this directory, preserving that secret. The Worker imports the app’s chart and attribution modules and the built WASM file. Only the generated `public/` directory is exposed as web assets.

```sh
wrangler deploy --config wrangler.json --dry-run
wrangler deploy --config wrangler.json --keep-vars
node verify.mjs https://depthmark.ansht.in
```
