# Depthmark on Cloudflare

The Worker serves the three invented sectors and Next.js pages from the Linux demo. Its same-origin /api/preview endpoint runs the Rust selection and backtest in WebAssembly. Each request gets a fresh instance and a 16 KiB input limit. The Worker has no external API keys, wallet, RPC, transaction path, or database. Only /embed/1 through /embed/3 permit framing.

## Rebuild

Run from deploy/cloudflare on Linux x86-64 with Python 3, Rust stable, Node 24 and Chrome. Keep the sibling Depthmark f0667ef and rollup-kit 8ee6af9 checkouts, the project’s Playwright installation, the verified releases/depthmark-demo-linux-x64.zip and Wrangler 4.136.3 in place. The script checks the archive digest, replaces only the generated depthmark-demo/ and public/ folders, and runs the demo server briefly on loopback port 28923.

```sh
rustup target add wasm32-unknown-unknown
python3 prepare.py
WRANGLER_SEND_METRICS=false wrangler dev --local --port 8923 --config wrangler.json
```

In a second terminal run `node verify.mjs`. For the public deployment use `node verify.mjs https://depthmark.ansht.in`. Verification compares the native and WebAssembly results for all three indices, checks malformed inputs and navigates scenario controls in Chrome. The sample service stamps the rebuild time on its simulated publication metadata. Price history and calculations use the fixed sample clock.

The source files needed to rebuild are Cargo.toml, Cargo.lock, src/lib.rs, prepare.py, worker.mjs, verify.mjs and wrangler.json. The generated files are sample.json, the remaining src/*.rs files, target/, public/ and depthmark-demo/. Wrangler only needs worker.mjs, sample.json, target/wasm32-unknown-unknown/release/depthmark_preview.wasm, public/ and wrangler.json to package an existing build.


## Publish the preview

Run these commands from `deploy/cloudflare` after building and verifying the local site. Wrangler uses the authenticated Cloudflare account and provisions the custom domain with TLS. This Worker requires no secrets.

```sh
wrangler deploy --config wrangler.json --dry-run
wrangler deploy --config wrangler.json
node verify.mjs https://depthmark.ansht.in
```
