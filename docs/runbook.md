# Runbook

How the devnet deployment is laid out and operated. Every script that can send a transaction is a dry run until given `--send`, and `--send` refuses any cluster but Solana devnet.

## What is deployed (14 Dec 2026)

| Piece | Where | Check |
| --- | --- | --- |
| Program `4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb` | Solana devnet, rollup mode, validator `MAS1Dt9qreoRMQ14YQuhg8UTZMMzDdKhmkZMECCzk57` (MagicBlock `devnet-as`) | `node scripts/status.mjs` |
| Registry `EhV8LGu8KvaRMnZgJsAGGfUGozudrEbX9qnUtWhnduJh` | Solana devnet | same |
| Payer `B5BhmSa8UK32sSzZf7ivS7pmRCbLWoYZTtr6nJfBoGXE` | delegated; pays rollup rent | `payer` on `/status` |
| Persistent indices 2 (AI agents), 3 (Solana meme coins), 4 (xStocks) | IndexSpecs on Solana, levels in the rollup | `https://depthmark.ansht.in/api/indices` |
| `depthmarkd` | a VM, systemd unit `longtail-depthmarkd`, `127.0.0.1:8802`, public as `https://api.ansht.in/depthmark` through Caddy | `curl -fsS https://api.ansht.in/depthmark/status` |
| Worker `longtail-depthmark` | Cloudflare, `https://depthmark.ansht.in`, D1 database `longtail-depthmark` | `node deploy/cloudflare/verify.mjs https://depthmark.ansht.in` |

Keys and where each lives. None is in the repository.

