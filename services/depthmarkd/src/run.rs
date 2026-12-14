//! The loops that keep indices alive: read the chain, measure depth, set
//! weights, post prices, reseed, and help a crank that fell behind.
//!
//! **None of this has run against a cluster or with a CoinGecko key.** It
//! compiles, and every decision it makes is a tested pure function
//! (`reporter`, `rebalance`, `snapshot`, and the ones below). What a real
//! rollup does with the transactions is the first devnet milestone.
//!
//! Only the indices [`served`] names are kept alive. Every other spec on
//! chain is listed by the API and otherwise left alone: `CreateIndex` is
//! permissionless, and an index nobody admitted must cost nothing.
//!
//! Every step is written to be repeated: a pass that fails half way is
//! simply run again. Chain state is authoritative. Short-lived in-memory
//! caches let us reuse a preview or resume a level after a rollup reset.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use depthmark::{
    level::{DEFAULT_MAX_AGE_S, MAX_MAX_AGE_S, ROLL_INTERVAL},
    spec::REBALANCE_INTERVAL,
    state::{
        crank_kind, page_kind, page_of, slot_of, status, IndexSpec, IndexState, LevelBoard,
        LevelSlot, Nonce, Payer, Registry, TokenBoard, MAX_CONSTITUENTS, TOKEN_RETIRED,
    },
};
use feed_kit::{
    budget::{Budget, BudgetStatus, Poll},
    rpc::Rpc,
    solana::{b58, pubkey, sign_transaction, Instruction, Keypair, Pubkey},
    topup::TopUp,
};
use indexmath::rules::Rule;
use serde_json::json;

use crate::{
    cg,
    chain::{pages_of, read, Program},
    http::{history_of, level_view, slug, Accounts, App, PayerStatus, ReporterStatus, Weight},
    rebalance::weekly_due,
    reporter::{assign_slots, crank_lagging, cross_checked, plan_posts, Reading, DEFAULT_CONF_BPS},
    snapshot::{self, MULTI},
};

/// Check drafts and run the level crank every eight seconds. Neither
/// operation calls CoinGecko. Prices keep their independent budget.
const RECONCILE_EVERY: Duration = Duration::from_secs(8);
/// How long the rollup's slots are counted at startup to learn their
/// length. Nothing assumes one: the local rollup made a slot every 50 ms
/// (10 Dec 2026) and `devnet-as` every 10 ms (13 Dec 2026).
const SLOT_SAMPLE: Duration = Duration::from_secs(10);
/// The slot times the service starts with, in milliseconds. Outside them
/// the measurement is wrong or the endpoint is not a rollup.
const SLOT_MS_MIN: f64 = 1.0;
const SLOT_MS_MAX: f64 = 1_000.0;
/// A snapshot's pool price is compared with the feed while it is this fresh.
const CROSS_CHECK_AGE_S: u64 = 600;
/// A constituent without a fresh price for this long is dead.
pub const DEAD_AFTER_S: i64 = 1_800;
/// The most CoinGecko calls one depth pass is planned to make.
pub const DEPTH_PASS_CALLS: u32 = 300;

pub struct Config {
    pub program: Program,
    pub l1: Rpc,
    pub er: Rpc,
    /// The same endpoints as text, for the top-up job.
    pub l1_url: String,
    pub send_url: String,
    pub er_url: String,
    pub reporter: Keypair,
    pub price_every: Duration,
    pub depth_every: Duration,
    pub bind: SocketAddr,
    /// In rollup mode the delegated payer is topped up from the reporter's
    /// key with `payer_topup_sol` whenever its rollup balance is below
    /// `payer_min_sol`.
    pub payer_min_sol: f64,
    pub payer_topup_sol: f64,
    /// A rollup slot in milliseconds, for turning seconds into crank
    /// intervals: `ER_SLOT_MS`, or 0 until `run` has measured it
    /// ([`slots_over`]). `run` starts nothing before it is in range.
    pub slot_ms: f64,
    /// `PINNED_INDEX_IDS`: the indices this service keeps alive, sorted.
    /// Empty serves nothing.
    pub pinned: Vec<u32>,
}

const LAMPORTS_PER_SOL: f64 = 1e9;
/// How often the top-up job looks at the payer.
const TOPUP_EVERY: Duration = Duration::from_secs(60);

fn var(name: &str) -> Result<String> {
    std::env::var(name).map_err(|_| anyhow!("{name} is not set"))
}

/// A positive amount of SOL from `name`, or `default`.
fn sol(name: &str, default: f64) -> Result<f64> {
    let value = match std::env::var(name) {
        Ok(text) => text
            .trim()
            .parse()
            .with_context(|| format!("{name} must be an amount of SOL"))?,
        Err(_) => default,
    };
    if !(value > 0.0 && value < 1_000.0) {
        bail!("{name} must be more than 0 and less than 1,000 SOL");
    }
    Ok(value)
}

fn seconds(name: &str, default: u64) -> Result<Duration> {
    match std::env::var(name) {
        Ok(text) => Ok(Duration::from_secs(
            text.trim()
                .parse()
                .with_context(|| format!("{name} must be seconds"))?,
        )),
        Err(_) => Ok(Duration::from_secs(default)),
    }
}

/// A variable that is set to more than blanks. An environment file lists
/// every name, most of them empty.
fn set(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.trim().is_empty())
}

/// `PINNED_INDEX_IDS`: index ids separated by commas, sorted, each once.
/// Blank is no index at all.
pub fn pinned_ids(text: &str) -> Result<Vec<u32>> {
    let mut ids = vec![];
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let id: u32 = part
            .parse()
            .ok()
            .filter(|id| (1..=depthmark::state::MAX_INDEX_ID).contains(id))
            .with_context(|| format!("PINNED_INDEX_IDS: {part:?} is not an index id"))?;
        ids.push(id);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// A slot time the service accepts, or why not.
fn checked_slot_ms(slot_ms: f64) -> Result<f64> {
    if !(SLOT_MS_MIN..=SLOT_MS_MAX).contains(&slot_ms) {
        bail!(
            "a rollup slot of {slot_ms:.3} ms is outside {SLOT_MS_MIN} to {SLOT_MS_MAX} ms: \
             check ER_RPC_URL, or set ER_SLOT_MS"
        );
    }
    Ok(slot_ms)
}

/// The slot time of a rollup that made `slots` slots in `elapsed`.
pub fn slot_ms(elapsed: Duration, slots: u64) -> Result<f64> {
    if slots == 0 {
        bail!(
            "the rollup made no slot in {:.1} s: check ER_RPC_URL, or set ER_SLOT_MS",
            elapsed.as_secs_f64()
        );
    }
    checked_slot_ms(elapsed.as_secs_f64() * 1_000.0 / slots as f64)
}

/// How many slots the rollup makes while `sample` passes, and the time
/// between the two answers: two `getSlot` calls, `sample` apart.
pub async fn slots_over(er: &Rpc, sample: Duration) -> Result<(u64, Duration)> {
    async fn slot(er: &Rpc) -> Result<u64> {
        er.call("getSlot", json!([{ "commitment": "processed" }]))
            .await?
            .as_u64()
            .context("getSlot: not a slot")
    }
    let first = slot(er).await?;
    let started = std::time::Instant::now();
    tokio::time::sleep(sample).await;
    let second = slot(er).await?;
    Ok((second.saturating_sub(first), started.elapsed()))
}

/// The `UpdateLevel` crank's period in slots: [`RECONCILE_EVERY`] of wall
/// time on a rollup whose slots take `slot_ms`.
pub fn update_every_slots(slot_ms: f64) -> u64 {
    ((RECONCILE_EVERY.as_millis() as f64 / slot_ms).round() as u64).max(1)
}

/// The reporter's key, from `REPORTER_KEYPAIR_FILE` (a `solana-keygen`
/// file only its owner can read) or `REPORTER_KEYPAIR_JSON`: feed-kit's
/// rule for a role's key, which refuses both at once. `var` reads a
/// variable. A service without a key does not start.
pub fn reporter_key(var: impl Fn(&str) -> Option<String>) -> Result<Keypair> {
    Keypair::for_role("REPORTER", var)?.ok_or_else(|| anyhow!("REPORTER_KEYPAIR_FILE is not set"))
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let l1_url = var("L1_RPC_URL")?;
        let send = std::env::var("L1_SEND_URL").ok();
        let l1 = Rpc::new(&l1_url)?;
        let er_url = var("ER_RPC_URL")?;
        Ok(Self {
            program: Program {
                id: pubkey(&var("DEPTHMARK_PROGRAM_ID")?)?,
            },
            l1: match &send {
                Some(url) => l1.with_fallback(url),
                None => l1,
            },
            send_url: send.unwrap_or_else(|| l1_url.clone()),
            er: Rpc::new(&er_url)?,
            l1_url,
            er_url,
            reporter: reporter_key(|name| std::env::var(name).ok())?,
            slot_ms: match set("ER_SLOT_MS") {
                Some(text) => checked_slot_ms(
                    text.trim()
                        .parse()
                        .context("ER_SLOT_MS must be milliseconds")?,
                )?,
                None => 0.0,
            },
            pinned: pinned_ids(&std::env::var("PINNED_INDEX_IDS").unwrap_or_default())?,
            payer_min_sol: sol("PAYER_MIN_SOL", 0.05)?,
            payer_topup_sol: sol("PAYER_TOPUP_SOL", 0.1)?,
            price_every: seconds("PRICE_EVERY_S", 60)?,
            depth_every: seconds("DEPTH_EVERY_S", 7_200)?,
            bind: var("HTTP_BIND")
                .unwrap_or_else(|_| "127.0.0.1:8787".into())
                .parse()
                .context("HTTP_BIND")?,
        })
    }

    /// The job that keeps the delegated payer funded in the rollup: when its
    /// balance there is under `payer_min_sol` it moves `payer_topup_sol`
    /// from the reporter's key on Solana with MagicBlock's delegated
    /// lamports transfer (feed-kit's `topup`).
    pub fn topup(&self) -> Result<TopUp> {
        TopUp::new(
            &self.er_url,
            &self.l1_url,
            &self.send_url,
            self.reporter.clone(),
            self.program.payer(),
            "depthmark payer".into(),
            self.payer_min_sol,
            self.payer_topup_sol,
        )
    }

    /// How long an index holds a price fresh, given to every `Reseed`: two
    /// of the service's own price intervals, so a price posted at one tick
    /// lasts until the next tick's post has landed, with one tick to spare.
    /// The program's default (30 s) is shorter than the default interval
    /// (60 s): every index would halt for half of each minute.
    pub fn price_max_age_s(&self) -> u16 {
        let twice = self.price_every.as_secs().saturating_mul(2);
        twice.clamp(u64::from(DEFAULT_MAX_AGE_S), u64::from(MAX_MAX_AGE_S)) as u16
    }

    /// The most this configuration will poll, for the budget to accept or
    /// refuse before the first call. The served set is not known before the
    /// chain is read, but it is never more than the pinned ids, each with
    /// as many constituents as a spec can hold and none shared:
    ///
    /// * prices: one `tokens/multi` call for every [`MULTI`] distinct
    ///   mints of served indices ([`price_calls`]), every tick;
    /// * depth: [`DEPTH_PASS_CALLS`] for every served index, every pass (a
    ///   60-coin universe: 2 token calls, 60 pool lists, 16 composition
    ///   calls and the tapes of up to about 220 concentrated pools, which
    ///   an xStock-like sector reaches).
    pub fn polls(&self) -> Vec<Poll> {
        let served = self.pinned.len();
        vec![
            Poll::new(
                "prices",
                self.price_every,
                price_calls(served * MAX_CONSTITUENTS),
            ),
            Poll::new(
                "depth",
                self.depth_every,
                (served as u32).saturating_mul(DEPTH_PASS_CALLS),
            ),
        ]
    }

    /// The `UpdateLevel` crank's period on this rollup.
    pub fn update_every_slots(&self) -> u64 {
        update_every_slots(self.slot_ms)
    }
}

/// The `tokens/multi` calls one price tick makes for `mints` distinct mints.
pub fn price_calls(mints: usize) -> u32 {
    mints.div_ceil(MULTI) as u32
}

/// Previews an hour the budget can carry besides the service's own polling,
/// each counted at a depth pass's calls. Any signed-in user may ask for a
/// preview: unrationed, previews would spend the calls the prices need and
/// halt every index. A pro key with the default polling carries one an hour.
pub fn preview_allowance(status: &BudgetStatus) -> u32 {
    let spare = status.monthly.saturating_sub(status.planned_per_month);
    (spare / (30 * 24) / u64::from(DEPTH_PASS_CALLS)).min(u64::from(u32::MAX)) as u32
}

/// One index as the chain holds it.
pub struct OnChain {
    pub id: u32,
    pub spec: IndexSpec,
    pub state: Option<IndexState>,
    /// Its slot on its level page, which keeps the state's nonce.
    pub level: Option<LevelSlot>,
    /// Whether this service keeps it alive ([`served`]).
    pub served: bool,
}

impl OnChain {
    /// The nonce its state was made at; zeros before it has one.
    pub fn state_nonce(&self) -> Nonce {
        self.level.map(|slot| slot.state_nonce).unwrap_or_default()
    }
}

/// The indices this service keeps alive, out of every spec on chain: the
/// one place that decides. Today: the pinned ids whose spec exists (a
/// closed one is not in `indices`) and is not retired. `depth_pass`,
/// `reconcile` and `price_tick` act on these and on nothing else.
pub fn served(pinned: &[u32], indices: &[OnChain]) -> Vec<u32> {
    indices
        .iter()
        .filter(|index| pinned.contains(&index.id) && index.spec.status != status::RETIRED)
        .map(|index| index.id)
        .collect()
}

