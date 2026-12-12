# Depthmark on Cloudflare

The Worker serves the three invented sectors from the verified Linux demo and Next.js pages built from the current app/ source. Its same-origin /api/preview endpoint runs the Rust selection and backtest in WebAssembly. Each request gets a fresh instance and a 16 KiB input limit. The Worker has no external API keys, wallet, RPC, transaction path, or database. Only /embed/1 through /embed/3 permit framing.

## Rebuild

Run from deploy/cloudflare on Linux x86-64 with Python 3, Rust stable, Node 24 and Chrome. Install this project’s dependencies with pnpm 10. Keep the sibling rollup-kit 8ee6af9 checkout, the verified releases/depthmark-demo-linux-x64.zip and Wrangler 4.136.3 in place. The script checks the archive digest, replaces only the generated depthmark-demo/ and public/ folders, and runs the demo server on loopback port 28923. It builds the current frontend, scans the bundle, and captures the rendered routes and React payloads on loopback port 3123. Keep both ports free until capture completes. The Worker serves the local Geist fonts with its other static assets.

```sh
rustup target add wasm32-unknown-unknown
python3 prepare.py
WRANGLER_SEND_METRICS=false wrangler dev --local --port 8923 --config wrangler.json
```

In a second terminal run `node verify.mjs`. For the public deployment use `node verify.mjs https://depthmark.ansht.in`. Verification compares the native and WebAssembly results for all three indices, checks malformed inputs and navigates scenario controls in Chrome. The sample service stamps the rebuild time on its simulated publication metadata. Price history and calculations use the fixed sample clock.

The source files needed to rebuild are Cargo.toml, Cargo.lock, src/lib.rs, prepare.py, frontend.py, the app source, worker.mjs, verify.mjs and wrangler.json. The generated files are sample.json, the remaining src/*.rs files, target/, public/ and depthmark-demo/. Wrangler only needs worker.mjs, sample.json, target/wasm32-unknown-unknown/release/depthmark_preview.wasm, public/ and wrangler.json to package an existing build.


## Publish the preview

Run these commands from `deploy/cloudflare` after building and verifying the local site. Wrangler uses the authenticated Cloudflare account and provisions the custom domain with TLS. This Worker requires no secrets.

```sh
wrangler deploy --config wrangler.json --dry-run
wrangler deploy --config wrangler.json
node verify.mjs https://depthmark.ansht.in
```