| Key | Address | Lives | Signs |
| --- | --- | --- | --- |
| Admin (also the program's upgrade authority) | `A5sV4PkkVM4gm3rejACvKFgxEMmj8ouGsffSKT5qYVc8` | the operator's machine only, never the VM | `SetRoles`, the persistent indices' `CreateIndex`, `RetireIndex`, `CloseIndex` |
| Reporter | `dSjk7nEME1LPchHL7EsqgNdaAw7YKpEej83PJuyX9v1` | the VM, `/etc/longtail/depthmark/reporter.json`, mode 0600, owner `longtail` (`REPORTER_KEYPAIR_FILE`) | `SetWeights` on Solana; prices, reseeds, the crank and `Roll` in the rollup; the payer's top-ups |
| Relayer | `DfGZ1sSVUGdrXkTR3V2h6QYJq6S4YVmjD9cpskbAHF1r` | the Worker secret `RELAYER_KEYPAIR_JSON` | a visitor's `CreateIndex` as fee and rent payer, nothing else |

`bash scripts/secret-scan.sh` before every commit.

## Before anything

* Build the program with its real id, which `build.rs` compiles in: `DEPTHMARK_PROGRAM_ID=<id> cargo build-sbf --manifest-path programs/depthmark/Cargo.toml --features bpf-entrypoint --sbf-out-dir target/deploy`.
* Run the suites (README, "Setup") against that build, with `REQUIRE_REAL_DLP=1`.
* `pnpm run build:client`: the scripts import the client's built `dist/`.

## Rehearse on a local rollup

```sh
ID=$(solana-keygen pubkey <a throwaway keypair>)
DEPTHMARK_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/depthmark/Cargo.toml --features bpf-entrypoint --sbf-out-dir <dir>
../rollup-kit/scripts/local-rollup.sh "$ID=<dir>/depthmark.so@<authority keypair>" -- \
    node scripts/local-e2e.mjs --program "$ID" --authority <authority keypair> --send
```

The program is loaded as upgradeable with another throwaway keypair as its upgrade authority, the only key `InitRegistry` accepts; the script signs as it.

`local-rollup.sh` needs fixed ports (8899, 7799), so one run at a time on a machine: a second caller waits on its lock, in the order callers came (exit 75 if it gives up). It wants 8.1 GB free for the rollup's ledger plus 0.17 GB a minute of the run and a 0.3 GB floor (`LOCAL_ROLLUP_MINUTES`, default 2: this script takes under a minute or two once it holds the lock): it exits 73 without starting when the disk has less, 74 when free space falls under the floor during the run, and 70 when a validator or helper does not come up. Those four are the launcher's outcomes, not failed checks. The script exits 1 on any failed check. With the two validators alone it runs 52 checks; with Hydra's crank runner (`LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh ... --send --require-crank`) 55, adding that the crank runs `UpdateLevel` by itself once an interval and that the crank a rebalance replaced stops. Without the runner, the run that a crank would make is sent by hand. `--squat` adds a stranger who funds every address the program used before the nonces and, before each page, the state and the first crank are made, the address of the nonce about to be sent (78 checks with the runner): each such make must be refused with `AddressTaken` and succeed at the next nonce, and nothing may be made at an old address. All three passed on 11 Dec 2026, late, at `0c128ec` (47 and 50 checks earlier that day, before the nonces); what they measured is in the README. The local rollup makes a slot every 50 ms. `devnet-as` makes one about every 10 ms.

`scripts/devnet-e2e.mjs` is a second rehearsal, for a dedicated devnet deployment with `depthmarkd` stopped. Do not send it against the live deployment: it spends an index id for good and posts invented prices for invented mints to board slots 100 to 104.

## The journey against the live deployment

`scripts/real-journey.mjs` checks what is deployed. Nothing is mocked.

```sh
pnpm run build:client
# Steps 1 to 8: RPC and HTTP reads only. No browser, no wallet, no key, nothing sent.
node scripts/real-journey.mjs --program 4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb --pinned 2,3,4 \
    --l1 https://rpc.magicblock.app/devnet --only chain --out <chain.json>
# Steps 9 to 18: headless Chrome on the site. This publishes one index.
node scripts/real-journey.mjs --program 4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb --pinned 2,3,4 \
    --l1 https://rpc.magicblock.app/devnet --only browser --out <browser.json>
```

* The browser part makes a keypair that holds 0 SOL, never writes it to disk, and offers it to the page as a Wallet Standard wallet named "Journey Wallet". The page asks it to sign; the site's relay sends.
* It uses one of the day's 5 sponsored publishes and one of the 2 visitor places, and locks the IndexSpec's rent of the relayer until the index is closed. Reclaim it afterwards (below), or pass `--reclaim --keypair <admin>` to have step 19 do it.
* Each step prints PASS or FAIL. The first failed step ends the run and the exit code is 1. `--out` writes the evidence as JSON with an explorer URL for every address and signature.

The README records the run of 14 Dec 2026.

## Deploy and initialise

```sh
node scripts/deploy.mjs --program-keypair <file> --keypair <admin> --l1 <rpc> --send
DEPTHMARK_PROGRAM_ID=<id> node scripts/init.mjs --validator <rollup validator> --reporter <reporter address> \
    --keypair <admin> --l1 <rpc> --er <rollup rpc> --send
```

`InitRegistry` takes only the program's upgrade authority (the program checks its ProgramData account), so `--keypair` must be the key that deployed it, unless the authority was handed on; nobody else can initialise a fresh deploy first. In rollup mode it creates and delegates the payer, tops it up in the rollup (`--topup-lamports`, default 0.1 SOL) and waits until the lamports are there, then creates board page 0 and level page 0, each at a fresh nonce the payer keeps (a nonce whose address someone funded is refused with `AddressTaken`, 0x6b0a, and the next is tried), and prints their addresses as the payer's nonces give them. Without `--validator` everything stays on Solana (local mode).

Both were done on 13 Dec 2026 for the devnet deployment. `init.mjs` is not run again.

## Roles, persistent indices, status and reclaim

Four operator scripts. Like the others they take `--l1`, `--er`, `--keypair` and `DEPTHMARK_PROGRAM_ID` and are dry runs until given `--send`. A dry run reads only public state (nothing at all with the placeholder program id) and no key file.

```sh
export DEPTHMARK_PROGRAM_ID=4n32ENpsAYucUnNH61Gq7Xuac2tde23iZ9f1rUZkcpvb
node scripts/status.mjs
node scripts/set-roles.mjs --reporter <reporter address> --keypair <admin> --send
node scripts/seed-indices.mjs --keypair <admin> --send
node scripts/reclaim.mjs --relayer DfGZ1sSVUGdrXkTR3V2h6QYJq6S4YVmjD9cpskbAHF1r --api https://api.ansht.in/depthmark --keypair <admin>
```

* `status.mjs` only reads and has no `--send`. It prints the registry, the payer's balance in the rollup, the pages the payer keeps, every open spec (id, status, epoch, n, creator, payer), every level slot (level, seq, age) and every named board slot (mint, price, age, refs, flags). Its warnings: a board slot that is not retired although no open spec holds its mint, a level slot whose spec is retired or closed (the service's sweep has not reached it), an admin that is also a reporter. It also says how many of the five invented mints of `devnet-e2e.mjs` are still on the board. Run it before and after each of the steps below.
* `set-roles.mjs --reporter <addr> [--reporter2 <addr>] [--guardian <addr>] [--new-admin <addr>]`: one `SetRoles`, signed by the registry's admin. `SetRoles` overwrites the guardian, both reporter slots and `max_per_creator` together, so the script reads the registry first and sends back every field it was not asked to change; `none` unsets a reporter slot or the guardian. It prints the registry before and after and stops if the keypair is not the admin. The service's reporter is a key of its own (`reporter.json`, made for the VM); the admin key never goes to the VM, and `--new-admin` hands the admin role on for good. `max_per_creator` is stored and the program does not enforce it.
* `seed-indices.mjs [--rules <dir>] [--names "<file stem>=<name>,..."]`: one `CreateIndex` per rule file of `docs/pinned-rules` (three canonical rules; their CoinGecko category ids `solana-meme-coins`, `xstocks-ecosystem` and `ai-agents` were checked against `coins/categories/list` on 14 Dec 2026), with the keypair as payer and creator, so the admin can retire them and gets the rent back (4,346,600 lamports each on devnet on 14 Dec 2026; the cluster sets it). A rule that a spec which is not retired already holds is skipped, and the line says who created and paid for that spec: `CreateIndex` is open to anyone. It prints each id, spec address and signature, then the `PINNED_INDEX_IDS=` line for the service's env file; restart the service after setting it. On devnet this made ids 2, 3 and 4.
* `reclaim.mjs --relayer <addr> [--api <url>] [--ids 5,6] [--older-than-hours 48]`: returns the rent of visitor indices to the relayer with `RetireIndex` and `CloseIndex` on Solana. It touches only a spec whose on-chain `payer` is `--relayer` (the persistent indices are paid by the admin, so they never match) and that is at least `--older-than-hours` old (a spec already retired is closed whatever its age); with `--api` it also refuses every id that the service's `/status` lists as pinned or served, and stops if that answer lists neither. It sends nothing in the rollup: the service cancels the crank and closes the state of a retired or closed spec. **`RetireIndex` is final.** Read the dry run first: it lists each spec it would retire with id, creator, payer, status and age, and each one it leaves alone with the reason. With `--send` (the admin's keypair) it prints the lamports returned per index and the relayer's balance before and after.

