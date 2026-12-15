# Depthmark on Cloudflare

[depthmark.ansht.in](https://depthmark.ansht.in) is one Worker, `longtail-depthmark`. It computes no market figure. Its code is `workers/src`; `worker.mjs` here is its entry.

| Route | What answers |
| --- | --- |
| `GET /`, `/create`, `/methodology`, `/docs`, `/i/<slug>-<id>`, `/token/<mint>` | A page shell captured from the Next.js build: layout and loading state only |
| `GET /api/indices`, `/api/index/{id}`, `/api/index/{id}/history`, `/api/token/{mint}`, `/api/categories` | The index service (`depthmarkd`) at `${DEPTHMARK_API_URL}/v1/...`, cacheable for 5 s (categories for an hour) |
| `POST /api/preview` | The service's `/v1/preview`, called with `SERVICE_TOKEN`. No login. 12 an hour per client: an IPv4 address or an IPv6 /64. Body up to 16 KiB, rule up to 510 bytes |
| `POST /api/relay` | A `CreateIndex` its creator signed. The relayer pays the fee and the rent |
| `GET /api/relay` | `{relayer, lamports, remainingToday, perWallet, perPublishLamports}`, and the service's places for visitors' indices: `visitorPlaces`, `visitorPlacesFree`, `visitorTtlS`, `visitorPlaceFreeAt`. The site reads it when `/create` opens, before any wallet is asked to sign |

The level on an index page does not pass through the Worker: the browser reads it from the MagicBlock rollup. The page policy lets the browser reach this host, `https://api.devnet.solana.com` and `https://devnet-as.magicblock.app`, and nothing else. There is no `/embed`: the Worker answers 404 for it.

On 14 Dec 2026 the deployment has the relayer's key, the database and the service token, so previews and publishing are open. The relayer is `DfGZ1sSVUGdrXkTR3V2h6QYJq6S4YVmjD9cpskbAHF1r`.

The Worker and the site were last deployed on 14 Dec 2026 at 23:06 UTC from commit `3ff44a7`, as version `7d5dc2bc-a20b-4f9d-9d3c-8e2a4b8d5b72`. The version before it, the one to roll back to, is `ffe6bc99-5a3c-4e79-b4ec-af6b1b4d333e`. `node verify.mjs https://depthmark.ansht.in` passed at 23:08 UTC, right after the deploy. The time, the commit, both version ids and the verifier's result are the operator's record and were not rechecked for this document.

## Two Solana endpoints

The browser and the Worker reach Solana devnet through different nodes.

* When publishing, the browser reads the registry and the status of its transaction from `https://api.devnet.solana.com`. `frontend.py` builds that address into the site and the page policy allows it.
* The Worker's `L1_RPC_URL` is `https://rpc.magicblock.app/devnet`. It reads the relayer's balance and the rent there and sends `CreateIndex` through it. The public Solana node refuses requests from Cloudflare Workers, and the project's Helius key is used up.

`ER_RPC_URL` is set in `wrangler.json` and the Worker does not read it today.

## The relay

The relayer signs one thing: a transaction that is exactly one `CreateIndex` of `DEPTHMARK_PROGRAM_ID`, with the relayer as fee and rent payer and a valid signature of the creator (`workers/src/relay.ts`). The creator's signature is the visitor's identity; there is no login.

`GET /api/relay` also asks the service's `/status` how many places it has for visitors' indices and how many are free (`placesOf`). A service that reports the counts gives them as they are; from an older one the Worker counts them from `maxLive`, `pinned`, `served` and `admitted`, without the two times. If the service does not answer in 5 seconds the four fields are absent and the rest of the answer stands. `/create` prints the count when it opens and offers no wallet and no Publish while no place is free. The check in step 5 below still decides: two visitors can read "1 free" at the same moment.

Before it pays, in this order (`workers/src/sponsor.ts`):

1. Reservations older than 150 s whose IndexSpec is not on Solana are deleted. They failed or never landed.
2. Another transaction for a spec that is reserved gets 409 `{"error": "rebuild"}`: the site builds it again with the next id. The same signed transaction again gets its signature back if it was sent, and 202 `{"spec"}` without one while the first request is still sending.
3. The wallet has had fewer than `RELAY_MAX_PER_WALLET` publishes and the day (UTC) fewer than `RELAY_MAX_PER_DAY`; otherwise 429. Wallets are free to make, so the per-wallet limit only stops one visitor taking the day's allowance. The daily limit and the relayer's balance bound the spend.
4. The relayer holds at least `RELAY_MIN_LAMPORTS`; otherwise 503 "Sponsor wallet is empty today".
5. The service admits the rule: `POST ${DEPTHMARK_API_URL}/v1/admit` with the decoded fields of the instruction. A refusal is passed on as 409 with the service's reason.
6. The spec is reserved in D1 in one statement that also enforces both limits. A send the node refuses frees the reservation and costs no allowance; the answer is a fixed sentence, not the node's.

The relayer's signature completes the transaction, so whoever holds it can land the transaction through any node. It leaves the Worker only once the publish is recorded as sent, and a sent publish is never deleted: it counts against both limits for good, also when the node's answer was lost and the transaction never landed. A reservation can still be deleted and is never answered with a signature. The co-signed bytes go to `L1_RPC_URL` and into no response.

Compute budget instructions other than a unit limit and a unit price are refused, and the price is capped at 10,000 micro-lamports a unit.

One publish takes the IndexSpec's rent, which returns when the index is closed, and 10,000 lamports for two signatures. `perPublishLamports` is that sum: the Worker asks the cluster for the rent of an IndexSpec's size (1,560 bytes) and keeps the answer for an hour. On devnet on 14 Dec 2026 it is 4,346,600 + 10,000 lamports. `docs/cost.md` has the cost per day.

## Configuration

Variables, in `wrangler.json`: `DEPTHMARK_API_URL`, `DEPTHMARK_PROGRAM_ID`, `L1_RPC_URL`, `ER_RPC_URL`, `RELAY_MAX_PER_DAY`, `RELAY_MAX_PER_WALLET`, `RELAY_MIN_LAMPORTS`, `PREVIEWS_PER_HOUR_PER_IP`.

Secrets, set with `wrangler secret put <NAME> --config wrangler.json` and never written to a file here:

* `SERVICE_TOKEN`: the same value the index service has. Needed for previews and for publishing.
* `RELAYER_KEYPAIR_JSON`: the relayer's key as a JSON array of 64 bytes. Needed for publishing.

D1 database `longtail-depthmark`, binding `DB`, holds two tables (`workers/migrations/0001_init.sql`). It stores no market data. It exists and `wrangler.json` names it.

| Table | Columns | Holds |
| --- | --- | --- |
| `relays` | `spec` (primary key), `identity`, `signature`, `created_at`, `state` | One row for each IndexSpec the relayer pays for. `identity` is `wallet:<creator>`. `state` is `inflight` while the transaction is being sent and `sent` once the node took it. A refused send deletes the row. A `sent` row is never deleted |
| `preview_hits` | `key` (primary key), `n`, `hour` | Previews one client made in one UTC hour. `key` is a SHA-256 of the client's network and the hour. Rows of past hours are deleted |

A new migration is applied with:

```sh
wrangler d1 migrations apply longtail-depthmark --remote --config wrangler.json
```

### A deployment without the relayer's key

This is not the state of the live site. Without `RELAYER_KEYPAIR_JSON` nothing can be published: pages and the `GET /api/*` reads work, and `GET /api/relay` and `POST /api/relay` answer 503 `{"error": "Publishing is not open yet."}`. Build the site with `NEXT_PUBLIC_RELAYER` unset, so it offers no publishing. Previews need only the database and `SERVICE_TOKEN`; without either, `POST /api/preview` answers 503 `{"error": "Previews are not open yet."}`.

## Build and verify

Install Node 24, pnpm 10, Python 3, Chrome and Wrangler 4.136.3. Follow the project README for the sibling rollup-kit checkout and dependencies. Run these in `deploy/cloudflare` with port 3123 free.

```sh
NEXT_PUBLIC_RELAYER=<relayer address> python3 prepare.py
wrangler deploy --config wrangler.json --dry-run
```

`prepare.py` builds the Next.js app and captures six shells (`/docs` among them, the one page that carries its own content) and the static files into `public/`. It sets every public setting itself: the program id comes from `wrangler.json`, the browser's RPC endpoints are `https://api.devnet.solana.com` and `https://devnet-as.magicblock.app`, and `/api` is same-origin. Only `NEXT_PUBLIC_RELAYER` is read from the environment. The build stops if `NEXT_PUBLIC_DEMO` or `NEXT_PUBLIC_MARKET_DATA` is set, or if a shell lacks the CoinGecko attribution or carries a label of the fixture demo or the retired reserve estimator. Wrangler bundles `workers/src`; nothing else is compiled.

## Publish

```sh
wrangler deploy --config wrangler.json --keep-vars
node verify.mjs https://depthmark.ansht.in
```

`verify.mjs` sends three POSTs that are refused by design and change nothing (a `POST /api/indices`, a preview that is not JSON, and in `--read-only` mode an empty relay body). It checks the deployed Worker against the live service: every served index has on-chain weights, an IndexSpec address and a level updated within 120 s; each page shows the CoinGecko attribution, none of the words `sample`, `invented`, `read-only` or `reserve estimate`, and requests nothing outside this host and the two RPC endpoints; `GET /api/relay` names a relayer, a cost per publish equal to the rent the cluster reports plus two signatures, and a count of the visitor places; no page says "next pass", the home page names a next measurement exactly when the service plans one, and `/create` says whether a visitor place is free. For a deployment without the relayer's key run `node verify.mjs https://depthmark.ansht.in --read-only`, which expects the relay to answer 503 instead. In both modes previews may be open or closed.

The `COINGECKO_API_KEY` secret of the earlier build is no longer read by this Worker and can be deleted from it.
