# Runbook

Deployment and initialization default to a dry run. The signed browser rehearsal below sends transactions only to two disposable local validators. The public market dashboard remains read-only.

## Before anything

* Build the program with its real id, which `build.rs` compiles in: `DEPTHMARK_PROGRAM_ID=<id> cargo build-sbf --manifest-path programs/depthmark/Cargo.toml --features bpf-entrypoint --sbf-out-dir target/deploy`.
* Run the suites (README, "Setup") against that build, with `REQUIRE_REAL_DLP=1`.
* `pnpm run build:client`: the scripts import the client's built `dist/`.
* Keys live outside the repository: the admin (deploys, initialises, may retire), the reporter (`REPORTER_KEYPAIR_JSON`, posts prices and weights and pays the payer's top-ups), the relayer (`RELAYER_KEYPAIR_JSON`, the Worker's, pays for `CreateIndex` only). `bash scripts/secret-scan.sh` before every commit.

## Rehearse on a local rollup

```sh
ID=$(solana-keygen pubkey <a throwaway keypair>)
DEPTHMARK_PROGRAM_ID=$ID cargo build-sbf --manifest-path programs/depthmark/Cargo.toml --features bpf-entrypoint --sbf-out-dir <dir>
../rollup-kit/scripts/local-rollup.sh "$ID=<dir>/depthmark.so@<authority keypair>" -- \
    node scripts/local-e2e.mjs --program "$ID" --authority <authority keypair> --send
```

The program is loaded as upgradeable with another throwaway keypair as its upgrade authority, the only key `InitRegistry` accepts; the script signs as it.

`local-rollup.sh` needs fixed ports (8899, 7799), so one run at a time on a machine: a second caller waits on its lock, in the order callers came (exit 75 if it gives up). It wants 8.1 GB free for the rollup's ledger plus 0.17 GB a minute of the run and a 0.3 GB floor (`LOCAL_ROLLUP_MINUTES`, default 2: this script takes under a minute or two once it holds the lock): it exits 73 without starting when the disk has less, 74 when free space falls under the floor during the run, and 70 when a validator or helper does not come up. Those four are the launcher's outcomes, not failed checks. The script exits 1 on any failed check. With the two validators alone it runs 52 checks; with Hydra's crank runner (`LOCAL_ROLLUP_CRANKER=1 ../rollup-kit/scripts/local-rollup.sh ... --send --require-crank`) 55, adding that the crank runs `UpdateLevel` by itself once an interval and that the crank a rebalance replaced stops. Without the runner, the run that a crank would make is sent by hand. `--squat` adds a stranger who funds every address the program used before the nonces and, before each page, the state and the first crank are made, the address of the nonce about to be sent (78 checks with the runner): each such make must be refused with `AddressTaken` and succeed at the next nonce, and nothing may be made at an old address. All three passed on 11 Dec 2026, late, at `0c128ec` (47 and 50 checks earlier that day, before the nonces); what they measured is in the README.

## Publish from Chrome on an isolated rollup

From the repository root run `bash scripts/publish-e2e.sh` with `COINGECKO_API_KEY` set to a Pro key. Allow for a sector measurement of up to 300 CoinGecko requests plus candles and subsequent price polls. The service reads Solana pool accounts through `POOLS_RPC_URL` if set. Use a read-only mainnet endpoint for those reads.

Use Node 24, Chrome, pnpm, the Solana CLI with SBF tools, Rust, local MagicBlock validators with Hydra, Wrangler 4 and the sibling rollup-kit checkout. Set `WRANGLER` to the binary path if needed. Install the project and kit dependencies first. Allow at least 10 GB of free disk for the ledgers plus build space. Keep loopback ports 18171 through 18173 free.

The test builds a temporary copy of the app with a local identity issuer. Chrome signs the rule with a new Ed25519 key. The local Worker checks authentication, co-signs and records the relay in local D1. The test replays the signed request and verifies the same signature, checks the active specification on the base validator and waits for an independent update of the ephemeral level on MagicBlock. It never attempts an email login or a public deployment. A cold measurement can take over 30 seconds. Leave the browser open during preview and wait for the first level after confirmation.