/// The mints the next price request asks for, as the board holds them:
/// what a served, active index is made of. That is its spec's
/// constituents (the ones `reconcile` has just put on the board
/// included) and, until the reseed after a rebalance, the ones its state
/// is still valued at. A slot no served index holds is not priced, however
/// it came to be on the board.
pub fn priced_mints(boards: &[TokenBoard], indices: &[OnChain]) -> Vec<Pubkey> {
    let mut wanted: Vec<Pubkey> = vec![];
    for index in indices
        .iter()
        .filter(|index| index.served && index.spec.status == status::ACTIVE)
    {
        let held = index.state.as_ref().map_or(&[][..], |state| {
            &state.c[..usize::from(state.n).min(MAX_CONSTITUENTS)]
        });
        wanted.extend(members(&index.spec));
        wanted.extend(held.iter().map(|c| c.mint));
    }
    let mut mints: Vec<Pubkey> = vec![];
    for slot in boards.iter().flat_map(|board| board.slots.iter()) {
        if slot.mint != [0; 32]
            && slot.flags & TOKEN_RETIRED == 0
            && wanted.contains(&slot.mint)
            && !mints.contains(&slot.mint)
        {
            mints.push(slot.mint);
        }
    }
    mints
}

/// Whether the program would accept `Roll` for `state` now (`level.rs`,
/// `roll`): a full [`ROLL_INTERVAL`] since the base was last moved, and
/// every constituent's slot still holding its mint with a fresh price.
/// Sent earlier it fails with `RollTooSoon`; with a stale price, with
/// `StalePrice`.
pub fn roll_due(state: &IndexState, boards: &[TokenBoard], now: i64) -> bool {
    now.saturating_sub(state.base_time) >= ROLL_INTERVAL
        && state.c[..usize::from(state.n).min(MAX_CONSTITUENTS)]
            .iter()
            .all(|c| {
                boards
                    .iter()
                    .find(|board| board.page == c.page)
                    .and_then(|board| board.slots.get(usize::from(c.slot)))
                    .is_some_and(|slot| {
                        slot.mint == c.mint
                            && slot.flags & TOKEN_RETIRED == 0
                            && now.saturating_sub(slot.publish_time) <= i64::from(state.max_age_s)
                    })
            })
}

/// A fresh nonce for an account or crank the rollup is to make: 8 random
/// bytes, never all zeros. Each try gets a new one, so an address someone
/// funded (refused with rollup-kit's `AddressTaken`) is left behind on the
/// next pass.
pub fn new_nonce() -> Nonce {
    loop {
        let nonce: Nonce = rand::random();
        if nonce != [0; 8] {
            return nonce;
        }
    }
}

/// A crank's nonce: four random bytes, then the epoch of the weights it
/// is made for. The state keeps the nonce of its last crank of each kind,
/// so a pass can tell a crank of the weights it holds from one a rebalance
/// replaced whose replacement did not land. Still unguessable: a stranger
/// would have to fund 2^32 addresses to block one.
pub fn crank_nonce(epoch: u32) -> Nonce {
    let mut nonce = new_nonce();
    nonce[4..].copy_from_slice(&epoch.to_le_bytes());
    nonce
}

/// The epoch a crank was made for ([`crank_nonce`]); 0 for none.
fn crank_epoch(nonce: &Nonce) -> u32 {
    u32::from_le_bytes([nonce[4], nonce[5], nonce[6], nonce[7]])
}

/// Constituents whose board price has not been fresh for
/// [`DEAD_AFTER_S`], or whose slot was retired: the tokens an emergency
/// rebalance drops at their last posted price.
pub fn dead_constituents(state: &IndexState, boards: &[TokenBoard], now: i64) -> Vec<Pubkey> {
    state.c[..usize::from(state.n)]
        .iter()
        .filter(|c| {
            let slot = boards
                .iter()
                .find(|board| board.page == c.page)
                .map(|board| &board.slots[usize::from(c.slot)]);
            match slot {
                Some(slot) if slot.mint == c.mint => {
                    slot.flags & TOKEN_RETIRED != 0
                        || now.saturating_sub(slot.publish_time) > DEAD_AFTER_S
                }
                // The page is not there to judge by.
                _ => false,
            }
        })
        .map(|c| c.mint)
        .collect()
}

/// Whether `Reseed` would pass its price checks now: every place holds
/// its mint with a price no older than `max_age_s`.
pub fn reseed_ready(
    boards: &[TokenBoard],
    mints: &[Pubkey],
    places: &[(u8, u8)],
    now: i64,
    max_age_s: i64,
) -> bool {
    mints.len() == places.len()
        && mints.iter().zip(places).all(|(mint, (page, index))| {
            boards
                .iter()
                .find(|board| board.page == *page)
                .is_some_and(|board| {
                    let slot = &board.slots[usize::from(*index)];
                    slot.mint == *mint
                        && slot.flags & TOKEN_RETIRED == 0
                        && slot.price > 0
                        && now.saturating_sub(slot.publish_time) <= max_age_s
                })
        })
}

async fn send(rpc: &Rpc, signer: &Keypair, instructions: &[Instruction]) -> Result<()> {
    let blockhash = rpc.latest_blockhash().await?;
    let (wire, _) = sign_transaction(signer, instructions, &blockhash)?;
    let signature = rpc.send_transaction(&wire).await?;
    match rpc
        .poll_processed(&signature, Duration::from_secs(20))
        .await
    {
        Some((true, _)) => Ok(()),
        Some((false, _)) => bail!("transaction {signature} failed"),
        None => bail!("transaction {signature} was not seen in 20 s"),
    }
}

/// The payer as the rollup holds it: the nonces of the pages it sponsored.
async fn payer_state(config: &Config) -> Result<Payer> {
    config
        .er
        .account(&config.program.payer())
        .await?
        .and_then(|bytes| read::<Payer>(&bytes))
        .ok_or_else(|| anyhow!("no payer in the rollup: is the program initialised?"))
}

/// Every token board page the payer keeps a nonce for.
async fn boards(config: &Config, payer: &Payer) -> Result<Vec<TokenBoard>> {
    let keys: Vec<Pubkey> = payer
        .boards
        .iter()
        .enumerate()
        .filter(|(_, nonce)| **nonce != [0; 8])
        .map(|(page, nonce)| config.program.board(page as u8, nonce))
        .collect();
    let pages = config.er.multiple_accounts(&keys).await?;
    if pages.len() != keys.len() {
        bail!("incomplete token page response");
    }
    let mut boards = vec![];
    for (key, bytes) in keys.iter().zip(pages) {
        let Some(bytes) = bytes.filter(|bytes| !bytes.is_empty()) else {
            continue;
        };
        let page = read::<TokenBoard>(&bytes).context("invalid token page")?;
        let nonce = payer
            .boards
            .get(usize::from(page.page))
            .context("invalid token page number")?;
        if config.program.board(page.page, nonce) != *key {
            bail!("wrong token page number");
        }
        boards.push(page);
    }
    Ok(boards)
}

/// Reads every index from Solana and its level slot and state from the
/// rollup (the level page at the payer's nonce, the state at its slot's),
/// marks the ones this service keeps alive ([`served`]), and refreshes
/// what the API shows of them all.
pub async fn refresh_chain(config: &Config, app: &App, payer: &Payer) -> Result<Vec<OnChain>> {
    let program = &config.program;
    let registry: Registry = config
        .l1
        .account(&program.registry())
        .await?
        .and_then(|bytes| read(&bytes))
        .ok_or_else(|| anyhow!("no registry: is the program initialised?"))?;
    if registry.index_count > depthmark::state::MAX_INDEX_ID {
        bail!("registry index count exceeds the page limit");
    }
    let ids: Vec<u32> = (1..=registry.index_count).collect();
    let mut found = vec![];
    for chunk in ids.chunks(50) {
        let specs = config
            .l1
            .multiple_accounts(&chunk.iter().map(|id| program.spec(*id)).collect::<Vec<_>>())
            .await?;
        // Neighbouring ids share a 9 KB page. Read each once per batch.
        let mut page_keys: Vec<_> = chunk
            .iter()
            .map(|id| program.level_page(payer, *id))
            .collect();
        page_keys.dedup();
        let pages = config.er.multiple_accounts(&page_keys).await?;
        if specs.len() != chunk.len() || pages.len() != page_keys.len() {
            bail!("incomplete spec or level page response");
        }
        let levels: Vec<Option<LevelSlot>> = chunk
            .iter()
            .map(|id| {
                pages[(page_of(*id) - page_of(chunk[0])) as usize]
                    .as_deref()
                    .and_then(read::<LevelBoard>)
                    .filter(|page| u32::from(page.page) == page_of(*id))
                    .map(|page| page.slots[slot_of(*id)])
                    .filter(|slot| slot.index_id == 0 || slot.index_id == *id)
            })
            .collect();
        // A slot with no state nonce names no account: its address is the
        // nonce of zeros, where nothing is ever made.
        let states = config
            .er
            .multiple_accounts(
                &chunk
                    .iter()
                    .zip(&levels)
                    .map(|(id, level)| {
                        program.state(*id, &level.map(|l| l.state_nonce).unwrap_or_default())
                    })
                    .collect::<Vec<_>>(),
            )
            .await?;
        if states.len() != chunk.len() {
            bail!("incomplete index state response");
        }
        for (i, id) in chunk.iter().enumerate() {
            // A closed spec is simply gone.
            let Some(spec) = specs[i].as_deref().and_then(read::<IndexSpec>) else {
                continue;
            };
            found.push(OnChain {
                id: *id,
                spec,
                state: states[i].as_deref().and_then(read::<IndexState>),
                level: levels[i],
                served: false,
            });
        }
    }
    let serving = served(&config.pinned, &found);
    for index in &mut found {
        index.served = serving.contains(&index.id);
    }
    let mut views = app.indices.write().expect("index lock");
    views.retain(|id, _| found.iter().any(|index| index.id == *id));
    for index in &found {
        let spec = &index.spec;
        let name = String::from_utf8_lossy(&spec.name)
            .trim_end_matches('\0')
            .to_string();
        let view = views.entry(index.id).or_default();
        view.id = index.id;
        view.slug = slug(&name, index.id);
        view.name = name;
        view.status = match spec.status {
            status::DRAFT => "draft",
            status::ACTIVE => "active",
            status::SUSPENDED => "suspended",
            _ => "retired",
        };
        view.epoch = spec.epoch;
        view.creator = b58(&spec.creator);
        view.spec = b58(&program.spec(index.id));
        view.rule =
            String::from_utf8_lossy(&spec.rule[..usize::from(spec.rule_len).min(spec.rule.len())])
                .to_string();
        view.rebalanced_at = spec.rebalanced_at;
        view.created_at = spec.created_at;
        view.min_n = spec.min_n;
        view.top_n = spec.top_n;
        view.cap_bps = spec.cap_bps;
        view.impact_bps = spec.impact_bps;
        view.weights = spec.constituents[..usize::from(spec.n).min(MAX_CONSTITUENTS)]
            .iter()
            .map(|c| Weight {
                mint: b58(&c.mint),
                w_sell_bps: c.w_sell_bps,
                w_cap_bps: c.w_cap_bps,
            })
            .collect();
        view.pinned = config.pinned.contains(&index.id);
        view.served = index.served;
        view.accounts = Accounts {
            registry: b58(&program.registry()),
            spec: b58(&program.spec(index.id)),
            payer: b58(&program.payer()),
            // The page was read at this address, and the state at the
            // nonce its slot keeps: neither is named before it exists.
            level_page: index
                .level
                .map(|_| b58(&program.level_page(payer, index.id))),
            state: index
                .state
                .as_ref()
                .map(|_| b58(&program.state(index.id, &index.state_nonce()))),
        };
        let now = feed_kit::now_s() as i64;
        view.level = index
            .level
            .as_ref()
            .and_then(level_view)
            .filter(|level| level.publish_time > now.saturating_sub(23 * 3600));
        if let Some(level) = index.level.as_ref().filter(|l| {
            l.index_id == index.id
                && l.seq > 0
                && l.level > 0
                && l.cap_level > 0
                && l.publish_time >= now - i64::from(config.price_max_age_s())
                && l.publish_time <= now + 2
        }) {
            app.resume.insert(index.id, (level.level, level.cap_level));
        }
    }
    Ok(found)
}

fn members(spec: &IndexSpec) -> Vec<Pubkey> {
    spec.constituents[..usize::from(spec.n)]
        .iter()
        .map(|c| c.mint)
        .collect()
}

/// A creator controls both the JSON and the instruction parameters.
/// Refuse to pay for an index whose two definitions disagree.
fn published_rule(spec: &IndexSpec) -> Option<Rule> {
    let text = std::str::from_utf8(spec.rule.get(..usize::from(spec.rule_len))?).ok()?;
    let rule = Rule::parse(text).ok()?;
    let p = rule.params();
    (p.min_n == spec.min_n
        && p.top_n == spec.top_n
        && p.cap_bps == spec.cap_bps
        && p.impact_bps == spec.impact_bps
        && rule.filter.checks.is_empty()
        && rule.universe.megafilter.is_none())
    .then_some(rule)
}