Nothing runs `reclaim.mjs` on a schedule. Run it when `GET https://depthmark.ansht.in/api/relay` shows `lamports` near 20,000,000, the floor under which the relay stops paying, or when the two visitor places are held by indices nobody needs. A visitor index inside its time-to-live is listed as served, so with `--api` it is left alone. To end one early, name it with `--ids`, set `--older-than-hours 0` and leave `--api` out.

## The service

`depthmarkd run` is the service. `depthmarkd demo` serves invented sectors for the fixture demo, without a key, a wallet or a chain.

```sh
depthmarkd run          # every variable in .env.example's depthmarkd section
```

At startup it checks that the registry names a nonzero validator and that the rollup RPC returns that identity from `getIdentity`, that the rollup endpoint is not one of the two Solana endpoints, and that the CoinGecko budget carries the polling plan. A mismatch stops it before it polls, funds or posts. It then measures the rollup's slot time with two `getSlot` calls 10 s apart (unless `ER_SLOT_MS` is set) and reports it as `slotMs` on `/status`: 10.004 ms on 14 Dec 2026.

Three loops:

* **Prices**, every `PRICE_EVERY_S` (default 60 s): one `tokens/multi` call for every 30 distinct tokens of the served indices, posted to the rollup with `PostPrices`. Each `Reseed` tells an index to hold a price fresh for three intervals (180 s), and the index keeps that value until its next reseed. Indices 2, 3 and 4 were seeded on 14 Dec 2026 with 120 s (`max_age_s` in their states, read from the rollup at 11:07 UTC) and hold it until their next weekly rebalance. The same tick reads the payer's and the reporter's balances.
* **Depth**, every `DEPTH_EVERY_S`: each persistent index is measured again, planned at 300 CoinGecko calls an index. The devnet deployment runs a pass every 43,200 s (12 hours), which is what its CoinGecko plan on `/status` implies (`docs/cost.md`); where the variable is unset the service uses 7,200 s. The first pass starts when the service starts, so a restart moves the schedule. The service reports the interval and the start of its next pass on `/status` (`depthEveryS`, `nextDepthAt`) and gives each persistent index its `nextDepthAt`. The pages print that time and never work one out. New weights go to Solana when they are due: the first set, the weekly set (the first pass after Monday 00:00 UTC and at least 6 days after the last), or an emergency set without a token whose price has been stale for 30 minutes. Visitor indices are not measured again.
* **Reconcile**, every 8 s, without CoinGecko calls: board slots for new tokens, index states, reseeds, the crank, `Roll`, visitors' drafts, expiry and the sweep.