## Deploy and initialise

```sh
node scripts/deploy.mjs --program-keypair <file> --keypair <admin> --l1 <rpc> --send
DEPTHMARK_PROGRAM_ID=<id> node scripts/init.mjs --validator <rollup validator> --reporter <reporter address> \
    --keypair <admin> --l1 <rpc> --er <rollup rpc> --send
```

`InitRegistry` takes only the program's upgrade authority (the program checks its ProgramData account), so `--keypair` must be the key that deployed it, unless the authority was handed on; nobody else can initialise a fresh deploy first. In rollup mode it creates and delegates the payer, tops it up in the rollup (`--topup-lamports`, default 0.1 SOL) and waits until the lamports are there, then creates board page 0 and level page 0, each at a fresh nonce the payer keeps (a nonce whose address someone funded is refused with `AddressTaken`, 0x6b0a, and the next is tried), and prints their addresses as the payer's nonces give them. Without `--validator` everything stays on Solana (local mode).

## Roles, persistent indices, status and reclaim

Four operator scripts. Like the others they take `--l1`, `--er`, `--keypair` and `DEPTHMARK_PROGRAM_ID` and are dry runs until given `--send`, which refuses any cluster but Solana devnet. A dry run reads only public state (nothing at all with the placeholder program id) and no key file.

```sh
export DEPTHMARK_PROGRAM_ID=<id>
node scripts/status.mjs
node scripts/set-roles.mjs --reporter <reporter address> --keypair <admin> --send
node scripts/seed-indices.mjs --keypair <admin> --send
node scripts/reclaim.mjs --relayer <relayer address> --api https://api.ansht.in/depthmark --keypair <admin>
```

* `status.mjs` only reads and has no `--send`. It prints the registry, the payer's balance in the rollup, the pages the payer keeps, every open spec (id, status, epoch, n, creator, payer), every level slot (level, seq, age) and every named board slot (mint, price, age, refs, flags). Its warnings: a board slot that is not retired although no open spec holds its mint, a level slot whose spec is retired or closed (the service's sweep has not reached it), an admin that is also a reporter. It also says how many of the five invented mints of `devnet-e2e.mjs` are still on the board. Run it before and after each of the steps below.
* `set-roles.mjs --reporter <addr> [--reporter2 <addr>] [--guardian <addr>] [--new-admin <addr>]`: one `SetRoles`, signed by the registry's admin. `SetRoles` overwrites the guardian, both reporter slots and `max_per_creator` together, so the script reads the registry first and sends back every field it was not asked to change; `none` unsets a reporter slot or the guardian. It prints the registry before and after and stops if the keypair is not the admin. The service's reporter is a key of its own (`reporter.json`, made for the VM); the admin key never goes to the VM, and `--new-admin` hands the admin role on for good.
* `seed-indices.mjs [--rules <dir>] [--names "<file stem>=<name>,..."]`: one `CreateIndex` per rule file of `docs/pinned-rules` (three canonical rules; their CoinGecko category ids `solana-meme-coins`, `xstocks-ecosystem` and `ai-agents` were checked against `coins/categories/list` on 14 Dec 2026), with the keypair as payer and creator, so the admin can retire them and gets the rent back (11,748,480 lamports each). A rule that a spec which is not retired already holds is skipped, and the line says who created and paid for that spec: `CreateIndex` is open to anyone. It prints each id, spec address and signature, then the `PINNED_INDEX_IDS=` line for the service's env file; restart the service after setting it.
* `reclaim.mjs --relayer <addr> [--api <url>] [--ids 5,6] [--older-than-hours 48]`: returns the rent of visitor indices to the relayer with `RetireIndex` and `CloseIndex` on Solana. It touches only a spec whose on-chain `payer` is `--relayer` (the persistent indices are paid by the admin, so they never match) and that is at least `--older-than-hours` old (a spec already retired is closed whatever its age); with `--api` it also refuses every id that the service's `/status` lists as pinned or served, and stops if that answer lists neither. It sends nothing in the rollup: the service cancels the crank and closes the state of a retired or closed spec. **`RetireIndex` is final.** Read the dry run first: it lists each spec it would retire with id, creator, payer, status and age, and each one it leaves alone with the reason. With `--send` (the admin's keypair) it prints the lamports returned per index and the relayer's balance before and after.