/// Measures depth for every served index, and sends new weights where
/// they are due: a draft's first, the weekly set, or an emergency set
/// without a dead token. An index that is not served is not measured.
pub async fn depth_pass(config: &Config, app: &App) -> Result<()> {
    let now = feed_kit::now_s();
    let payer = payer_state(config).await?;
    let boards = boards(config, &payer).await?;
    let indices = refresh_chain(config, app, &payer).await?;
    for index in indices.iter().filter(|index| index.served) {
        let spec = &index.spec;
        let Some(mut rule) = published_rule(spec) else {
            tracing::warn!(index = index.id, "invalid or unsupported published rule");
            continue;
        };
        if spec.status == status::DRAFT && app.prepared.get(&rule.canonical()).is_some() {
            continue; // reconcile handles these without a second depth pass
        }
        let dead = index
            .state
            .as_ref()
            .map(|state| dead_constituents(state, &boards, now as i64))
            .unwrap_or_default();
        // A dead token is out for good: it is taken at its last price.
        rule.universe
            .exclude
            .extend(dead.iter().map(|mint| b58(mint)));
        let held: Vec<String> = members(spec).iter().map(|mint| b58(mint)).collect();
        let snapshot = match snapshot::build(&app.source, &rule, &held, now).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                tracing::warn!(index = index.id, %error, "depth pass failed for this index");
                continue;
            }
        };
        let history = history_of(&app.source, &snapshot).await.unwrap_or_default();

        let scheduled = spec.epoch == 0
            || (weekly_due(spec.rebalanced_at, now as i64)
                && now as i64 - spec.rebalanced_at >= REBALANCE_INTERVAL);
        if scheduled || !dead.is_empty() {
            let weights = snapshot.selection.weights();
            let emergency = !scheduled;
            let instruction = config.program.set_weights(
                &config.reporter.pubkey(),
                index.id,
                spec.epoch + 1,
                emergency,
                &weights,
            );
            match send(&config.l1, &config.reporter, &[instruction]).await {
                Ok(()) => tracing::info!(
                    index = index.id,
                    epoch = spec.epoch + 1,
                    emergency,
                    constituents = weights.len(),
                    "weights set"
                ),
                Err(error) => {
                    tracing::warn!(index = index.id, %error, "SetWeights failed; the next pass tries again")
                }
            }
        }
        if let Some(view) = app.indices.write().expect("index lock").get_mut(&index.id) {
            view.snapshot = Some(snapshot);
            view.history = history;
        }
    }
    Ok(())
}

/// Posts every price that is due, of the tokens served indices hold
/// ([`priced_mints`]) and of no other.
pub async fn price_tick(config: &Config, app: &App) -> Result<()> {
    let now = feed_kit::now_s();
    let payer = payer_state(config).await?;
    let boards = boards(config, &payer).await?;
    let indices = refresh_chain(config, app, &payer).await?;
    let mints: Vec<String> = priced_mints(&boards, &indices)
        .iter()
        .map(|mint| b58(mint))
        .collect();
    // What the last depth pass saw of each token: its spread across pools
    // and, while fresh, its price in the deepest one.
    let seen: HashMap<String, (Option<u16>, Option<f64>)> = {
        let views = app.indices.read().expect("index lock");
        views
            .values()
            .filter_map(|view| view.snapshot.as_ref())
            .flat_map(|snapshot| {
                let fresh = now.saturating_sub(snapshot.as_of) <= CROSS_CHECK_AGE_S;
                snapshot.tokens.iter().map(move |token| {
                    (
                        token.mint.clone(),
                        (
                            token.price_spread_bps,
                            token.pool_price_usd.filter(|_| fresh),
                        ),
                    )
                })
            })
            .collect()
    };
    let mut readings: HashMap<Pubkey, Reading> = HashMap::new();
    for chunk in mints.chunks(MULTI) {
        let path = format!(
            "onchain/networks/{}/tokens/multi/{}",
            cg::NETWORK,
            chunk.join(",")
        );
        for token in cg::tokens(&app.source.get(&path, &[]).await?)? {
            let (Some(price_usd), Ok(mint)) =
                (cg::positive(token.price_usd), pubkey(&token.address))
            else {
                continue;
            };
            let (spread, pool_price) = seen.get(&token.address).copied().unwrap_or((None, None));
            if pool_price.is_some_and(|other| !cross_checked(price_usd, other)) {
                tracing::warn!(
                    mint = token.address,
                    price_usd,
                    pool_price,
                    "the feed and the deepest pool disagree; not posted"
                );
                continue;
            }
            // ponytail: tokens/multi carries no observation time, so the
            // time of the request stands in for it. The source cache is
            // far shorter than the reporter's age limit.
            readings.insert(
                mint,
                Reading {
                    price_usd,
                    as_of: now,
                    conf_bps: spread.unwrap_or(DEFAULT_CONF_BPS),
                },
            );
        }
    }
    for board in &boards {
        for batch in plan_posts(board, &readings, now as i64) {
            let instruction =
                config
                    .program
                    .post_prices(&config.reporter.pubkey(), &payer, board.page, &batch);
            match send(&config.er, &config.reporter, &[instruction]).await {
                Ok(()) => app.last_landed.store(now, Ordering::Relaxed),
                Err(error) => tracing::warn!(page = board.page, %error, "PostPrices failed"),
            }
        }
    }
    Ok(())
}

/// Brings the rollup in line with Solana for every served index: a slot
/// for every constituent, a state for every active index, the spec's
/// weights loaded once prices are fresh, the `UpdateLevel` crank
/// scheduled, a nudge for a level that fell behind, and the daily `Roll`.
///
/// `Roll` has no crank. The program refuses it before a full day
/// (`RollTooSoon`) and Hydra parks a crank after ten failures in a row, so
/// one whose period is counted in slots of a guessed length never rolls.
/// `Roll` is permissionless: this sends it once [`roll_due`] says the
/// program would take it, and cancels a `Roll` crank left from before.
///
/// Whatever it makes in the rollup gets a fresh nonce, which the program
/// writes into the account's parent; this reads them back from there on
/// the next pass (and keeps the ones it just sent for the rest of this
/// one). A make that fails is simply tried again next pass, at a new nonce.
pub async fn reconcile(config: &Config, app: &App) -> Result<()> {
    let now = feed_kit::now_s() as i64;
    let program = &config.program;
    let reporter = config.reporter.pubkey();
    let mut payer = payer_state(config).await?;
    let mut boards = boards(config, &payer).await?;
    let all = refresh_chain(config, app, &payer).await?;
    // Only these are acted on. The rest are read, to be listed.
    let indices: Vec<&OnChain> = all.iter().filter(|index| index.served).collect();
    // Recover after a full rollup wipe with the delegated payer intact.
    // Finish page repairs before assigning any slots. Re-read the payer
    // next pass, including after a failed or ambiguous send.
    if indices.iter().any(|i| i.spec.status == status::ACTIVE) {
        let lost_board = payer.boards.iter().enumerate().position(|(page, nonce)| {
            *nonce != [0; 8] && !boards.iter().any(|b| usize::from(b.page) == page)
        });
        let lost_levels = indices.iter().find(|i| {
            i.spec.status == status::ACTIVE
                && i.level.is_none()
                && payer.levels[page_of(i.id) as usize] != [0; 8]
        });
        if lost_board.is_some() || lost_levels.is_some() {
            // Partial loss can strand slot references. Don't treat it as
            // a full reset, even if one RPC response was temporarily null.
            // Whoever's they are: a surviving state of an index that is
            // not served says as much about the rollup as a served one's.
            if boards.iter().any(|b| b.slots.iter().any(|s| s.refs != 0))
                || all.iter().any(|i| i.state_nonce() != [0; 8])
            {
                bail!("partial rollup loss: check page reads and surviving slot references");
            }
            for (kind, page) in [
                (page_kind::TOKEN_BOARD, lost_board.map(|p| p as u32)),
                (page_kind::LEVEL_BOARD, lost_levels.map(|i| page_of(i.id))),
            ] {
                if let Some(page) = page {
                    let make = program.init_page(&reporter, kind, page, &new_nonce(), &payer);
                    send(&config.er, &config.reporter, &[make]).await?;
                }
            }
            return Ok(());
        }
    }
    for index in indices {
        let spec = &index.spec;
        let mut state_nonce = index.state_nonce();
        if spec.status == status::DRAFT {
            let Some(rule) = published_rule(spec) else {
                continue;
            };
            let Some((snapshot, history)) = app.prepared.get(&rule.canonical()) else {
                continue;
            };
            if !snapshot.selection.active || spec.epoch != 0 {
                continue;
            }
            let first =
                program.set_weights(&reporter, index.id, 1, false, &snapshot.selection.weights());
            if let Err(error) = send(&config.l1, &config.reporter, &[first]).await {
                tracing::warn!(index = index.id, %error, "draft activation failed");
            } else if let Some(view) = app.indices.write().expect("index lock").get_mut(&index.id) {
                view.snapshot = Some(snapshot);
                view.history = history;
            }
            continue; // wait for the chain to report the new epoch
        }
        if spec.status != status::ACTIVE {
            // A suspended index's cranks can only fail now. (A retired one
            // is not served: its cranks and state are not this loop's.)
            if let Some(state) = index.state.as_ref().filter(|state| state.n > 0) {
                for kind in [crank_kind::UPDATE_LEVEL, crank_kind::ROLL] {
                    cancel_crank(config, kind, index.id, &state.cranks[usize::from(kind)]).await;
                }
            }
            continue;
        }
        let held = index.state.as_ref().filter(|state| state.n > 0);
        if held.is_some_and(|state| state.epoch == spec.epoch) {
            // In step. Schedule the level crank if it is missing or was
            // made for older weights (its replacement failed), then cancel
            // that one; roll the base once a day; and help the crank if
            // the level is behind.
            let state = held.expect("checked");
            let pages = pages_of(state);
            let named = state.cranks[usize::from(crank_kind::UPDATE_LEVEL)];
            if crank_epoch(&named) != state.epoch
                && schedule_crank(config, &payer, index.id, &state_nonce, &pages, state.epoch).await
            {
                cancel_crank(config, crank_kind::UPDATE_LEVEL, index.id, &named).await;
            }
            cancel_roll_crank(config, index.id, state).await;
            if roll_due(state, &boards, now) {
                let roll = program.roll(&payer, index.id, &state_nonce, &pages);
                match send(&config.er, &config.reporter, &[roll]).await {
                    Ok(()) => tracing::info!(index = index.id, "rolled"),
                    Err(error) => {
                        tracing::warn!(index = index.id, %error, "Roll failed; the next pass tries again")
                    }
                }
            }
            if index.level.as_ref().is_none_or(|level| {
                crank_lagging(level.updated_at, now, RECONCILE_EVERY.as_secs() as i64)
            }) {
                let _ = send(
                    &config.er,
                    &config.reporter,
                    &[program.update_level(&payer, index.id, &state_nonce, &pages)],
                )
                .await;
            }
            continue;
        }
        // The state is behind the spec (or new, or the rollup was reset).
        let mints = members(spec);
        let Some((places, new)) = assign_slots(&boards, &mints) else {
            // Another token page: the first the payer has no nonce for.
            if let Some(page) = payer.boards.iter().position(|nonce| *nonce == [0; 8]) {
                let make = program.init_page(
                    &reporter,
                    page_kind::TOKEN_BOARD,
                    page as u32,
                    &new_nonce(),
                    &payer,
                );
                if let Err(error) = send(&config.er, &config.reporter, &[make]).await {
                    tracing::warn!(page, %error, "InitPage (token page) failed; the next pass tries again");
                }
            }
            continue;
        };
        if !new.is_empty() {
            for (page, slot, mint) in new {
                let result = send(
                    &config.er,
                    &config.reporter,
                    &[program.set_token(&reporter, &payer, page, slot, &mint)],
                )
                .await;
                if result.is_ok() {
                    // Keep the next index in this pass from reusing the
                    // same slot. A newly assigned mint has no price yet.
                    if let Some(board) = boards.iter_mut().find(|board| board.page == page) {
                        board.slots[usize::from(slot)] = depthmark::state::TokenSlot {
                            mint,
                            ..Default::default()
                        };
                    }
                }
            }
            // The next price tick prices them; then the reseed passes.
            continue;
        }
        // The payer, as this pass knows it, says whether the level page
        // exists: another index on the same page may have made it already.
        let page = page_of(index.id);
        if payer.levels.get(page as usize) == Some(&[0; 8]) {
            let nonce = new_nonce();
            let make = program.init_page(&reporter, page_kind::LEVEL_BOARD, page, &nonce, &payer);
            match send(&config.er, &config.reporter, &[make]).await {
                // The program wrote the same nonce into the payer.
                Ok(()) => payer.levels[page as usize] = nonce,
                Err(error) => {
                    tracing::warn!(index = index.id, %error, "InitPage (level page) failed; the next pass tries again");
                    continue;
                }
            }
        }
        if index.state.is_none() {
            if state_nonce != [0; 8] {
                tracing::warn!(
                    index = index.id,
                    "state missing on a surviving level page, check slot references"
                );
                continue;
            }
            let nonce = new_nonce();
            let make =
                program.init_page(&reporter, page_kind::INDEX_STATE, index.id, &nonce, &payer);
            match send(&config.er, &config.reporter, &[make]).await {
                // The program wrote the same nonce into the level slot.
                Ok(()) => state_nonce = nonce,
                Err(error) => {
                    tracing::warn!(index = index.id, %error, "InitPage (state) failed; the next pass tries again");
                    continue;
                }
            }
        }
        if !reseed_ready(
            &boards,
            &mints,
            &places,
            now,
            i64::from(config.price_max_age_s()),
        ) {
            continue;
        }
        let mut pages: Vec<u8> = vec![];
        for page in places
            .iter()
            .map(|(page, _)| *page)
            .chain(held.map(pages_of).unwrap_or_default())
        {
            if !pages.contains(&page) {
                pages.push(page);
            }
        }
        // Prefer the surviving slot, then the last fresh pair seen before
        // a short full wipe. No data on a cold start means a base of 1,000.
        let resume = match (held, index.level.as_ref()) {
            (None, Some(level))
                if level.index_id == index.id
                    && level.seq > 0
                    && level.publish_time > now - 23 * 3600 =>
            {
                (level.level, level.cap_level)
            }
            (None, _) => app.resume.get(&index.id).unwrap_or_default(),
            _ => (0, 0),
        };
        match send(
            &config.er,
            &config.reporter,
            &[program.reseed(
                &reporter,
                &payer,
                index.id,
                &state_nonce,
                resume,
                config.price_max_age_s(),
                &places,
                &pages,
            )],
        )
        .await
        {
            Ok(()) => {
                let own: Vec<u8> =
                    places
                        .iter()
                        .map(|(page, _)| *page)
                        .fold(vec![], |mut pages, page| {
                            if !pages.contains(&page) {
                                pages.push(page);
                            }
                            pages
                        });
                // A fresh crank each epoch: the pages may have changed.
                if schedule_crank(config, &payer, index.id, &state_nonce, &own, spec.epoch).await {
                    // The crank this one replaces, whose nonce the state
                    // kept until now: on other pages it only fails, on the
                    // same pages it runs twice.
                    if let Some(old) = held {
                        let named = old.cranks[usize::from(crank_kind::UPDATE_LEVEL)];
                        cancel_crank(config, crank_kind::UPDATE_LEVEL, index.id, &named).await;
                    }
                }
                if let Some(old) = held {
                    cancel_roll_crank(config, index.id, old).await;
                }
            }
            Err(error) => {
                tracing::warn!(index = index.id, %error, "Reseed failed; the next pass tries again")
            }
        }
    }
    Ok(())
}