What the reconcile loop does for each kind of index:

* **A persistent index** (`PINNED_INDEX_IDS`) is always served unless its spec is retired.
* **A visitor's draft** is activated from the snapshot `POST /v1/admit` kept for its rule and creator. The admission lasts 30 minutes. A draft without one is left alone, with one exception: a draft whose `payer` is `SPONSOR_ADDRESS` is measured once by the service, so a relayer-paid draft is not stranded by a restart.
* **A visitor's index** is served for `VISITOR_TTL_S` from its creation (default 172,800 s) while fewer than `MAX_LIVE_INDICES` (default 5, persistent ones included) are served. First come, first served: nothing displaces an older index. It keeps the weights it was activated with.
* **At the end of its time** the service suspends it with a `SetWeights` that carries no constituents, and cancels its crank. Its state still holds its board slots until its spec is retired.
* **The sweep.** For a retired spec, persistent or not, and for a state whose spec was closed, the service cancels the cranks and then sends `CloseState`. That frees the board slots and clears the level slot. `scripts/status.mjs` warns about a level slot the sweep has not reached yet.

Cranks: each served index has one Hydra crank that runs `UpdateLevel` every `round(8000 / slotMs)` slots, which is 800 slots on `devnet-as`. The payer sponsors it and is its authority, so only `CancelCrank` (a reporter) can end one. After each reseed the service schedules a fresh crank at a random nonce the state keeps and cancels the one it replaced. If a level falls behind, the reconcile loop sends `UpdateLevel` itself. There is no `Roll` crank: the loop sends `Roll` once a state's base is 24 hours old and every constituent has a fresh price. A `Roll` crank left by an earlier version of the service is cancelled.

Rollup accounts: the service finds every page, state and crank through the nonce its parent keeps (the payer for the pages, the level slot for a state, the state for its cranks; `docs/architecture.md`) and makes each one it needs at a fresh random nonce. A make that fails (`AddressTaken` included) is tried again on the next pass at another nonce.

Routes, behind Caddy at `https://api.ansht.in/depthmark`:

| Route | |
| --- | --- |
| `GET /status` | `served`, `pinned`, `waiting` (drafts and what each waits for), `maxLive`, `freeBoardSlots`, `admitted`, `visitorPlaces` and `visitorPlacesFree` (counted as `/v1/admit` counts them), `visitorTtlS`, `visitorPlaceFreeAt` (when the oldest served visitor index reaches its time), `depthEveryS`, `nextDepthAt`, `preview` (calls allowed and used), `budget`, `lastLanded`, `lastError`, `payer` (rollup balance, minimum, `low`), `reporter`, `reporterLamports`, `slotMs` |
| `GET /healthz` | 503 once no price post has landed for three price intervals (180 s by default). Before the first post it counts from the start, so a service with nothing on its board answers 503 |
| `GET /v1/indices`, `/v1/index/{id}`, `/v1/index/{id}/history`, `/v1/token/{mint}`, `/v1/categories` | the read API the Worker proxies as `/api/...` |
| `POST /v1/preview` | measures a rule. Needs `Authorization: Bearer SERVICE_TOKEN` |
| `POST /v1/admit` | the relay's question before it pays: will the service activate this `CreateIndex`? Needs the same token. Body: `minN`, `topN`, `capBps`, `impactBps`, `name`, `rule`, `creator`, `payer`. Answers `{ok: true, expiresAt}`, or 409 with a reason: the parameters do not match the rule, no recent preview of the rule is on record, the rule selects too few tokens, the served set is full, or the price board has no room |

