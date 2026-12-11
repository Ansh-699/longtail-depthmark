# Runbook

How to deploy and operate Depthmark. None of this has been done on a cluster yet: the steps are written from the scripts and the service as they stand, and each says what checks it. Every script is a dry run unless given `--send`.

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

## Deploy and initialise

```sh
node scripts/deploy.mjs --program-keypair <file> --keypair <admin> --l1 <rpc> --send
DEPTHMARK_PROGRAM_ID=<id> node scripts/init.mjs --validator <rollup validator> --reporter <reporter address> \
    --keypair <admin> --l1 <rpc> --er <rollup rpc> --send
```

`InitRegistry` takes only the program's upgrade authority (the program checks its ProgramData account), so `--keypair` must be the key that deployed it, unless the authority was handed on; nobody else can initialise a fresh deploy first. In rollup mode it creates and delegates the payer, tops it up in the rollup (`--topup-lamports`, default 0.1 SOL) and waits until the lamports are there, then creates board page 0 and level page 0, each at a fresh nonce the payer keeps (a nonce whose address someone funded is refused with `AddressTaken`, 0x6b0a, and the next is tried), and prints their addresses as the payer's nonces give them. Without `--validator` everything stays on Solana (local mode).

## The service

```sh
depthmarkd run          # every variable in .env.example's depthmarkd section
```

* `/status`: indices held, the last landed price post, and the payer: its rollup balance, the minimum and `low`. `/healthz` answers 503 once no price post has landed for two price intervals (120 s by default), the age after which the indices count a price as stale; before the first post it counts from the start, so a service with nothing on its board yet answers 503 too. (feed-kit's own route said 503 after 30 s, which at one post a minute was half of every minute: `run::tests::health_holds_between_two_price_ticks`.)
* Pool accounts: a depth pass reads Orca, Raydium CLMM and Meteora DLMM pools from `POOLS_RPC_URL` (a mainnet RPC, reads only; Solana's public endpoint when unset). If that read fails the pass says so in its notes and measures those pools from their trades instead.
* Loops: prices every `PRICE_EVERY_S` (60; each index holds a price fresh for two of these, 120 s), then a reconcile pass (slots, states, reseeds, cranks, a nudge for a lagging level) and a read of the payer's balance; depth every `DEPTH_EVERY_S` (7,200), which also sends due weights; the top-up job every 60 s in rollup mode.
* Rollup accounts: the service finds every page, state and crank through the nonce its parent keeps (the payer for the pages, the level slot for a state, the state for its cranks; `docs/architecture.md`) and makes each one it needs at a fresh random nonce. A make that fails (`AddressTaken` included) is tried again on the next pass at another nonce.
* Cranks: after each reseed the service schedules a fresh `UpdateLevel` crank (every 600 slots) and `Roll` crank (every 1,800,000 slots, a day and an hour), each at a random nonce the state keeps, then cancels the pair the reseed replaced, by the nonces the state held before; a retired or suspended index's cranks are cancelled the same way. An index in step whose state names no crank of a kind, or the crank of older weights (a replacement that did not land), gets one, and the older crank is cancelled once it has: a crank's nonce is four random bytes and the epoch of the weights it runs, which is how a pass tells them apart. The payer is every crank's authority, so only `CancelCrank` (a reporter) can end one; a wallet cannot in the rollup. A crank whose instruction keeps failing is parked by Hydra's runner after 10 failures and holds its rent until cancelled.
* Budget: the service refuses to start if the polling plan (prices, and 300 calls per depth pass) does not fit the key's month. A pro key carries 194,400 of its 500,000 calls a month. Previews get what is left, counted at 300 calls each: one an hour on a pro key, then 429 until the next hour.

## The Worker and the app

* Worker secrets: `PRIVY_APP_ID`, `PRIVY_VERIFICATION_KEY`, `RELAYER_KEYPAIR_JSON`, `SERVICE_TOKEN`; variables `DEPTHMARK_API_URL`, `DEPTHMARK_PROGRAM_ID`, `L1_RPC_URL`; bindings `DB` (D1, `workers/migrations`), `NOTES` (KV), `AI` (Workers AI). The cron writes notes daily.
* App build variables (`NEXT_PUBLIC_*` in `.env.example`) are inlined at build time: rebuild after changing them. After every build: `bash scripts/check-bundle.sh`, and `node scripts/smoke-app.mjs` against it.

## When something goes wrong

| Symptom | What to do |
| --- | --- |
| `/status` shows `payer.low` | The top-up job sends `PAYER_TOPUP_SOL` from the reporter's key when it can; its log says if the reporter holds too little (it keeps 0.1 SOL back for its own fees). Fund the reporter. |
| A level is `degraded` or `halted` | Prices are stale: check `/healthz`, the CoinGecko budget and the reporter's log. A token whose price stays stale for 30 minutes is dead: the next depth pass sends emergency weights without it, at its last price. |
| `PostPrices` posts are flagged | A post moved further than the cap allows or carried too wide a confidence. The reporter walks large moves in under the cap; a flag on every post means the feed and the board disagree. |
| The rollup was reset | States and levels are gone. The reconcile pass recreates the pages and reseeds each index. If its level page survived, the index resumes at the level that page shows (a state with no weights accepts a resume level); if not, it restarts at 1,000, because levels are never committed to Solana and nothing else remembers them. The pages come back at fresh nonces only if the payer came back as Solana holds it (no nonces). If the rollup kept the payer but lost the pages, `InitPage` refuses them (`AlreadyInitialized`: the payer still names the old nonces) and the program needs an upgrade to start over. Neither case has been seen. |
| A rebalance does not happen | `SetWeights` refuses inside 6 days unless flagged as an emergency. With fewer constituents than the rule's minimum it lands but suspends the index. |
| The depth looks wrong for a token | `depthmarkd audit --rule <rule> --jupiter --pools` shows each pool, how it was valued (`walked` on chain, `measured` from trades, `composition`, or why not counted) and what each reading of its tape says, next to Jupiter's quotes; progress goes to stderr. `docs/depth-audit.md` lists the known blind spots: private market makers, programs the service cannot walk, and pool fees. |