/// Schedules the index's `UpdateLevel` crank, the only crank an index
/// gets, for the weights of `epoch` at a fresh nonce ([`crank_nonce`]),
/// which the state keeps; true if it landed. It runs every
/// [`RECONCILE_EVERY`] of wall time, in slots of the length `run` measured.
async fn schedule_crank(
    config: &Config,
    payer: &Payer,
    id: u32,
    state_nonce: &Nonce,
    pages: &[u8],
    epoch: u32,
) -> bool {
    let kind = crank_kind::UPDATE_LEVEL;
    let schedule = config.program.schedule_crank(
        &config.reporter.pubkey(),
        payer,
        id,
        state_nonce,
        kind,
        config.update_every_slots(),
        0,
        &crank_nonce(epoch),
        pages,
    );
    match send(&config.er, &config.reporter, &[schedule]).await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(index = id, kind, %error, "ScheduleCrank failed; the next pass tries again and the service updates the level itself");
            false
        }
    }
}

/// Cancels the `Roll` crank the state names, if there still is one: a
/// service before this one scheduled it, and it can only fail.
async fn cancel_roll_crank(config: &Config, id: u32, state: &IndexState) {
    let named = state.cranks[usize::from(crank_kind::ROLL)];
    cancel_crank(config, crank_kind::ROLL, id, &named).await;
}

/// Cancels the index's crank of `kind` made at `nonce`, if it is still
/// there. Left alone it would hold its rent and keep running or failing: a
/// wallet cannot cancel it in the rollup, only the program can.
async fn cancel_crank(config: &Config, kind: u8, id: u32, nonce: &Nonce) {
    let program = &config.program;
    if *nonce == [0; 8]
        || !matches!(
            config.er.account(&program.crank(kind, id, nonce)).await,
            Ok(Some(_))
        )
    {
        return;
    }
    let cancel = program.cancel_crank(&config.reporter.pubkey(), kind, id, nonce);
    if let Err(error) = send(&config.er, &config.reporter, &[cancel]).await {
        tracing::warn!(index = id, kind, %error, "CancelCrank failed; the next pass tries again");
    }
}

/// Reads the payer's balance in the rollup into `/status`. On a failed read
/// the last reading stays, with its time.
pub async fn refresh_payer(er: &Rpc, app: &App) -> Result<()> {
    let Some(address) = app
        .payer
        .read()
        .expect("payer lock")
        .as_ref()
        .map(|payer| payer.address.clone())
    else {
        return Ok(());
    };
    let result = er
        .call(
            "getBalance",
            json!([address, { "commitment": "confirmed" }]),
        )
        .await?;
    let lamports = result["value"].as_u64().context("getBalance: no value")?;
    if let Some(payer) = app.payer.write().expect("payer lock").as_mut() {
        payer.rollup_lamports = Some(lamports);
        payer.read_at = feed_kit::now_s();
    }
    Ok(())
}

/// Reads the reporter's balance on Solana into `/status`: it pays the fee
/// of every `SetWeights` and tops up the payer. On a failed read the last
/// reading stays.
pub async fn refresh_reporter(l1: &Rpc, app: &App) -> Result<()> {
    let Some(address) = app
        .reporter
        .read()
        .expect("reporter lock")
        .as_ref()
        .map(|reporter| reporter.address.clone())
    else {
        return Ok(());
    };
    let result = l1
        .call(
            "getBalance",
            json!([address, { "commitment": "confirmed" }]),
        )
        .await?;
    let lamports = result["value"].as_u64().context("getBalance: no value")?;
    if let Some(reporter) = app.reporter.write().expect("reporter lock").as_mut() {
        reporter.lamports = Some(lamports);
    }
    Ok(())
}