Pool accounts: a depth pass reads Orca, Raydium CLMM and Meteora DLMM pools from `POOLS_RPC_URL` (a mainnet RPC, reads only; Solana's public endpoint when unset). If that read fails the pass says so in its notes and measures those pools from their trades instead.

The CoinGecko budget and what the live service plans are in `docs/cost.md`.

## More places for visitors

Two visitor indices are served at a time, each for 48 hours. Four settings decide that. Change the first two in `/etc/longtail/depthmark.env` on the VM and restart the unit (`systemctl restart longtail-depthmarkd`; a restart forgets previews and admissions, and starts a depth pass). Change the last two in `deploy/cloudflare/wrangler.json` and deploy the Worker.

| Setting | Where | Value on 14 Dec 2026 | Does |
| --- | --- | --- | --- |
| `MAX_LIVE_INDICES` | the service's env file | 5 (`maxLive` on `/status`) | Indices served at once, the 3 persistent ones included: 2 visitor places |
| `VISITOR_TTL_S` | the service's env file | not read from the VM; the example and the default are 172,800 (48 hours). A service built from commit `5cfdbec` or later reports it as `visitorTtlS` on `/status` | How long a visitor's index holds its place |
| `RELAY_MAX_PER_DAY` | `wrangler.json`, `vars` | 5 | Sponsored publishes in one UTC day |
| `RELAY_MAX_PER_WALLET` | `wrangler.json`, `vars` | 2 | Sponsored publishes of one wallet, for good |

* A sixth served index (a third visitor place) adds nothing to the CoinGecko plan. A seventh adds 43,200 calls in 30 days and leaves previews 16,800. An eighth does not fit the 330,000 allowance and the service refuses to start. The table is in `docs/cost.md`, "One more visitor place".
* A shorter `VISITOR_TTL_S` turns the same places over faster and costs nothing: 21,600 gives a visitor's index 6 hours. The site prints the duration the service reports.
* Every publish locks 4,346,600 lamports of the relayer's until `reclaim.mjs` closes the index. At 99,970,000 lamports the relayer pays for 19 before the relay stops.
* To free a place now, end a visitor index early with `reclaim.mjs --ids <id> --older-than-hours 0` and no `--api` (above).

## Publishing with a wallet extension: not tried yet

Every publish so far used a wallet that a script injected into headless Chrome. Before the result is claimed, one person runs this once for each of Phantom, Solflare and Backpack, on a desktop browser:

1. Set the wallet's network to Solana devnet (in Phantom the switch is under Settings, Developer Settings). Use an account that holds 0 SOL. Open `https://depthmark.ansht.in/create`.
2. Choose a category, select "Preview rule", wait for the tokens, select the wallet under "Connect wallet", type a name and select "Publish". The wallet must show one transaction to sign, with a fee payer that is not the wallet (`DfGZ1sSV…AHF1r`), and must not ask for SOL.
3. Wait for "Confirmed on Solana devnet as index N" and "Open the live index". Open the transaction link: fee payer the relayer, signer the wallet. Then write the wallet's name, the index id, the signature and the UTC time into the README under "Not verified", or the wallet's exact error if it refused.

Each success uses one of the day's 5 sponsored publishes and one visitor place for 48 hours. Free the place afterwards with `reclaim.mjs --ids <id> --older-than-hours 0`. If a wallet refuses to sign a transaction it does not pay for, name the wallets that work beside "Connect wallet" in `app/components/publish-panel.tsx`.

## Install on the VM

The VM is x86_64, Ubuntu 24.04 (glibc 2.39) and also hosts unrelated production sites: these steps add one binary, one env file, one key file, one systemd unit and one Caddy route, and change nothing else. Nothing is compiled there. The CI job `depthmarkd-release` builds the binary on `ubuntu-24.04` and uploads the artifact `depthmarkd-linux-x86_64`: `depthmarkd`, `depthmarkd.sha256` and the three files of `services/depthmarkd/deploy`.

On the operator machine:

```sh
gh run download <run-id> -R <owner>/depthmark -n depthmarkd-linux-x86_64 -D depthmarkd-linux-x86_64
(cd depthmarkd-linux-x86_64 && sha256sum -c depthmarkd.sha256)
scp -r depthmarkd-linux-x86_64 <vm>:
```

On the VM, as root, from that directory. The steps assume the `longtail` user and group exist (`id longtail`) and that nothing listens on 8802 (`ss -ltn | grep 8802` prints nothing); they do not create the account. `mkdir -p` leaves a directory that is already there as it is.

```sh
mkdir -p /opt/longtail /etc/longtail
install -d -o root -g longtail -m 0750 /opt/longtail/depthmark /etc/longtail/depthmark
install -o root -g longtail -m 0750 depthmarkd /opt/longtail/depthmark/depthmarkd
install -o root -g longtail -m 0640 depthmark.env.example /etc/longtail/depthmark.env
install -o longtail -g longtail -m 0600 <reporter.json> /etc/longtail/depthmark/reporter.json
install -o root -g root -m 0644 longtail-depthmarkd.service /etc/systemd/system/longtail-depthmarkd.service
systemctl daemon-reload && systemctl enable --now longtail-depthmarkd
```

* The artifact does not keep the executable bit; `install -m 0750` sets it.
* `/etc/longtail/depthmark.env`: fill in `COINGECKO_API_KEY` and `SERVICE_TOKEN` before the unit starts; every other line of `depthmark.env.example` has a working devnet value. `PINNED_INDEX_IDS` stays empty until `seed-indices.mjs` has run, then holds `2,3,4`. Set `SPONSOR_ADDRESS` to the relayer's address once the Worker has a relayer. The budget lines of the example (`CG_MONTHLY_BUDGET=330000`, `DEPTH_EVERY_S=43200`) give the plan the live service reports on `/status` (330,000 a month, 270,000 planned). The VM's own file was not read for these documents: `docs/cost.md` shows the arithmetic.
* `reporter.json` is the reporter's key file and must be mode 0600: the service refuses a key file that group or others can read. The unit mounts `/etc/longtail/depthmark` read-only for the service.
* The unit runs `depthmarkd run` as `longtail` with `ProtectSystem=strict`, `ProtectHome=true`, `PrivateTmp=true`, `NoNewPrivileges=true`, `MemoryMax=1G` and `CPUQuota=50%` (half a core), and restarts it after 5 s. The service writes no file; its log is `journalctl -u longtail-depthmarkd`.
* Check: `systemctl status longtail-depthmarkd`, then `curl -fsS http://127.0.0.1:8802/status`. `/healthz` answers 503 until the first price post has landed, so with no served index it stays 503.
* Caddy: paste `Caddyfile.snippet` (`handle_path /depthmark/* { reverse_proxy 127.0.0.1:8802 }`) inside the existing `api.ansht.in` site block and change nothing else in the Caddyfile. Then `caddy validate --config /etc/caddy/Caddyfile && systemctl reload caddy` and `curl -fsS https://api.ansht.in/depthmark/status`.
* Upgrade: install the new binary over the old one and `systemctl restart longtail-depthmarkd`. A restart forgets admissions and previews; the chain says what is active. Remove: `systemctl disable --now longtail-depthmarkd`, take the route out of the Caddyfile and reload Caddy.

## The Worker and the site

One Worker serves the page shells, proxies `/api` to the service and runs the relay. `deploy/cloudflare/README.md` has its routes, the relay's checks, the build and the deploy commands.

* Secrets: `SERVICE_TOKEN` (the same value the service has) and `RELAYER_KEYPAIR_JSON`. Variables in `deploy/cloudflare/wrangler.json`: `DEPTHMARK_API_URL`, `DEPTHMARK_PROGRAM_ID`, `L1_RPC_URL`, the three relay limits and the preview limit. D1 database `longtail-depthmark`, binding `DB`, with the tables `relays` and `preview_hits`.
* The Worker's `L1_RPC_URL` is `https://rpc.magicblock.app/devnet`. The public Solana devnet node refuses requests from Cloudflare Workers. The browser reads `https://api.devnet.solana.com` directly.
* The hosted site is built by `deploy/cloudflare/prepare.py` with `NEXT_PUBLIC_RELAYER=<relayer address>`. It refuses a build with `NEXT_PUBLIC_DEMO` set. App build variables (`NEXT_PUBLIC_*` in `.env.example`) are inlined at build time: rebuild after changing them.
* After a deploy: `node deploy/cloudflare/verify.mjs https://depthmark.ansht.in`, then the journey above.
* Not deployed: email sign-in through Privy, the daily note writer (`workers/src/notes.ts`) and `/embed`.

## When something goes wrong

| Symptom | What to do |
| --- | --- |
| `/status` shows `payer.low` | The top-up job sends `PAYER_TOPUP_SOL` from the reporter's key when it can; its log says if the reporter holds too little. Fund the reporter from the admin wallet. |
| A level is `degraded` or `halted` | Prices are stale: check `/healthz`, `budget.refused` and `lastError` on `/status`, and the journal. An index halts when more than 30% of its weight is stale or fewer than its minimum number of constituents have a fresh price. AI agents (id 2) holds exactly its minimum of 5, so one stale price halts it. A persistent index's token whose price stays stale for 30 minutes is dead: the next depth pass sends emergency weights without it, at its last price. |
| `PostPrices` posts are flagged | A post moved further than the cap allows or carried too wide a confidence. The reporter walks large moves in under the cap; a flag on every post means the feed and the board disagree. |
| Publishing answers 503 "Sponsor wallet is empty today" | The relayer holds less than `RELAY_MIN_LAMPORTS`. Run `reclaim.mjs`, or fund the relayer from the admin wallet. |
| Publishing answers 409 "The service is pricing as many indices as it can" | Both visitor places are taken. One frees when a visitor index reaches its time-to-live or is retired. `/create` reads the free places from `GET /api/relay` when it opens and offers no wallet and no Publish while there is none, so this answer is left for two visitors who publish at the same moment. "More places for visitors" below has the settings. |
| A preview answers 429 "The preview budget is spent for now" | Previews share 300 CoinGecko calls an hour, and each is counted at 200 until it has run: about two new sectors an hour for all visitors together. Set `PREVIEW_CALLS_PER_HOUR` in the service's env file and restart. The 30-day allowance for previews (`preview.callsPerMonth` on `/status`) still holds. |
| Publishing answers 409 "No recent preview of this rule is on record" | The preview is older than 600 s or the service restarted. Preview again, then publish. |
| Publishing answers 429 | The wallet has had its 2 sponsored publishes, or the day's 5 are used. The day resets at 00:00 UTC. A `sent` row in `relays` is never deleted, so the per-wallet count does not reset. |
| Relay returned HTTP 202 | The node's answer was lost after it may have forwarded the transaction. Check the signature on Solana. The publish stays counted. Retrying identical signed bytes returns the same signature. |
| A published index stays a draft | `waiting` on `/status` names the reason. A draft the relayer paid for is measured once if `SPONSOR_ADDRESS` is set. |
| All rollup pages are gone | Check that the service can still read the payer. It rebuilds pages with fresh nonces, proving the old PDAs empty when the payer retained their nonces. Watch for new slots, fresh posts, reseeds and cranks. A surviving reporter can resume the last fresh levels for ten minutes. Without a resume value each index starts at 1,000. This path has passed LiteSVM and mock RPC tests only. |
| Partial rollup loss | Check the RPC responses, payer nonces, index states and surviving board references before resuming. The service refuses to reset individual states with outstanding references. |
| A rebalance does not happen | `SetWeights` refuses inside 6 days unless flagged as an emergency. With fewer constituents than the rule's minimum it lands but suspends the index. Visitor indices are never rebalanced. |
| The depth looks wrong for a token | `depthmarkd audit --rule <rule> --jupiter --pools` shows each pool, how it was valued (`walked` on chain, `measured` from trades, `composition`, or why not counted) and what each reading of its tape says, next to Jupiter's quotes; progress goes to stderr. `docs/depth-audit.md` lists the known blind spots: private market makers, programs the service cannot walk, and pool fees. |