## The service

Use invented prices on a single ledger. For live data, `depthmarkd run` verifies that the registry names a nonzero validator and the separate rollup RPC returns that identity from `getIdentity`. A mismatch stops startup before polling, funding or posting. Use `depthmarkd demo` for the sample sectors without a wallet or validator.

```sh
depthmarkd run          # every variable in .env.example's depthmarkd section
```

* `/status`: indices held, the last landed price post, and the payer: its rollup balance, the minimum and `low`. `/healthz` answers 503 once no price post has landed for two price intervals (120 s by default), the age after which the indices count a price as stale; before the first post it counts from the start, so a service with nothing on its board yet answers 503 too. (feed-kit's own route said 503 after 30 s, which at one post a minute was half of every minute: `run::tests::health_holds_between_two_price_ticks`.)
* Pool accounts: a depth pass reads Orca, Raydium CLMM and Meteora DLMM pools from `POOLS_RPC_URL` (a mainnet RPC, reads only; Solana's public endpoint when unset). If that read fails the pass says so in its notes and measures those pools from their trades instead.
* `PRICE_EVERY_S` defaults to 60 seconds. Prices remain fresh for two intervals. The reporter reads the payer balance with the price tick. Reconciliation runs separately every eight seconds and handles draft activation, slot assignments, reseeds and lagging cranks. `DEPTH_EVERY_S` defaults to 7,200 seconds. The payer top-up job checks every 60 seconds in rollup mode.
* Rollup accounts: the service finds every page, state and crank through the nonce its parent keeps (the payer for the pages, the level slot for a state, the state for its cranks; `docs/architecture.md`) and makes each one it needs at a fresh random nonce. A make that fails (`AddressTaken` included) is tried again on the next pass at another nonce.
* Cranks: after each reseed the service schedules a fresh `UpdateLevel` crank (every 160 slots, about 8 s on the local rollup) and `Roll` crank (every 1,800,000 slots, a day and an hour), each at a random nonce the state keeps, then cancels the pair the reseed replaced, by the nonces the state held before; a retired or suspended index's cranks are cancelled the same way. An index in step whose state names no crank of a kind, or the crank of older weights (a replacement that did not land), gets one, and the older crank is cancelled once it has: a crank's nonce is four random bytes and the epoch of the weights it runs, which is how a pass tells them apart. The payer is every crank's authority, so only `CancelCrank` (a reporter) can end one; a wallet cannot in the rollup. A crank whose instruction keeps failing is parked by Hydra's runner after 10 failures and holds its rent until cancelled.
* The single-sector budget allows 194,400 calls per month on the default polling plan. One new preview per hour fits the remaining pro allowance. Identical rules reuse a preview for ten minutes. A fresh preview can activate a matching draft during the next reconciliation. Other drafts wait for the depth pass.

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
* `/etc/longtail/depthmark.env`: fill in `COINGECKO_API_KEY` and `SERVICE_TOKEN` before the unit starts; every other line of `depthmark.env.example` has a working devnet value. `PINNED_INDEX_IDS` stays empty until `seed-indices.mjs` has run.
* `reporter.json` is the reporter's key file and must be mode 0600: the service refuses a key file that group or others can read. The unit mounts `/etc/longtail/depthmark` read-only for the service.
* The unit runs `depthmarkd run` as `longtail` with `ProtectSystem=strict`, `ProtectHome=true`, `PrivateTmp=true`, `NoNewPrivileges=true`, `MemoryMax=1G` and `CPUQuota=50%` (half a core), and restarts it after 5 s. The service writes no file; its log is `journalctl -u longtail-depthmarkd`.
* Check: `systemctl status longtail-depthmarkd`, then `curl -fsS http://127.0.0.1:8802/status`. `/healthz` answers 503 until the first price post has landed, so with no served index it stays 503.
* Caddy: paste `Caddyfile.snippet` (`handle_path /depthmark/* { reverse_proxy 127.0.0.1:8802 }`) inside the existing `api.ansht.in` site block and change nothing else in the Caddyfile. Then `caddy validate --config /etc/caddy/Caddyfile && systemctl reload caddy` and `curl -fsS https://api.ansht.in/depthmark/status`.
* Upgrade: install the new binary over the old one and `systemctl restart longtail-depthmarkd`. Remove: `systemctl disable --now longtail-depthmarkd`, take the route out of the Caddyfile and reload Caddy.

## The Worker and the app

* Set Worker secrets `PRIVY_APP_ID`, `PRIVY_VERIFICATION_KEY`, `RELAYER_KEYPAIR_JSON` and `SERVICE_TOKEN`. The Rust service must use the same `SERVICE_TOKEN`. Without one it refuses live previews. Configure `DEPTHMARK_API_URL`, `DEPTHMARK_PROGRAM_ID`, `L1_RPC_URL`, `DB` (apply `workers/migrations` to D1), `NOTES` (KV) and `AI` (Workers AI).
* For Claude notes, supply `ANTHROPIC_API_KEY` as a Worker secret and select an available `ANTHROPIC_MODEL`. Without the secret, notes use Workers AI. The daily job rejects unsupported figures and drops notes before their source data reaches 24 hours.
* Use `NEXT_PUBLIC_DEMO=1` only with the local fixture service. For live publishing, unset it and set `NEXT_PUBLIC_API_URL` to the Worker origin. The web server proxies browser API calls over the same origin.
* App build variables (`NEXT_PUBLIC_*` in `.env.example`) are inlined at build time: rebuild after changing them. After every build: `bash scripts/check-bundle.sh`, and `node scripts/smoke-app.mjs` against it.

## When something goes wrong

| Symptom | What to do |
| --- | --- |
| `/status` shows `payer.low` | The top-up job sends `PAYER_TOPUP_SOL` from the reporter's key when it can; its log says if the reporter holds too little (it keeps 0.1 SOL back for its own fees). Fund the reporter. |
| A level is `degraded` or `halted` | Prices are stale: check `/healthz`, the CoinGecko budget and the reporter's log. A token whose price stays stale for 30 minutes is dead: the next depth pass sends emergency weights without it, at its last price. |
| `PostPrices` posts are flagged | A post moved further than the cap allows or carried too wide a confidence. The reporter walks large moves in under the cap; a flag on every post means the feed and the board disagree. |
| All rollup pages are gone | Check that the service can still read the payer. It rebuilds pages with fresh nonces, proving the old PDAs empty when the payer retained their nonces. Watch for new slots, fresh posts, reseeds and cranks. A surviving reporter can resume the last fresh levels for ten minutes. Without a resume value each index starts at 1,000. |
| Partial rollup loss | Check the RPC responses, payer nonces, index states and surviving board references before resuming. The service refuses to reset individual states with outstanding references. |
| Relay returned HTTP 202 | Check the signature on Solana. The request retains its D1 reservation because the RPC may have forwarded the transaction. Retrying identical signed bytes returns the same signature. |
| A rebalance does not happen | `SetWeights` refuses inside 6 days unless flagged as an emergency. With fewer constituents than the rule's minimum it lands but suspends the index. |
| The depth looks wrong for a token | `depthmarkd audit --rule <rule> --jupiter --pools` shows each pool, how it was valued (`walked` on chain, `measured` from trades, `composition`, or why not counted) and what each reading of its tape says, next to Jupiter's quotes; progress goes to stderr. `docs/depth-audit.md` lists the known blind spots: private market makers, programs the service cannot walk, and pool fees. |