/// Runs until the process ends.
pub async fn run(mut config: Config, app: Arc<App>, budget: &Budget) -> Result<()> {
    // Refuse a polling plan the key cannot carry before the first call.
    budget.plan(&config.polls())?;
    app.previews_per_hour
        .store(preview_allowance(&budget.status()), Ordering::Relaxed);
    let registry: Registry = config
        .l1
        .account(&config.program.registry())
        .await?
        .and_then(|bytes| read(&bytes))
        .ok_or_else(|| anyhow!("no registry: is the program initialised?"))?;
    // In single-ledger mode even failed posts could persist the price data.
    config.er.require_rollup(&registry.validator).await?;
    if config.er_url == config.l1_url || config.er_url == config.send_url {
        bail!("ER_RPC_URL must be separate from the Solana read and send endpoints");
    }
    // Crank periods are slots; what is wanted is seconds.
    config.slot_ms = if config.slot_ms == 0.0 {
        let (slots, elapsed) = slots_over(&config.er, SLOT_SAMPLE).await?;
        slot_ms(elapsed, slots)?
    } else {
        checked_slot_ms(config.slot_ms)?
    };
    tracing::info!(
        slot_ms = config.slot_ms,
        update_every_slots = config.update_every_slots(),
        pinned = ?config.pinned,
        "rollup slot time"
    );
    *app.slot_ms.write().expect("slot lock") = Some(config.slot_ms);
    *app.pinned.write().expect("pinned lock") = config.pinned.clone();
    *app.reporter.write().expect("reporter lock") = Some(ReporterStatus {
        address: b58(&config.reporter.pubkey()),
        lamports: None,
    });
    *app.payer.write().expect("payer lock") = Some(PayerStatus {
        address: b58(&config.program.payer()),
        min_lamports: (config.payer_min_sol * LAMPORTS_PER_SOL) as u64,
        ..PayerStatus::default()
    });
    tokio::spawn(Arc::new(config.topup()?).run(TOPUP_EVERY));
    let config = Arc::new(config);
    let server = tokio::spawn(feed_kit::status::serve(
        config.bind,
        crate::http::router(app.clone(), u64::from(config.price_max_age_s())),
    ));
    let depth = {
        let (config, app) = (config.clone(), app.clone());
        tokio::spawn(async move {
            let mut every = tokio::time::interval(config.depth_every);
            loop {
                every.tick().await;
                if let Err(error) = depth_pass(&config, &app).await {
                    tracing::warn!(%error, "depth pass failed");
                }
            }
        })
    };
    let prices = {
        let (config, app) = (config.clone(), app.clone());
        tokio::spawn(async move {
            let mut every = tokio::time::interval(config.price_every);
            loop {
                every.tick().await;
                if let Err(error) = price_tick(&config, &app).await {
                    tracing::warn!(%error, "price tick failed");
                }
                if let Err(error) = refresh_payer(&config.er, &app).await {
                    tracing::warn!(%error, "reading the payer's balance failed");
                }
                if let Err(error) = refresh_reporter(&config.l1, &app).await {
                    tracing::warn!(%error, "reading the reporter's balance failed");
                }
            }
        })
    };
    let levels = {
        let (config, app) = (config.clone(), app.clone());
        tokio::spawn(async move {
            let mut every = tokio::time::interval(RECONCILE_EVERY);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                every.tick().await;
                app.purge(feed_kit::now_s());
                if let Err(error) = reconcile(&config, &app).await {
                    tracing::warn!(%error, "reconcile failed");
                }
            }
        })
    };
    tokio::select! {
        result = server => result??,
        result = depth => result?,
        result = prices => result?,
        result = levels => result?,
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use depthmark::state::{StateConstituent, TokenSlot, MAX_CONSTITUENTS, TOKENS_PER_PAGE};
    use serde_json::Value;
    use std::sync::Mutex;

    fn board(page: u8, slots: &[(usize, TokenSlot)]) -> TokenBoard {
        let mut board = TokenBoard {
            disc: *b"DMTOKENS",
            version: 1,
            bump: 255,
            page,
            _pad: [0; 5],
            slots: [TokenSlot::default(); TOKENS_PER_PAGE],
        };
        for (i, slot) in slots {
            board.slots[*i] = *slot;
        }
        board
    }

    fn priced(mint: u8, publish_time: i64) -> TokenSlot {
        TokenSlot {
            mint: [mint; 32],
            price: 1_000_000,
            publish_time,
            seq: 1,
            ..TokenSlot::default()
        }
    }

    fn state(places: &[(u8, u8, u8)]) -> IndexState {
        let mut c = [StateConstituent::default(); MAX_CONSTITUENTS];
        for (i, (mint, page, slot)) in places.iter().enumerate() {
            c[i] = StateConstituent {
                mint: [*mint; 32],
                page: *page,
                slot: *slot,
                ..StateConstituent::default()
            };
        }
        IndexState {
            disc: *b"DMSTATE_",
            version: 1,
            bump: 255,
            n: places.len() as u8,
            _pad: 0,
            epoch: 1,
            base_level: 0,
            base_cap_level: 0,
            base_time: 0,
            id: 1,
            max_age_s: 30,
            _pad2: [0; 2],
            cranks: [[0; 8]; 2],
            c,
        }
    }

    #[test]
    fn a_nonce_is_never_all_zeros_and_never_the_last_one() {
        let nonces: Vec<Nonce> = (0..64).map(|_| new_nonce()).collect();
        assert!(nonces.iter().all(|nonce| *nonce != [0; 8]));
        for (i, nonce) in nonces.iter().enumerate() {
            assert!(!nonces[..i].contains(nonce), "a nonce came twice");
        }
    }

    #[test]
    fn a_token_without_a_price_for_half_an_hour_is_dead() {
        let now = 10_000;
        let retired = TokenSlot {
            flags: TOKEN_RETIRED,
            ..priced(3, now)
        };
        let boards = [
            board(
                0,
                &[
                    (0, priced(1, now - 1_800)),
                    (1, priced(2, now - 1_801)),
                    (2, retired),
                ],
            ),
            board(1, &[(5, priced(4, now))]),
        ];
        let state = state(&[(1, 0, 0), (2, 0, 1), (3, 0, 2), (4, 1, 5)]);
        // Half an hour exactly is still alive; a second more, or a retired
        // slot, is not.
        assert_eq!(dead_constituents(&state, &boards, now), [[2; 32], [3; 32]]);
        // A page that was not read says nothing about its tokens.
        assert_eq!(
            dead_constituents(&state, &boards[1..], now),
            Vec::<Pubkey>::new()
        );
        // Nor does a slot that now holds another token: the reseed deals
        // with that, not an emergency.
        let moved = [board(0, &[(0, priced(9, 0))])];
        assert!(dead_constituents(&state, &moved, now).is_empty());
    }

    #[test]
    fn a_reseed_waits_for_every_price_to_be_fresh() {
        let now = 10_000;
        let boards = [
            board(0, &[(0, priced(1, now - 30)), (1, priced(2, now))]),
            board(1, &[(5, priced(4, now))]),
        ];
        let mints = [[1; 32], [2; 32], [4; 32]];
        let places = [(0, 0), (0, 1), (1, 5)];
        assert!(reseed_ready(&boards, &mints, &places, now, 30));
        // One second older than the index accepts.
        assert!(!reseed_ready(&boards, &mints, &places, now + 1, 30));
        // The slot holds another token, or the page is missing.
        assert!(!reseed_ready(
            &boards,
            &[[1; 32], [9; 32], [4; 32]],
            &places,
            now,
            30
        ));
        assert!(!reseed_ready(&boards[..1], &mints, &places, now, 30));
        // Named but never priced, or retired.
        let unpriced = TokenSlot {
            price: 0,
            ..priced(1, now)
        };
        assert!(!reseed_ready(
            &[board(0, &[(0, unpriced)])],
            &mints[..1],
            &places[..1],
            now,
            30
        ));
        let retired = TokenSlot {
            flags: TOKEN_RETIRED,
            ..priced(1, now)
        };
        assert!(!reseed_ready(
            &[board(0, &[(0, retired)])],
            &mints[..1],
            &places[..1],
            now,
            30
        ));
        // A place for every mint.
        assert!(!reseed_ready(&boards, &mints, &places[..2], now, 30));
    }

    /// A JSON-RPC server on a free local port: answers each method from
    /// `answers`, refuses any other, and records every request.
    async fn rpc_server(answers: Vec<(&'static str, Value)>) -> (String, Arc<Mutex<Vec<Value>>>) {
        let seen = Arc::new(Mutex::new(vec![]));
        let answers: Arc<HashMap<&str, Value>> = Arc::new(answers.into_iter().collect());
        let record = seen.clone();
        let app = axum::Router::new().route(
            "/",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let (record, answers) = (record.clone(), answers.clone());
                async move {
                    record.lock().unwrap().push(body.clone());
                    let method = body["method"].as_str().unwrap_or_default();
                    axum::Json(match answers.get(method) {
                        Some(result) => json!({"jsonrpc": "2.0", "id": body["id"], "result": result}),
                        None => json!({"jsonrpc": "2.0", "id": body["id"], "error": {"code": -32601, "message": "no such method"}}),
                    })
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, seen)
    }

    fn balance(lamports: u64) -> Value {
        json!({"context": {"slot": 1}, "value": lamports})
    }

    fn methods(seen: &Mutex<Vec<Value>>) -> Vec<String> {
        seen.lock()
            .unwrap()
            .iter()
            .map(|request| request["method"].as_str().unwrap_or_default().to_string())
            .collect()
    }

    fn config(l1: &str, er: &str) -> Config {
        Config {
            program: Program { id: [9; 32] },
            l1: Rpc::new(l1).unwrap(),
            er: Rpc::new(er).unwrap(),
            l1_url: l1.into(),
            send_url: l1.into(),
            er_url: er.into(),
            // A throwaway key from a fixed seed: nothing here is real.
            reporter: Keypair::from_seed(&[5; 32]),
            price_every: Duration::from_secs(60),
            depth_every: Duration::from_secs(7_200),
            bind: "127.0.0.1:0".parse().unwrap(),
            payer_min_sol: 0.05,
            payer_topup_sol: 0.1,
            // `devnet-as`, and the one index the tests below keep alive.
            slot_ms: 10.0,
            pinned: vec![1],
        }
    }

    type DecodedInstruction = (usize, Vec<usize>, Vec<u8>);

    /// The account keys and the instructions `(program, accounts, data)`
    /// of a legacy wire transaction, as the kit signs them.
    fn decode(wire: &[u8]) -> (Vec<Pubkey>, Vec<DecodedInstruction>) {
        let short = |at: &mut usize| {
            let (mut value, mut shift) = (0usize, 0);
            loop {
                let byte = wire[*at];
                *at += 1;
                value |= usize::from(byte & 0x7f) << shift;
                if byte & 0x80 == 0 {
                    return value;
                }
                shift += 7;
            }
        };
        let mut at = 0;
        at += 64 * short(&mut at) + 3;
        let count = short(&mut at);
        let keys = (0..count)
            .map(|i| wire[at + 32 * i..at + 32 * (i + 1)].try_into().unwrap())
            .collect();
        at += 32 * count + 32;
        let mut instructions = vec![];
        for _ in 0..short(&mut at) {
            let program = usize::from(wire[at]);
            at += 1;
            let n = short(&mut at);
            let accounts = wire[at..at + n].iter().map(|i| usize::from(*i)).collect();
            at += n;
            let n = short(&mut at);
            instructions.push((program, accounts, wire[at..at + n].to_vec()));
            at += n;
        }
        (keys, instructions)
    }

    async fn until(what: &str, done: impl Fn() -> bool) {
        for _ in 0..250 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("timed out waiting for {what}");
    }

    #[tokio::test]
    async fn a_low_payer_is_topped_up_from_the_reporters_key() {
        let (l1, l1_seen) = rpc_server(vec![
            ("getBalance", balance(10_000_000_000)),
            (
                "getLatestBlockhash",
                json!({"context": {"slot": 1}, "value": {"blockhash": b58(&[7; 32]), "lastValidBlockHeight": 100}}),
            ),
            ("sendTransaction", json!("sig")),
        ])
        .await;
        // 0.049 SOL in the rollup: under the 0.05 minimum.
        let (er, er_seen) = rpc_server(vec![("getBalance", balance(49_000_000))]).await;
        let config = config(&l1, &er);
        let job = tokio::spawn(Arc::new(config.topup().unwrap()).run(Duration::from_secs(3_600)));
        until("the top-up", || {
            methods(&l1_seen).contains(&"sendTransaction".into())
        })
        .await;
        job.abort();

        // The rollup balance asked about is the payer's.
        let asked = er_seen.lock().unwrap()[0]["params"][0].clone();
        assert_eq!(asked, json!(b58(&config.program.payer())));

        let sent = l1_seen
            .lock()
            .unwrap()
            .iter()
            .find(|request| request["method"] == "sendTransaction")
            .cloned()
            .unwrap();
        use base64::Engine;
        let wire = base64::engine::general_purpose::STANDARD
            .decode(sent["params"][0].as_str().unwrap())
            .unwrap();
        let (keys, instructions) = decode(&wire);
        // Paid and signed by the reporter's key.
        assert_eq!(keys[0], config.reporter.pubkey());
        assert_eq!(instructions.len(), 1);
        let (program, accounts, data) = &instructions[0];
        // MagicBlock's delegated lamports transfer, to the payer, of 0.1 SOL.
        assert_eq!(
            b58(&keys[*program]),
            "SPLxh1LVZzEkX99H6rqYizhytLWPZVV296zyYDPagv2"
        );
        assert_eq!(keys[accounts[0]], config.reporter.pubkey());
        assert_eq!(keys[accounts[9]], config.program.payer());
        assert_eq!(data[0], 20);
        assert_eq!(
            u64::from_le_bytes(data[1..9].try_into().unwrap()),
            100_000_000
        );
    }

    #[tokio::test]
    async fn a_funded_payer_is_left_alone() {
        let (l1, l1_seen) = rpc_server(vec![("getBalance", balance(10_000_000_000))]).await;
        // Exactly the minimum is enough.
        let (er, er_seen) = rpc_server(vec![("getBalance", balance(50_000_000))]).await;
        let job = tokio::spawn(
            Arc::new(config(&l1, &er).topup().unwrap()).run(Duration::from_secs(3_600)),
        );
        until("the balance read", || !er_seen.lock().unwrap().is_empty()).await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        job.abort();
        assert!(methods(&l1_seen).is_empty(), "{:?}", methods(&l1_seen));
    }

    #[tokio::test]
    async fn the_status_follows_the_payers_rollup_balance() {
        let (er, _) = rpc_server(vec![("getBalance", balance(1_234))]).await;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        // Before the service knows its payer there is nothing to read.
        refresh_payer(&Rpc::new(&er).unwrap(), &app).await.unwrap();
        assert!(app.payer.read().unwrap().is_none());

        *app.payer.write().unwrap() = Some(PayerStatus {
            address: b58(&[1; 32]),
            min_lamports: 2_000,
            ..PayerStatus::default()
        });
        refresh_payer(&Rpc::new(&er).unwrap(), &app).await.unwrap();
        let payer = app.payer.read().unwrap().clone().unwrap();
        assert_eq!(payer.rollup_lamports, Some(1_234));
        assert!(payer.low() && payer.read_at > 0);

        // A failed read keeps the last reading.
        let (broken, _) = rpc_server(vec![]).await;
        assert!(refresh_payer(&Rpc::new(&broken).unwrap(), &app)
            .await
            .is_err());
        assert_eq!(
            app.payer.read().unwrap().as_ref().unwrap().rollup_lamports,
            Some(1_234)
        );
    }

    #[test]
    fn payer_amounts_are_checked() {
        // Read from variables only this test sets.
        std::env::set_var("DEPTHMARK_TEST_SOL", "0.25");
        assert_eq!(sol("DEPTHMARK_TEST_SOL", 1.0).unwrap(), 0.25);
        for bad in ["0", "-1", "abc", "NaN", "1000", ""] {
            std::env::set_var("DEPTHMARK_TEST_SOL", bad);
            assert!(sol("DEPTHMARK_TEST_SOL", 1.0).is_err(), "{bad}");
        }
        std::env::remove_var("DEPTHMARK_TEST_SOL");
        assert_eq!(sol("DEPTHMARK_TEST_SOL", 0.05).unwrap(), 0.05);
    }

    /// Round 2 suspected that `/healthz` flaps: feed-kit's route answers
    /// 503 once no post has landed for 30 s, and prices land once a minute.
    #[tokio::test]
    async fn health_holds_between_two_price_ticks() {
        use axum::{body::Body, http::Request, http::StatusCode};
        use tower::ServiceExt;

        let config = config("http://127.0.0.1:1", "http://127.0.0.1:2");
        let every = config.price_every.as_secs();
        let app = App::new(crate::source::Source::Dir(".".into()), None);
        // As `run` builds it.
        let max_silence_s = u64::from(config.price_max_age_s());
        let health = |app: Arc<App>| async move {
            crate::http::router(app, max_silence_s)
                .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status()
        };
        // A reporter that lands a post every tick: its last post is up to
        // one interval old, plus the seconds the next tick takes to land.
        for age in [1, every / 2, every - 1, every + 15] {
            app.last_landed
                .store(feed_kit::now_s() - age, Ordering::Relaxed);
            assert_eq!(
                health(app.clone()).await,
                StatusCode::OK,
                "unhealthy {age} s after a post, with posts due every {every} s"
            );
        }
        // One that missed two ticks is down: every index's prices are stale.
        app.last_landed
            .store(feed_kit::now_s() - 2 * every - 1, Ordering::Relaxed);
        assert_eq!(health(app.clone()).await, StatusCode::SERVICE_UNAVAILABLE);
    }

    #[test]
    fn a_price_posted_at_one_tick_is_fresh_until_the_next_lands() {
        use crate::reporter::decide_post;
        use depthmark::{level::Totals, state::WEIGHT_ONE};

        let config = config("http://127.0.0.1:1", "http://127.0.0.1:2");
        let every = config.price_every.as_secs() as i64;
        let tick = 1_796_817_600;
        // What `price_tick` posts for a token at one tick...
        let empty = TokenSlot {
            mint: [1; 32],
            ..TokenSlot::default()
        };
        let reading = Reading {
            price_usd: 2.5,
            as_of: tick as u64,
            conf_bps: 20,
        };
        let (_, price, conf_bps, publish_time) = decide_post(0, &empty, &reading, tick).unwrap();
        let posted = TokenSlot {
            price,
            conf_bps,
            publish_time,
            seq: 1,
            ..empty
        };
        // ...is what `UpdateLevel` values it at until the next tick's post
        // lands, some seconds after that tick.
        let held = StateConstituent {
            mint: [1; 32],
            base_price: price,
            dw_sell: WEIGHT_ONE,
            dw_cap: WEIGHT_ONE,
            ..StateConstituent::default()
        };
        let max_age = i64::from(config.price_max_age_s());
        for now in [tick + every / 2, tick + every + 10] {
            let mut totals = Totals::default();
            totals.add(&held, &posted, now, max_age).unwrap();
            assert_eq!(
                (totals.live, totals.flags(1)),
                (1, 0),
                "stale {} s after its post: every index halts",
                now - tick
            );
        }
        // The program takes it, and a price that missed two ticks is stale.
        assert!((5..=900).contains(&config.price_max_age_s()));
        let mut totals = Totals::default();
        totals
            .add(&held, &posted, tick + 3 * every, max_age)
            .unwrap();
        assert_eq!(totals.live, 0);
    }

    #[test]
    fn previews_are_rationed_to_what_the_polling_leaves() {
        let polls = config("http://127.0.0.1:1", "http://127.0.0.1:2").polls();
        // The hackathon key, with the service's own polling planned on it.
        let budget = Budget::new(500, 500_000);
        budget.plan(&polls).unwrap();
        let status = budget.status();
        let per_hour = preview_allowance(&status);
        // A preview may spend a depth pass's worth of calls: a month of
        // previews at the allowance fits what the polling leaves.
        let spare = status.monthly - status.planned_per_month;
        assert!(
            u64::from(per_hour) * 30 * 24 * u64::from(DEPTH_PASS_CALLS) <= spare,
            "{per_hour} previews an hour spend more than the {spare} calls the prices leave"
        );
        assert_eq!(per_hour, 1);
        // A budget the polling fills leaves none.
        let full = Budget::new(500, status.planned_per_month);
        full.plan(&polls).unwrap();
        assert_eq!(preview_allowance(&full.status()), 0);
    }

    #[tokio::test]
    async fn the_service_rations_previews_from_its_budget_when_it_starts() {
        // No registry to read: `run` stops there, after the budget's checks.
        let (url, _) = rpc_server(vec![]).await;
        let app = App::new(crate::source::Source::Dir("/nonexistent".into()), None);
        let budget = Budget::new(500, 500_000);
        assert!(run(config(&url, &url), app.clone(), &budget).await.is_err());
        assert_eq!(app.previews_per_hour.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn live_service_stops_before_funding_or_posting_to_the_wrong_ledger() {
        use crate::chain::tests::{fixture, unhex};
        let bytes = unhex(fixture()["samples"]["registry"]["hex"].as_str().unwrap());
        let mut registry = read::<Registry>(&bytes).unwrap();
        let chain = Arc::new(Mutex::new(Chain::default()));
        let l1 = chain_server([9; 32], chain.clone()).await;
        let (er, seen) =
            rpc_server(vec![("getIdentity", json!({"identity": b58(&[8; 32])}))]).await;
        for validator in [[0; 32], [7; 32]] {
            registry.validator = validator;
            let config = config(&l1, &er);
            chain
                .lock()
                .unwrap()
                .accounts
                .insert(config.program.registry(), raw(&registry));
            let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
            let budget = Budget::new(500, 500_000);
            let result = run(config, app.clone(), &budget);
            let error = tokio::time::timeout(Duration::from_secs(3), result)
                .await
                .unwrap()
                .unwrap_err();
            assert!(error.to_string().contains("validator"));
            assert!(app.payer.read().unwrap().is_none());
        }
        assert!(chain.lock().unwrap().sent.is_empty());
        assert_eq!(methods(&seen), ["getIdentity"]);
    }

    /// What a chain server holds: accounts by address, the transactions
    /// sent to it (the program's opcode and the wire bytes), and the
    /// opcodes whose transactions it lets fail.
    #[derive(Default)]
    struct Chain {
        accounts: HashMap<Pubkey, Vec<u8>>,
        sent: Vec<(u8, Vec<u8>)>,
        fail: Vec<u8>,
        statuses: HashMap<String, bool>,
    }

    /// A JSON-RPC server for both layers: account reads from the shared
    /// `Chain`, and every transaction lands at once unless its opcode for
    /// `program` is one `Chain::fail` names.
    async fn chain_server(program: Pubkey, chain: Arc<Mutex<Chain>>) -> String {
        use base64::Engine;
        let b64 = base64::engine::general_purpose::STANDARD;
        let app = axum::Router::new().route(
            "/",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let chain = chain.clone();
                async move {
                    let mut chain = chain.lock().unwrap();
                    let params = &body["params"];
                    let result = match body["method"].as_str().unwrap_or_default() {
                        "getMultipleAccounts" => {
                            let value: Vec<Value> = params[0]
                                .as_array()
                                .unwrap()
                                .iter()
                                .map(|key| {
                                    let key = pubkey(key.as_str().unwrap()).unwrap();
                                    chain.accounts.get(&key).map_or(Value::Null, |data| {
                                        json!({"data": [b64.encode(data), "base64"], "owner": b58(&program), "lamports": 1, "executable": false, "rentEpoch": 0})
                                    })
                                })
                                .collect();
                            json!({"context": {"slot": 1}, "value": value})
                        }
                        "getLatestBlockhash" => {
                            json!({"context": {"slot": 1}, "value": {"blockhash": b58(&[7; 32]), "lastValidBlockHeight": 100}})
                        }
                        "sendTransaction" => {
                            let wire = b64.decode(params[0].as_str().unwrap()).unwrap();
                            let (keys, instructions) = decode(&wire);
                            let opcode = instructions
                                .iter()
                                .find(|(at, _, _)| keys[*at] == program)
                                .map_or(u8::MAX, |(_, _, data)| data[0]);
                            let signature = b58(&wire[1..65]);
                            let landed = !chain.fail.contains(&opcode);
                            chain.statuses.insert(signature.clone(), landed);
                            chain.sent.push((opcode, wire));
                            json!(signature)
                        }
                        "getSignatureStatuses" => {
                            let status = chain
                                .statuses
                                .get(params[0][0].as_str().unwrap())
                                .map_or(Value::Null, |landed| {
                                    let err = if *landed {
                                        Value::Null
                                    } else {
                                        json!({"InstructionError": [0, {"Custom": 1}]})
                                    };
                                    json!({"slot": 1, "err": err})
                                });
                            json!({"context": {"slot": 1}, "value": [status]})
                        }
                        _ => Value::Null,
                    };
                    axum::Json(json!({"jsonrpc": "2.0", "id": body["id"], "result": result}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        url
    }

    /// An account's bytes as the program lays them out.
    fn raw<T: Copy>(value: &T) -> Vec<u8> {
        // SAFETY: the program's layouts are `repr(C)` with no implicit
        // padding (`state.rs`).
        unsafe { std::slice::from_raw_parts((value as *const T).cast::<u8>(), size_of::<T>()) }
            .to_vec()
    }

    /// The nonce a `ScheduleCrank` sent, and its kind.
    fn scheduled(wire: &[u8]) -> (u8, Nonce) {
        let (_, instructions) = decode(wire);
        let data = &instructions[0].2;
        (data[1], data[18..26].try_into().unwrap())
    }

    /// The runbook: "A make that fails (`AddressTaken` included) is tried
    /// again on the next pass at another nonce." After a rebalance the
    /// reseed lands and the state still names the cranks of the old
    /// weights until their replacements land; if a replacement fails, a
    /// later pass must make it and cancel the crank it replaces, which on
    /// other pages only fails (Hydra parks it, its rent locked).
    #[tokio::test]
    async fn a_crank_whose_replacement_did_not_land_is_made_on_a_later_pass() {
        let config_program = config("http://127.0.0.1:1", "http://127.0.0.1:1").program;
        let chain = Arc::new(Mutex::new(Chain::default()));
        let url = chain_server(config_program.id, chain.clone()).await;
        let config = config(&url, &url);
        let program = config.program;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        let now = feed_kit::now_s() as i64;
        // The cranks of the weights before, as the state names them: the
        // second a `Roll` crank, which a service before this one made.
        let old = [[0xC0; 8], [0xC1; 8]];
        // Rebalanced to epoch 2 on Solana; the state holds epoch 1.
        let mut world = world(now);
        world.spec.epoch = 2;
        world.held.cranks = old;
        let (spec, mut held, state_nonce) = (world.spec, world.held, world.state_nonce);
        {
            let mut chain = chain.lock().unwrap();
            world.install(&program, &mut chain);
            for (kind, nonce) in old.iter().enumerate() {
                chain
                    .accounts
                    .insert(program.crank(kind as u8, 1, nonce), vec![0; 322]);
            }
            // The replacement fails.
            chain.fail = vec![depthmark::opcode::SCHEDULE_CRANK];
        }
        reconcile(&config, &app).await.unwrap();
        use depthmark::opcode::{CANCEL_CRANK, RESEED, SCHEDULE_CRANK};
        assert_eq!(
            opcodes(&chain),
            [RESEED, SCHEDULE_CRANK, CANCEL_CRANK],
            "the reseed lands, the replacement does not, and the Roll crank goes"
        );
        {
            // What the chain holds now: the state at epoch 2, still naming
            // the old cranks, of which the level's still exists.
            let mut chain = chain.lock().unwrap();
            let cancelled = chain.sent.last().unwrap().1.clone();
            assert!(decode(&cancelled)
                .0
                .contains(&program.crank(crank_kind::ROLL, 1, &old[1])));
            chain
                .accounts
                .remove(&program.crank(crank_kind::ROLL, 1, &old[1]));
            held.epoch = 2;
            chain
                .accounts
                .insert(program.state(1, &state_nonce), raw(&held));
            chain.fail.clear();
            chain.sent.clear();
        }

        reconcile(&config, &app).await.unwrap();
        let sent = chain.lock().unwrap().sent.clone();
        let made: Vec<(u8, Nonce)> = sent
            .iter()
            .filter(|(op, _)| *op == SCHEDULE_CRANK)
            .map(|(_, wire)| scheduled(wire))
            .collect();
        assert_eq!(
            made.iter().map(|(kind, _)| *kind).collect::<Vec<_>>(),
            [crank_kind::UPDATE_LEVEL],
            "a later pass makes the level crank for the new weights, and no other: {:?}",
            opcodes(&chain)
        );
        assert_eq!(
            sent.iter().filter(|(op, _)| *op == CANCEL_CRANK).count(),
            1,
            "and cancels the one it replaces"
        );
        // Eight seconds of 10 ms slots.
        let every =
            |wire: &[u8]| u64::from_le_bytes(decode(wire).1[0].2[2..10].try_into().unwrap());
        assert_eq!(every(&sent[0].1), 800);

        // Once the chain names the new cranks, a pass leaves them alone.
        {
            let mut chain = chain.lock().unwrap();
            for (kind, nonce) in &made {
                held.cranks[usize::from(*kind)] = *nonce;
                chain
                    .accounts
                    .insert(program.crank(*kind, 1, nonce), vec![0; 322]);
            }
            chain
                .accounts
                .remove(&program.crank(crank_kind::UPDATE_LEVEL, 1, &old[0]));
            chain
                .accounts
                .insert(program.state(1, &state_nonce), raw(&held));
            chain.sent.clear();
        }
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());

        // The next rebalance's replacements land with the reseed: the pass
        // after it leaves them alone too.
        let mut spec = spec;
        spec.epoch = 3;
        chain
            .lock()
            .unwrap()
            .accounts
            .insert(program.spec(1), raw(&spec));
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), [RESEED, SCHEDULE_CRANK, CANCEL_CRANK]);
        {
            let mut chain = chain.lock().unwrap();
            held.epoch = 3;
            let sent = chain.sent.clone();
            for (_, wire) in sent.iter().filter(|(op, _)| *op == SCHEDULE_CRANK) {
                let (kind, nonce) = scheduled(wire);
                held.cranks[usize::from(kind)] = nonce;
            }
            chain
                .accounts
                .insert(program.state(1, &state_nonce), raw(&held));
            chain.sent.clear();
        }
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
    }

    #[test]
    fn the_default_polling_fits_the_hackathon_key() {
        let mut config = config("http://127.0.0.1:1", "http://127.0.0.1:2");
        let month = |config: &Config| -> u64 { config.polls().iter().map(Poll::per_month).sum() };
        // One pinned index: a price call a minute (its 25 constituents at
        // most fit one request) and 300 calls a depth pass, every 2 hours.
        assert_eq!(month(&config), 43_200 + 108_000);
        // Three, measured every 4 hours: 75 mints are 3 calls a tick, and
        // a pass is 900 calls.
        config.pinned = vec![2, 3, 4];
        config.depth_every = Duration::from_secs(14_400);
        let calls: Vec<u32> = config.polls().iter().map(|poll| poll.calls).collect();
        assert_eq!(calls, [3, 900]);
        assert_eq!(month(&config), 129_600 + 162_000);
        assert!(Budget::new(500, 500_000).plan(&config.polls()).is_ok());
        // The demo plan's 10,000 calls a month cannot carry it, and the
        // service says so at startup instead of running dry mid-month.
        assert!(Budget::new(30, 10_000).plan(&config.polls()).is_err());
        // Nothing pinned is nothing polled: the service starts on any key.
        config.pinned = vec![];
        assert_eq!(month(&config), 0);
        assert!(Budget::new(30, 10_000).plan(&config.polls()).is_ok());
        // A request carries 30 mints.
        let per_tick: Vec<u32> = [0, 1, 30, 31, 60, 61].map(price_calls).to_vec();
        assert_eq!(per_tick, [0, 1, 1, 2, 2, 3]);
    }

    #[tokio::test]
    async fn retained_payer_rebuilds_its_pages_then_reseeds_from_last_fresh_level() {
        use crate::chain::tests::{fixture, unhex};
        use depthmark::opcode::{INIT_PAGE, RESEED, SCHEDULE_CRANK};
        let chain = Arc::new(Mutex::new(Chain::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let p = config.program;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        let f = fixture();
        let sample = |name: &str| unhex(f["samples"][name]["hex"].as_str().unwrap());
        let spec = read::<IndexSpec>(&sample("spec")).unwrap();
        let mut payer = read::<Payer>(&sample("payer")).unwrap();
        payer.boards[1] = [0; 8];
        let old_board = p.board(0, &payer.boards[0]);
        let old_levels = p.levels(0, &payer.levels[0]);
        let mut levels = read::<LevelBoard>(&sample("levels")).unwrap();
        let now = feed_kit::now_s() as i64;
        levels.slots[1].publish_time = now;
        let pair = (levels.slots[1].level, levels.slots[1].cap_level);
        {
            let mut chain = chain.lock().unwrap();
            chain.accounts.insert(p.registry(), sample("registry"));
            chain.accounts.insert(p.payer(), raw(&payer));
            chain.accounts.insert(p.spec(1), raw(&spec));
            chain.accounts.insert(old_levels, raw(&levels));
        }
        // A missing board beside a still-referenced state could be a
        // partial RPC read. No replacement in that case.
        assert!(reconcile(&config, &app).await.is_err());
        assert_eq!(app.resume.get(&1), Some(pair));
        {
            let mut chain = chain.lock().unwrap();
            assert!(chain.sent.is_empty());
            chain.accounts.remove(&old_levels);
        }
        reconcile(&config, &app).await.unwrap();
        assert!(app.indices.read().unwrap()[&1].level.is_none());
        {
            let mut chain = chain.lock().unwrap();
            let repairs = std::mem::take(&mut chain.sent);
            assert_eq!(repairs.len(), 2);
            for ((op, wire), (kind, old, nonce)) in repairs.iter().zip([
                (page_kind::TOKEN_BOARD, old_board, &mut payer.boards[0]),
                (page_kind::LEVEL_BOARD, old_levels, &mut payer.levels[0]),
            ]) {
                assert_eq!(*op, INIT_PAGE);
                let (keys, ixs) = decode(wire);
                let (_, metas, data) = &ixs[0];
                assert_eq!(data[1], kind);
                assert_eq!(metas.len(), 8);
                assert_eq!(keys[metas[7]], old);
                assert_ne!(keys[metas[3]], old);
                nonce.copy_from_slice(&data[6..14]);
            }
            // Fresh posts arrived before the next pass. A real level
            // page with an unassigned slot must not be replaced again.
            levels.slots.fill(LevelSlot::default());
            let mut board = board(0, &[]);
            for (slot, mint) in board.slots.iter_mut().zip(members(&spec)) {
                *slot = TokenSlot {
                    mint,
                    ..priced(1, now)
                };
            }
            chain.accounts.insert(p.payer(), raw(&payer));
            chain
                .accounts
                .insert(p.board(0, &payer.boards[0]), raw(&board));
            chain
                .accounts
                .insert(p.levels(0, &payer.levels[0]), raw(&levels));
        }
        reconcile(&config, &app).await.unwrap();
        let chain = chain.lock().unwrap();
        let ops: Vec<_> = chain.sent.iter().map(|(op, _)| *op).collect();
        assert_eq!(ops, [INIT_PAGE, RESEED, SCHEDULE_CRANK]);
        let (_, instructions) = decode(&chain.sent[1].1);
        assert_eq!(&instructions[0].2[1..9], &pair.0.to_le_bytes());
        assert_eq!(&instructions[0].2[9..17], &pair.1.to_le_bytes());
    }

    #[tokio::test]
    async fn only_matching_drafts_activate_from_a_recent_preview() {
        use crate::chain::tests::{fixture, unhex};
        use crate::source::Source;
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;

        let chain = Arc::new(Mutex::new(Chain::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let p = config.program;
        let f = fixture();
        let sample = |name: &str| unhex(f["samples"][name]["hex"].as_str().unwrap());
        let mut spec = read::<IndexSpec>(&sample("spec")).unwrap();
        spec.status = status::DRAFT;
        spec.n = 0;
        spec.epoch = 0;
        {
            let mut chain = chain.lock().unwrap();
            chain.accounts.insert(p.registry(), sample("registry"));
            chain.accounts.insert(p.payer(), sample("payer"));
            chain.accounts.insert(p.spec(1), raw(&spec));
        }
        let app = App::new(
            Source::Dir(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures").into()),
            None,
        );
        app.previews_per_hour.store(1, Ordering::Relaxed);
        reconcile(&config, &app).await.unwrap();
        assert!(chain.lock().unwrap().sent.is_empty());
        let body = json!({"rule":f["inputs"]["index"]["rule"]});
        let preview = crate::http::routes(app.clone())
            .oneshot(
                Request::post("/preview")
                    .header("content-type", "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert!(preview.status().is_success());
        let mut other = spec;
        other.impact_bps += 1;
        chain
            .lock()
            .unwrap()
            .accounts
            .insert(p.spec(1), raw(&other));
        reconcile(&config, &app).await.unwrap();
        assert!(chain.lock().unwrap().sent.is_empty());
        chain.lock().unwrap().accounts.insert(p.spec(1), raw(&spec));
        reconcile(&config, &app).await.unwrap();
        let chain = chain.lock().unwrap();
        assert_eq!(chain.sent.len(), 1);
        let (_, instructions) = decode(&chain.sent[0].1);
        let view = app.indices.read().unwrap();
        let snapshot = view[&1].snapshot.as_ref().unwrap();
        let expected = p.set_weights(
            &config.reporter.pubkey(),
            1,
            1,
            false,
            &snapshot.selection.weights(),
        );
        assert_eq!(instructions[0].2, expected.data);
        assert_eq!(view[&1].history.len(), 30);
    }

    /// A spec as Solana holds it, with the parameters of the sample rule.
    /// Its own rule is one byte no parser takes, unless [`with_rule`].
    fn spec_of(id: u32, status: u8, epoch: u32, mints: &[Pubkey], now: i64) -> IndexSpec {
        let mut constituents = [depthmark::state::Constituent {
            mint: [0; 32],
            w_sell_bps: 0,
            w_cap_bps: 0,
        }; MAX_CONSTITUENTS];
        for (constituent, mint) in constituents.iter_mut().zip(mints) {
            *constituent = depthmark::state::Constituent {
                mint: *mint,
                w_sell_bps: 2_000,
                w_cap_bps: 2_000,
            };
        }
        let mut rule = [0; 510];
        rule[0] = b'x';
        IndexSpec {
            disc: *b"DMINDEXS",
            version: 1,
            bump: 255,
            status,
            n: mints.len() as u8,
            min_n: 5,
            top_n: 20,
            cap_bps: 2_500,
            id,
            epoch,
            created_at: now,
            rebalanced_at: now,
            impact_bps: 200,
            rule_len: 1,
            flags: 0,
            _pad: [0; 3],
            creator: [0; 32],
            payer: [0; 32],
            name: [b'x'; 32],
            rule,
            _pad2: [0; 2],
            constituents,
            _tail: [0; 4],
        }
    }

    fn with_rule(mut spec: IndexSpec, text: &str) -> IndexSpec {
        spec.rule = [0; 510];
        spec.rule[..text.len()].copy_from_slice(text.as_bytes());
        spec.rule_len = text.len() as u16;
        spec
    }

    fn level_page(slots: &[(usize, LevelSlot)]) -> LevelBoard {
        let mut page = LevelBoard {
            disc: *b"DMLEVELS",
            version: 1,
            bump: 255,
            page: 0,
            _pad: [0; 4],
            slots: [LevelSlot::default(); 128],
        };
        for (i, slot) in slots {
            page.slots[*i] = *slot;
        }
        page
    }

    /// Index 1 as a healthy chain holds it: five tokens priced just now
    /// on board page 0, a state in step with the spec at epoch 1, based
    /// just now, and a level written just now.
    struct World {
        registry: Registry,
        spec: IndexSpec,
        payer: Payer,
        tokens: Vec<(usize, TokenSlot)>,
        levels: LevelBoard,
        held: IndexState,
        board_nonce: Nonce,
        levels_nonce: Nonce,
        state_nonce: Nonce,
    }

    fn world(now: i64) -> World {
        let (board_nonce, levels_nonce, state_nonce) = ([0xB0; 8], [0x1E; 8], [0x57; 8]);
        let places = [(1, 0, 0), (2, 0, 1), (3, 0, 2), (4, 0, 3), (5, 0, 4)];
        let mints: Vec<Pubkey> = places.iter().map(|(mint, _, _)| [*mint; 32]).collect();
        let mut payer = Payer {
            disc: *b"DMPAYER_",
            version: 1,
            bump: 255,
            _pad: [0; 6],
            boards: [[0; 8]; 32],
            levels: [[0; 8]; 64],
        };
        payer.boards[0] = board_nonce;
        payer.levels[0] = levels_nonce;
        let mut held = state(&places);
        held.base_time = now;
        World {
            registry: Registry {
                disc: *b"DMREGIST",
                version: 1,
                bump: 255,
                pause: 0,
                max_per_creator: 3,
                index_count: 1,
                admin: [0; 32],
                guardian: [0; 32],
                reporters: [[0; 32]; 2],
                validator: [7; 32],
                _reserved: [0; 80],
            },
            spec: spec_of(1, status::ACTIVE, 1, &mints, now),
            payer,
            tokens: places
                .iter()
                .map(|(mint, _, slot)| (usize::from(*slot), priced(*mint, now)))
                .collect(),
            levels: level_page(&[(
                1,
                LevelSlot {
                    index_id: 1,
                    epoch: 1,
                    level: 1_000_000_000,
                    seq: 1,
                    publish_time: now,
                    updated_at: now,
                    n: 5,
                    live: 5,
                    state_nonce,
                    ..LevelSlot::default()
                },
            )]),
            held,
            board_nonce,
            levels_nonce,
            state_nonce,
        }
    }

    impl World {
        /// Puts every account where the program derives it.
        fn install(&self, program: &Program, chain: &mut Chain) {
            let accounts = &mut chain.accounts;
            accounts.insert(program.registry(), raw(&self.registry));
            accounts.insert(program.spec(1), raw(&self.spec));
            accounts.insert(program.payer(), raw(&self.payer));
            accounts.insert(
                program.board(0, &self.board_nonce),
                raw(&board(0, &self.tokens)),
            );
            accounts.insert(program.levels(0, &self.levels_nonce), raw(&self.levels));
            accounts.insert(program.state(1, &self.state_nonce), raw(&self.held));
        }
    }

    fn opcodes(chain: &Mutex<Chain>) -> Vec<u8> {
        chain
            .lock()
            .unwrap()
            .sent
            .iter()
            .map(|(op, _)| *op)
            .collect()
    }

    /// `devnet-as` made 2,024 slots in 20.2 s (13 Dec 2026). The service
    /// counts them for 10 s and schedules the level crank in slots.
    #[tokio::test]
    async fn a_rollup_that_makes_1000_slots_in_the_sample_updates_every_800_slots() {
        use std::sync::atomic::AtomicU64;
        // A rollup 1,000 slots further on at each `getSlot`.
        let asked = Arc::new(AtomicU64::new(0));
        let (count, seen) = (asked.clone(), Arc::new(Mutex::new(vec![])));
        let record = seen.clone();
        let app = axum::Router::new().route(
            "/",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let (count, record) = (count.clone(), record.clone());
                async move {
                    record.lock().unwrap().push(body["method"].clone());
                    let slot = 1_326_099_000 + 1_000 * count.fetch_add(1, Ordering::Relaxed);
                    axum::Json(json!({"jsonrpc": "2.0", "id": body["id"], "result": slot}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let er = Rpc::new(&format!("http://{}", listener.local_addr().unwrap())).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let (slots, elapsed) = slots_over(&er, Duration::from_millis(30)).await.unwrap();
        assert_eq!(slots, 1_000);
        assert!(elapsed >= Duration::from_millis(30));
        assert_eq!(*seen.lock().unwrap(), [json!("getSlot"), json!("getSlot")]);
        // Over the 10 s the service samples, that is a 10 ms slot, and
        // 8 s of wall time is 800 of them.
        let ms = slot_ms(SLOT_SAMPLE, slots).unwrap();
        assert_eq!(ms, 10.0);
        assert_eq!(update_every_slots(ms), 800);
        let config = config("http://127.0.0.1:1", "http://127.0.0.1:2");
        assert_eq!(config.update_every_slots(), 800);
        // The local rollup's 50 ms slots: 160.
        assert_eq!(update_every_slots(slot_ms(SLOT_SAMPLE, 200).unwrap()), 160);

        // A rollup that stands still, or an answer no rollup gives, stops
        // the service before it schedules anything.
        assert!(slot_ms(SLOT_SAMPLE, 0).is_err());
        assert_eq!(slot_ms(SLOT_SAMPLE, 10).unwrap(), 1_000.0);
        assert!(slot_ms(SLOT_SAMPLE, 9).is_err());
        assert_eq!(slot_ms(SLOT_SAMPLE, 10_000).unwrap(), 1.0);
        assert!(slot_ms(SLOT_SAMPLE, 10_001).is_err());
        for bad in [0.0, 0.99, 1_000.1, f64::NAN, f64::INFINITY, -10.0] {
            assert!(checked_slot_ms(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn pinned_ids_are_a_comma_list_and_blank_is_none() {
        assert_eq!(pinned_ids("").unwrap(), Vec::<u32>::new());
        assert_eq!(pinned_ids(" , ").unwrap(), Vec::<u32>::new());
        assert_eq!(pinned_ids("4, 2,3,2").unwrap(), [2, 3, 4]);
        for bad in ["0", "x", "2;3", "-1", "8192", "2,,x"] {
            assert!(pinned_ids(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn roll_is_due_exactly_when_the_program_would_take_it() {
        let now = 1_800_000_000;
        let boards = [board(0, &[(0, priced(1, now - 30)), (1, priced(2, now))])];
        let mut state = state(&[(1, 0, 0), (2, 0, 1)]);
        // `Roll` refuses while `now - base_time < ROLL_INTERVAL`.
        state.base_time = now - ROLL_INTERVAL + 1;
        assert!(!roll_due(&state, &boards, now));
        state.base_time = now - ROLL_INTERVAL;
        assert!(roll_due(&state, &boards, now));
        // And while any price is older than the state accepts (30 s here),
        // retired, or its slot holds another token.
        assert!(!roll_due(&state, &boards, now + 1));
        let retired = TokenSlot {
            flags: TOKEN_RETIRED,
            ..priced(1, now)
        };
        for other in [retired, priced(9, now)] {
            let boards = [board(0, &[(0, other), (1, priced(2, now))])];
            assert!(!roll_due(&state, &boards, now));
        }
        // A page that was not read says nothing: not sent.
        assert!(!roll_due(&state, &[], now));
    }

    #[tokio::test]
    async fn no_roll_crank_is_scheduled_and_roll_is_sent_only_when_due() {
        use depthmark::opcode::{CANCEL_CRANK, ROLL, SCHEDULE_CRANK};
        let chain = Arc::new(Mutex::new(Chain::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let program = config.program;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        let now = feed_kit::now_s() as i64;

        // In step, with no crank of either kind, a minute short of a day
        // since its base.
        let mut world = world(now);
        world.held.base_time = now - ROLL_INTERVAL + 60;
        world.install(&program, &mut chain.lock().unwrap());
        reconcile(&config, &app).await.unwrap();
        let sent = std::mem::take(&mut chain.lock().unwrap().sent);
        assert_eq!(
            sent.iter().map(|(op, _)| *op).collect::<Vec<_>>(),
            [SCHEDULE_CRANK],
            "one crank, and no Roll yet"
        );
        let (kind, nonce) = scheduled(&sent[0].1);
        assert_eq!(kind, crank_kind::UPDATE_LEVEL);

        // The chain names that crank, and a `Roll` crank from before.
        let before = [0xC1; 8];
        world.held.cranks = [nonce, before];
        {
            let mut chain = chain.lock().unwrap();
            for (kind, nonce) in [
                (crank_kind::UPDATE_LEVEL, nonce),
                (crank_kind::ROLL, before),
            ] {
                chain
                    .accounts
                    .insert(program.crank(kind, 1, &nonce), vec![0; 322]);
            }
            world.install(&program, &mut chain);
        }
        reconcile(&config, &app).await.unwrap();
        {
            // It is cancelled, not replaced, and still nothing is rolled.
            let mut chain = chain.lock().unwrap();
            let sent = std::mem::take(&mut chain.sent);
            assert_eq!(sent.len(), 1);
            let (keys, _) = decode(&sent[0].1);
            assert_eq!(sent[0].0, CANCEL_CRANK);
            assert!(keys.contains(&program.crank(crank_kind::ROLL, 1, &before)));
            chain
                .accounts
                .remove(&program.crank(crank_kind::ROLL, 1, &before));
        }
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());

        // A full day since the base: the service sends `Roll` itself, as
        // the program takes it from anyone.
        world.held.base_time = now - ROLL_INTERVAL;
        world.install(&program, &mut chain.lock().unwrap());
        reconcile(&config, &app).await.unwrap();
        {
            let mut chain = chain.lock().unwrap();
            let sent = std::mem::take(&mut chain.sent);
            assert_eq!(sent.iter().map(|(op, _)| *op).collect::<Vec<_>>(), [ROLL]);
            let (keys, instructions) = decode(&sent[0].1);
            let expected = program.roll(&world.payer, 1, &world.state_nonce, &[0]);
            let (_, accounts, data) = &instructions[0];
            assert_eq!(*data, expected.data);
            assert_eq!(
                accounts.iter().map(|i| keys[*i]).collect::<Vec<_>>(),
                expected
                    .accounts
                    .iter()
                    .map(|meta| meta.pubkey)
                    .collect::<Vec<_>>()
            );
        }

        // Due, but one price is older than the state accepts: the program
        // would refuse it, so it is not sent.
        world.tokens[2].1.publish_time = now - 3_600;
        world.install(&program, &mut chain.lock().unwrap());
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
    }

    fn on_chain(spec: IndexSpec, state: Option<IndexState>, served: bool) -> OnChain {
        OnChain {
            id: spec.id,
            spec,
            state,
            level: None,
            served,
        }
    }

    #[test]
    fn only_what_a_served_active_index_holds_is_in_the_price_request() {
        let now = 1_800_000_000;
        let mints = |from: u8| -> Vec<Pubkey> { (from..from + 5).map(|m| [m; 32]).collect() };
        // Index 1 is served and active. Its state still holds token 9,
        // which the spec dropped at the rebalance the reseed has not
        // followed yet.
        let mut held = state(&[(9, 0, 20)]);
        held.epoch = 1;
        let indices = [
            on_chain(
                spec_of(1, status::ACTIVE, 2, &mints(1), now),
                Some(held),
                true,
            ),
            // Active, but nobody pinned it.
            on_chain(spec_of(2, status::ACTIVE, 1, &mints(10), now), None, false),
            // Pinned, but suspended, a draft, or retired.
            on_chain(
                spec_of(3, status::SUSPENDED, 1, &mints(20), now),
                None,
                true,
            ),
            on_chain(spec_of(4, status::DRAFT, 0, &mints(30), now), None, true),
            on_chain(spec_of(5, status::RETIRED, 1, &mints(40), now), None, false),
        ];
        let retired = TokenSlot {
            flags: TOKEN_RETIRED,
            ..priced(5, now)
        };
        let named = |mint: u8| TokenSlot {
            mint: [mint; 32],
            ..TokenSlot::default()
        };
        let boards = [
            board(
                0,
                &[
                    (0, priced(1, now)),
                    (1, priced(2, now)),
                    // Just assigned for index 1: no price yet.
                    (2, named(3)),
                    (3, retired),
                    (20, priced(9, now)),
                    // Index 2's, 3's and 4's tokens.
                    (30, priced(10, now)),
                    (31, priced(20, now)),
                    (32, priced(30, now)),
                    // The made-up mints a script left behind.
                    (100, priced(200, now)),
                    (101, named(201)),
                ],
            ),
            // Token 2 named again on a second page: asked for once.
            board(1, &[(0, priced(2, now)), (1, priced(40, now))]),
        ];
        assert_eq!(
            priced_mints(&boards, &indices),
            [[1; 32], [2; 32], [3; 32], [9; 32]]
        );
        // Nothing served is nothing asked.
        let nobody: Vec<OnChain> = indices
            .into_iter()
            .map(|index| OnChain {
                served: false,
                ..index
            })
            .collect();
        assert!(priced_mints(&boards, &nobody).is_empty());
    }

    #[test]
    fn the_served_set_is_the_pinned_ids_that_exist_and_are_not_retired() {
        let now = 1_800_000_000;
        let indices: Vec<OnChain> = [
            (2, status::DRAFT),
            (3, status::ACTIVE),
            (4, status::SUSPENDED),
            (5, status::RETIRED),
            (6, status::ACTIVE),
        ]
        .into_iter()
        .map(|(id, status)| on_chain(spec_of(id, status, 1, &[], now), None, false))
        .collect();
        // 1 was closed (no spec), 5 is retired, 6 is nobody's.
        assert_eq!(served(&[1, 2, 3, 4, 5], &indices), [2, 3, 4]);
        assert_eq!(served(&[], &indices), Vec::<u32>::new());
    }

    /// `CreateIndex` is permissionless. An index nobody pinned must cost
    /// nothing: no CoinGecko call, no transaction, no rent.
    #[tokio::test]
    async fn a_spec_that_is_not_pinned_gets_no_action_of_any_kind() {
        use crate::chain::tests::fixture;
        use crate::source::Source;
        use axum::{body::Body, http::Request};
        use depthmark::opcode::{INIT_PAGE, POST_PRICES, SET_WEIGHTS};
        use tower::ServiceExt;

        let chain = Arc::new(Mutex::new(Chain::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let serving = |pinned: &[u32]| Config {
            pinned: pinned.to_vec(),
            ..config(&url, &url)
        };
        let p = serving(&[]).program;
        let fixtures = || Source::Dir(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures").into());
        let now = feed_kit::now_s() as i64;
        let f = fixture();
        let rule = f["inputs"]["index"]["rule"].as_str().unwrap();
        // Tokens the sample feed has a price for.
        let mints: Vec<Pubkey> = [
            "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi",
            "8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR",
            "CktRuQ2mttgRGkXJtyksdKHjUdc2C4TgDzyB98oEzy8",
            "GgBaCs3NCBuZN12kCJgAW63ydqohFkHEdfdEXBPzLHq",
            "LbUiWL3xVV8hTFYBVdbTNrpDo41NKS6o3LHHuDzjfcY",
        ]
        .iter()
        .map(|mint| pubkey(mint).unwrap())
        .collect();
        // Index 1: a draft whose rule the service can measure. Index 2:
        // active, its tokens on the board without a price, no state yet.
        let mut world = world(now);
        world.registry.index_count = 2;
        let tokens: Vec<(usize, TokenSlot)> = mints
            .iter()
            .enumerate()
            .map(|(i, mint)| {
                let slot = TokenSlot {
                    mint: *mint,
                    ..TokenSlot::default()
                };
                (i, slot)
            })
            .collect();
        {
            let mut chain = chain.lock().unwrap();
            let accounts = &mut chain.accounts;
            accounts.insert(p.registry(), raw(&world.registry));
            accounts.insert(p.payer(), raw(&world.payer));
            accounts.insert(p.board(0, &world.board_nonce), raw(&board(0, &tokens)));
            accounts.insert(p.levels(0, &world.levels_nonce), raw(&level_page(&[])));
            let draft = with_rule(spec_of(1, status::DRAFT, 0, &[], now), rule);
            accounts.insert(p.spec(1), raw(&draft));
            let active = spec_of(2, status::ACTIVE, 1, &mints, now);
            accounts.insert(p.spec(2), raw(&active));
        }
        // A fresh preview of the draft's rule: all a pinned draft needs.
        let previewed = || async {
            let app = App::new(fixtures(), None);
            app.previews_per_hour.store(1, Ordering::Relaxed);
            let body = json!({ "rule": rule });
            let preview = crate::http::routes(app.clone())
                .oneshot(
                    Request::post("/preview")
                        .header("content-type", "application/json")
                        .body(Body::from(body.to_string()))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert!(preview.status().is_success());
            app
        };

        // Nothing pinned: every loop runs and nothing leaves the service.
        let app = previewed().await;
        let nobody = serving(&[]);
        reconcile(&nobody, &app).await.unwrap();
        price_tick(&nobody, &app).await.unwrap();
        depth_pass(&nobody, &app).await.unwrap();
        // Nor without the preview, where a served draft would be measured.
        let cold = App::new(fixtures(), None);
        depth_pass(&nobody, &cold).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        for app in [&app, &cold] {
            // Both are still listed, as what they are.
            let views = app.indices.read().unwrap();
            assert_eq!(views.keys().copied().collect::<Vec<_>>(), [1, 2]);
            for view in views.values() {
                assert!(!view.served && !view.pinned && view.snapshot.is_none());
            }
            assert_eq!((views[&1].status, views[&2].status), ("draft", "active"));
        }

        // The same chain, pinned: each of those loops had work to do.
        let sent = |chain: &Mutex<Chain>| std::mem::take(&mut chain.lock().unwrap().sent);
        reconcile(&serving(&[1]), &app).await.unwrap();
        let first = sent(&chain);
        assert_eq!(
            first.iter().map(|(op, _)| *op).collect::<Vec<_>>(),
            [SET_WEIGHTS],
            "the pinned draft is activated from its preview"
        );
        assert!(decode(&first[0].1).0.contains(&p.spec(1)));
        assert!(app.indices.read().unwrap()[&1].served);

        depth_pass(&serving(&[1]), &cold).await.unwrap();
        assert_eq!(
            sent(&chain).iter().map(|(op, _)| *op).collect::<Vec<_>>(),
            [SET_WEIGHTS],
            "or measured, without one"
        );
        assert!(cold.indices.read().unwrap()[&1].snapshot.is_some());
        assert!(cold.indices.read().unwrap()[&2].snapshot.is_none());

        reconcile(&serving(&[2]), &app).await.unwrap();
        assert_eq!(
            sent(&chain).iter().map(|(op, _)| *op).collect::<Vec<_>>(),
            [INIT_PAGE],
            "the pinned active index gets its state"
        );
        price_tick(&serving(&[2]), &app).await.unwrap();
        assert_eq!(
            sent(&chain).iter().map(|(op, _)| *op).collect::<Vec<_>>(),
            [POST_PRICES],
            "and its prices"
        );
    }

    #[tokio::test]
    async fn the_view_of_an_index_carries_what_the_chain_holds() {
        let chain = Arc::new(Mutex::new(Chain::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let p = config.program;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        let now = feed_kit::now_s() as i64;
        let mut world = world(now);
        // Index 2 is a draft nobody pinned; index 130 lives on a level
        // page that was never made.
        world.registry.index_count = 130;
        world.spec.created_at = now - 500;
        world.install(&p, &mut chain.lock().unwrap());
        for id in [2, 130] {
            let draft = spec_of(id, status::DRAFT, 0, &[], now);
            chain
                .lock()
                .unwrap()
                .accounts
                .insert(p.spec(id), raw(&draft));
        }
        let found = refresh_chain(&config, &app, &world.payer).await.unwrap();
        assert_eq!(
            found
                .iter()
                .map(|index| (index.id, index.served))
                .collect::<Vec<_>>(),
            [(1, true), (2, false), (130, false)]
        );

        let views = app.indices.read().unwrap();
        let one = serde_json::to_value(&views[&1]).unwrap();
        // The weights are the spec's, in its order, not a measurement's.
        let weights: Vec<Value> = (1..=5u8)
            .map(|mint| json!({"mint": b58(&[mint; 32]), "wSellBps": 2_000, "wCapBps": 2_000}))
            .collect();
        assert_eq!(one["weights"], json!(weights));
        assert_eq!(one["snapshot"], Value::Null);
        assert_eq!(
            json!([
                one["createdAt"],
                one["minN"],
                one["topN"],
                one["capBps"],
                one["impactBps"]
            ]),
            json!([now - 500, 5, 20, 2_500, 200])
        );
        assert_eq!(json!([one["pinned"], one["served"]]), json!([true, true]));
        assert_eq!(
            one["accounts"],
            json!({
                "registry": b58(&p.registry()),
                "spec": b58(&p.spec(1)),
                "payer": b58(&p.payer()),
                "levelPage": b58(&p.levels(0, &world.levels_nonce)),
                "state": b58(&p.state(1, &world.state_nonce)),
            })
        );
        assert_eq!(one["spec"], one["accounts"]["spec"]);

        // A draft: no weights, no state. Its level page is there because
        // index 1 shares it.
        let two = serde_json::to_value(&views[&2]).unwrap();
        assert_eq!(two["weights"], json!([]));
        assert_eq!(json!([two["pinned"], two["served"]]), json!([false, false]));
        assert_eq!(
            two["accounts"],
            json!({
                "registry": b58(&p.registry()),
                "spec": b58(&p.spec(2)),
                "payer": b58(&p.payer()),
                "levelPage": b58(&p.levels(0, &world.levels_nonce)),
                "state": null,
            })
        );
        // No page yet: no address is made up for it.
        let far = serde_json::to_value(&views[&130]).unwrap();
        assert_eq!(far["accounts"]["levelPage"], Value::Null);
        assert_eq!(far["accounts"]["state"], Value::Null);
    }

    #[test]
    fn the_reporters_key_is_required_and_the_json_variable_still_works() {
        // A throwaway key from a fixed seed, as `solana-keygen` writes one.
        let key = Keypair::from_seed(&[5; 32]);
        let json = serde_json::to_string(&[[5u8; 32], key.pubkey()].concat()).unwrap();
        let only = |name: &'static str, value: &str| {
            let value = value.to_string();
            move |asked: &str| (asked == name).then(|| value.clone())
        };

        let read = reporter_key(only("REPORTER_KEYPAIR_JSON", &json)).unwrap();
        assert_eq!(read.pubkey(), key.pubkey());

        // No key, or a blank one as an environment file lists it: the
        // service does not start, and says which variable it wants.
        for var in [
            only("OTHER", &json),
            only("REPORTER_KEYPAIR_JSON", "  "),
            only("REPORTER_KEYPAIR_FILE", ""),
        ] {
            let error = reporter_key(var).err().expect("refused");
            assert_eq!(error.to_string(), "REPORTER_KEYPAIR_FILE is not set");
        }
        // A key that is not one is refused without being repeated.
        let error = reporter_key(only("REPORTER_KEYPAIR_JSON", "[1,2,3]"))
            .err()
            .expect("refused");
        assert!(!format!("{error:#}").contains("[1,2,3]"), "{error:#}");
    }

    #[tokio::test]
    async fn the_status_follows_the_reporters_balance_on_solana() {
        let (l1, seen) = rpc_server(vec![("getBalance", balance(48_000_000))]).await;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        // Before `run` has a key there is nothing to read.
        refresh_reporter(&Rpc::new(&l1).unwrap(), &app)
            .await
            .unwrap();
        assert!(seen.lock().unwrap().is_empty());

        *app.reporter.write().unwrap() = Some(ReporterStatus {
            address: b58(&[5; 32]),
            lamports: None,
        });
        refresh_reporter(&Rpc::new(&l1).unwrap(), &app)
            .await
            .unwrap();
        assert_eq!(seen.lock().unwrap()[0]["params"][0], json!(b58(&[5; 32])));
        let lamports = || app.reporter.read().unwrap().as_ref().unwrap().lamports;
        assert_eq!(lamports(), Some(48_000_000));
        // A failed read keeps the last reading.
        let (broken, _) = rpc_server(vec![]).await;
        assert!(refresh_reporter(&Rpc::new(&broken).unwrap(), &app)
            .await
            .is_err());
        assert_eq!(lamports(), Some(48_000_000));
    }
}
