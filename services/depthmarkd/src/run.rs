//! The loops that keep indices alive: read the chain, measure depth, set
//! weights, post prices, reseed, and help a crank that fell behind.
//!
//! **None of this has run against a cluster or with a CoinGecko key.** It
//! compiles, and every decision it makes is a tested pure function
//! (`reporter`, `rebalance`, `snapshot`, and the ones below). What a real
//! rollup does with the transactions is the first devnet milestone.
//!
//! Only the indices [`served`] names are kept alive: the pinned ones, and
//! visitors' indices while they are young and there is room. Every other
//! spec on chain is listed by the API and otherwise left alone:
//! `CreateIndex` is permissionless, and an index nobody admitted must cost
//! nothing. A visitor's draft gets its weights from the snapshot
//! `/v1/admit` kept for it ([`admit_drafts`]), is priced for
//! `VISITOR_TTL_S`, and is then suspended; what a retired or closed index
//! left in the rollup is cleared away ([`sweep`]).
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
    budget::{Budget, Poll},
    rpc::Rpc,
    solana::{b58, pubkey, sign_transaction, Instruction, Keypair, Pubkey},
    topup::TopUp,
};
use indexmath::rules::{Params, Rule};
use serde_json::json;
use tracing::Instrument;

use crate::{
    admit::{self, consistent_rule, Admission, Capacity},
    cg,
    chain::{pages_of, read, Program},
    history::Point,
    http::{history_of, level_view, slug, Accounts, App, PayerStatus, ReporterStatus, Weight},
    rebalance::weekly_due,
    reporter::{assign_slots, crank_lagging, plan_posts, Reading, DEFAULT_CONF_BPS},
    snapshot::{self, Disagreement, Snapshot, MULTI},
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
/// A constituent without a fresh price for this long is dead.
pub const DEAD_AFTER_S: i64 = 1_800;
/// The most CoinGecko calls one depth pass is planned to make.
pub const DEPTH_PASS_CALLS: u32 = 300;
/// How long the service's own polling keeps a CoinGecko document: a price
/// asked for twice in one tick is fetched once, and nothing that sets
/// weights or prices is older than this.
pub const PRICE_CACHE: Duration = Duration::from_secs(30);
/// A price tick uses the mints the last chain read found, while that read
/// is no older than this: three reconcile passes. Older, it reads the
/// chain itself.
const HELD_MAX_AGE_S: u64 = 3 * RECONCILE_EVERY.as_secs();
/// The most slots one transaction retires: what fits beside its accounts.
const RETIRE_PER_SEND: usize = 16;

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
    /// `PINNED_INDEX_IDS`: the indices this service always keeps alive,
    /// sorted.
    pub pinned: Vec<u32>,
    /// `MAX_LIVE_INDICES`: how many indices are served at once, pinned
    /// ones included. Visitors' indices take what the pinned ones leave.
    pub max_live: usize,
    /// `VISITOR_TTL_S`: how long after its creation a visitor's index is
    /// served.
    pub visitor_ttl_s: i64,
    /// `SPONSOR_ADDRESS`: the relayer that pays for visitors' drafts. A
    /// draft it paid for is never left without a measurement.
    pub sponsor: Option<Pubkey>,
    /// `PREVIEW_CALLS_PER_HOUR`, in place of what the budget leaves.
    pub preview_calls_per_hour: Option<u64>,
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

/// A number from `name`, or `default` where it is unset or blank.
fn number<T: std::str::FromStr>(name: &str, default: T) -> Result<T> {
    match set(name) {
        Some(text) => text
            .trim()
            .parse()
            .map_err(|_| anyhow!("{name} must be a whole number")),
        None => Ok(default),
    }
}

/// The two ledgers' senders. Solana's simulates first: a `SetWeights` it
/// would refuse costs the reporter nothing, where a failed transaction
/// pays its fee. The rollup's does not: fees there are zero, and the
/// simulation is one more round trip for every price post.
pub fn ledgers(l1_url: &str, send_url: Option<&str>, er_url: &str) -> Result<(Rpc, Rpc)> {
    let l1 = Rpc::new(l1_url)?.with_preflight();
    let l1 = match send_url {
        Some(url) => l1.with_fallback(url),
        None => l1,
    };
    Ok((l1, Rpc::new(er_url)?))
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
        let send = set("L1_SEND_URL");
        let er_url = var("ER_RPC_URL")?;
        let (l1, er) = ledgers(&l1_url, send.as_deref(), &er_url)?;
        Ok(Self {
            program: Program {
                id: pubkey(&var("DEPTHMARK_PROGRAM_ID")?)?,
            },
            l1,
            send_url: send.unwrap_or_else(|| l1_url.clone()),
            er,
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
            max_live: number("MAX_LIVE_INDICES", 5)?,
            visitor_ttl_s: number("VISITOR_TTL_S", 172_800)?,
            sponsor: set("SPONSOR_ADDRESS")
                .map(|text| pubkey(text.trim()).context("SPONSOR_ADDRESS"))
                .transpose()?,
            preview_calls_per_hour: set("PREVIEW_CALLS_PER_HOUR")
                .map(|_| number("PREVIEW_CALLS_PER_HOUR", 0))
                .transpose()?,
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

    /// How long an index holds a price fresh, given to every `Reseed`:
    /// three of the service's own price intervals, within what the program
    /// takes. A price posted at one tick then outlasts one tick that is
    /// slow or fails; at two intervals a single late post halted an index
    /// with no constituent to spare. The program's default (30 s) is
    /// shorter than the default interval (60 s): every index would halt
    /// for half of each minute.
    ///
    /// A state keeps the age its last `Reseed` gave it (`level.rs`), so an
    /// index seeded under another value holds that one until it is
    /// reseeded, at its next weights.
    pub fn price_max_age_s(&self) -> u16 {
        let thrice = self.price_every.as_secs().saturating_mul(3);
        thrice.clamp(u64::from(DEFAULT_MAX_AGE_S), u64::from(MAX_MAX_AGE_S)) as u16
    }

    /// The most this configuration will poll, for the budget to accept or
    /// refuse before the first call. The served set is not known before the
    /// chain is read, but it is never more than [`Config::places`] indices,
    /// each with as many constituents as a spec can hold and none shared:
    ///
    /// * prices: one `tokens/multi` call for every [`MULTI`] distinct
    ///   mints of served indices ([`price_calls`]), every tick;
    /// * depth: [`DEPTH_PASS_CALLS`] for every pinned index, every pass (a
    ///   60-coin universe: 2 token calls, 60 pool lists, 16 composition
    ///   calls and the tapes of up to about 220 concentrated pools, which
    ///   an xStock-like sector reaches). A visitor's index is not measured
    ///   again: it keeps the weights it was activated with.
    ///
    /// Not planned, because nothing polls for it: the one measurement of a
    /// sponsor-paid draft that arrives without a snapshot. It is counted
    /// with the previews.
    pub fn polls(&self) -> Vec<Poll> {
        vec![
            Poll::new(
                "prices",
                self.price_every,
                price_calls(self.places() * MAX_CONSTITUENTS),
            ),
            Poll::new(
                "depth",
                self.depth_every,
                (self.pinned.len() as u32).saturating_mul(DEPTH_PASS_CALLS),
            ),
        ]
    }

    /// The most indices served at once: `MAX_LIVE_INDICES`, or every
    /// pinned id where that is more.
    pub fn places(&self) -> usize {
        self.max_live.max(self.pinned.len())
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

/// One index as the chain holds it.
pub struct OnChain {
    pub id: u32,
    pub spec: IndexSpec,
    pub state: Option<IndexState>,
    /// Its slot on its level page, which keeps the state's nonce.
    pub level: Option<LevelSlot>,
    /// Named in `PINNED_INDEX_IDS`.
    pub pinned: bool,
    /// Whether this service keeps it alive ([`served`]).
    pub served: bool,
}

impl OnChain {
    /// The nonce its state was made at; zeros before it has one.
    pub fn state_nonce(&self) -> Nonce {
        self.level.map(|slot| slot.state_nonce).unwrap_or_default()
    }
}

/// A state in the rollup whose spec was closed on Solana.
pub struct Orphan {
    pub id: u32,
    pub state: IndexState,
    pub state_nonce: Nonce,
}

/// What one read of both ledgers found.
pub struct Chain {
    /// Every spec, by id.
    pub indices: Vec<OnChain>,
    /// What closed specs left behind.
    pub orphans: Vec<Orphan>,
}

/// A visitor's index, active and younger than `visitor_ttl_s`.
fn young(index: &OnChain, visitor_ttl_s: i64, now: i64) -> bool {
    !index.pinned
        && index.spec.status == status::ACTIVE
        && now.saturating_sub(index.spec.created_at) < visitor_ttl_s
}

/// The indices this service keeps alive, out of every spec on chain: the
/// one place that decides. `depth_pass`, `reconcile` and `price_tick` act
/// on these and on nothing else.
///
/// * The pinned ids whose spec exists (a closed one is not in `indices`)
///   and is not retired.
/// * Then visitors' indices: active, not pinned and created less than
///   `visitor_ttl_s` ago, oldest first, while fewer than `max_live` are
///   served. Nothing displaces an older one: a newer index that does not
///   fit is left alone until a place is free.
pub fn served(
    pinned: &[u32],
    max_live: usize,
    visitor_ttl_s: i64,
    indices: &[OnChain],
    now: i64,
) -> Vec<u32> {
    let mut ids: Vec<u32> = indices
        .iter()
        .filter(|index| pinned.contains(&index.id) && index.spec.status != status::RETIRED)
        .map(|index| index.id)
        .collect();
    let mut visitors: Vec<&OnChain> = indices
        .iter()
        .filter(|index| young(index, visitor_ttl_s, now))
        .collect();
    visitors.sort_by_key(|index| (index.spec.created_at, index.id));
    let room = max_live.saturating_sub(ids.len());
    ids.extend(visitors.iter().take(room).map(|index| index.id));
    ids.sort_unstable();
    ids
}

/// The mints served, active indices are made of: each one's spec's
/// constituents (the ones `reconcile` is about to put on the board
/// included) and, until the reseed after a rebalance, the ones its state
/// is still valued at. Each once.
pub fn held_mints(indices: &[OnChain]) -> Vec<Pubkey> {
    let mut wanted: Vec<Pubkey> = vec![];
    for index in indices
        .iter()
        .filter(|index| index.served && index.spec.status == status::ACTIVE)
    {
        let held = index.state.as_ref().map_or(&[][..], |state| {
            &state.c[..usize::from(state.n).min(MAX_CONSTITUENTS)]
        });
        for mint in members(&index.spec)
            .into_iter()
            .chain(held.iter().map(|c| c.mint))
        {
            if !wanted.contains(&mint) {
                wanted.push(mint);
            }
        }
    }
    wanted
}

/// The mints the next price request asks for, as the board holds them:
/// those of `wanted` ([`held_mints`]) that have a live slot. A slot no
/// served index holds is not priced, however it came to be on the board.
pub fn priced_mints(boards: &[TokenBoard], wanted: &[Pubkey]) -> Vec<Pubkey> {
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

/// A slot that holds a token nobody needs any more: no index state counts
/// on it and no served index is made of it. `SetToken` takes a new mint
/// into it once it is retired.
fn abandoned(slot: &depthmark::state::TokenSlot, wanted: &[Pubkey]) -> bool {
    slot.mint != [0; 32]
        && slot.refs == 0
        && slot.flags & TOKEN_RETIRED == 0
        && !wanted.contains(&slot.mint)
}

/// The room there is for another index: places in the served set, and
/// board slots on the pages that exist. A slot is free when it is empty,
/// already retired with no state holding it, or [`abandoned`]. A
/// suspended index's state still holds its slots (`refs`) until its spec
/// is retired and [`sweep`] closes the state. Slots that served indices
/// are still waiting for are not free.
pub fn capacity_of(
    max_live: usize,
    boards: &[TokenBoard],
    indices: &[OnChain],
    now: u64,
) -> Capacity {
    let wanted = held_mints(indices);
    let slots = || boards.iter().flat_map(|board| board.slots.iter());
    let free = slots()
        .filter(|slot| {
            slot.mint == [0; 32]
                || (slot.refs == 0 && slot.flags & TOKEN_RETIRED != 0)
                || abandoned(slot, &wanted)
        })
        .count();
    let pending = wanted
        .iter()
        .filter(|mint| !slots().any(|slot| slot.mint == **mint && slot.flags & TOKEN_RETIRED == 0))
        .count();
    Capacity {
        read_at: now,
        max_live,
        served: indices.iter().filter(|index| index.served).count(),
        free_slots: free.saturating_sub(pending),
        placed: wanted.iter().map(|mint| b58(mint)).collect(),
    }
}

/// Whether the program would accept `Roll` for `state` now (`level.rs`,
/// `roll`): a full [`ROLL_INTERVAL`] since the base was last moved, and
/// every constituent's slot still holding its mint with a fresh price.
/// Sent earlier it fails with `RollTooSoon`; with a stale price, with
/// `StalePrice`.
///
/// `now` is this machine's clock; the program reads the rollup's. They
/// are assumed to agree to within a reconcile pass. If this clock runs
/// ahead, a `Roll` goes out early, the rollup refuses it (no fee there),
/// and each pass tries again until the rollup's clock agrees; if it runs
/// behind, the roll is that much late. Neither moves the level.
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
/// what the API shows of them all and what a price tick asks for.
pub async fn refresh_chain(config: &Config, app: &App, payer: &Payer) -> Result<Chain> {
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
    let mut orphans = vec![];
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
            let state = states[i].as_deref().and_then(read::<IndexState>);
            let Some(spec) = specs[i].as_deref().and_then(read::<IndexSpec>) else {
                // A closed spec is gone; the state it left is not.
                if let (Some(state), Some(level)) = (state, levels[i]) {
                    orphans.push(Orphan {
                        id: *id,
                        state,
                        state_nonce: level.state_nonce,
                    });
                }
                continue;
            };
            found.push(OnChain {
                id: *id,
                spec,
                state,
                level: levels[i],
                pinned: config.pinned.contains(id),
                served: false,
            });
        }
    }
    let now = feed_kit::now_s();
    let serving = served(
        &config.pinned,
        config.max_live,
        config.visitor_ttl_s,
        &found,
        now as i64,
    );
    for index in &mut found {
        index.served = serving.contains(&index.id);
    }
    *app.held.write().expect("held lock") = Some((now, held_mints(&found)));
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
        view.pinned = index.pinned;
        view.served = index.served;
        // Only a pinned index that is served is measured again
        // (`depth_pass`), at the time the depth loop last announced.
        view.next_depth_at = Some(app.next_depth_at.load(Ordering::Relaxed))
            .filter(|at| *at != 0 && index.pinned && index.served);
        view.max_age_s = index
            .state
            .as_ref()
            .filter(|state| state.n > 0)
            .map(|state| state.max_age_s);
        if spec.status != status::DRAFT || index.pinned {
            // Only a visitor's draft waits; `admit_drafts` says for what.
            view.waiting = None;
        }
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
        let now = now as i64;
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
    Ok(Chain {
        indices: found,
        orphans,
    })
}

fn members(spec: &IndexSpec) -> Vec<Pubkey> {
    spec.constituents[..usize::from(spec.n)]
        .iter()
        .map(|c| c.mint)
        .collect()
}

/// The spec's rule, if its two definitions agree ([`consistent_rule`]).
fn published_rule(spec: &IndexSpec) -> Option<Rule> {
    let text = std::str::from_utf8(spec.rule.get(..usize::from(spec.rule_len))?).ok()?;
    consistent_rule(
        text,
        Params {
            min_n: spec.min_n,
            top_n: spec.top_n,
            cap_bps: spec.cap_bps,
            impact_bps: spec.impact_bps,
        },
    )
}

/// Measures depth for every pinned index that is served, and sends new
/// weights where they are due: a draft's first, the weekly set, or an
/// emergency set without a dead token. No other index is measured: a
/// visitor's keeps the weights it was activated with until it ends.
pub async fn depth_pass(config: &Config, app: &App) -> Result<()> {
    let now = feed_kit::now_s();
    let payer = payer_state(config).await?;
    let boards = boards(config, &payer).await?;
    let chain = refresh_chain(config, app, &payer).await?;
    for index in chain
        .indices
        .iter()
        .filter(|index| index.served && index.pinned)
    {
        let spec = &index.spec;
        let Some(mut rule) = published_rule(spec) else {
            tracing::warn!(index = index.id, "invalid or unsupported published rule");
            continue;
        };
        let (started, calls) = (std::time::Instant::now(), app.source.calls());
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
        tracing::info!(
            index = index.id,
            constituents = snapshot.selection.constituents.len(),
            active = snapshot.selection.active,
            calls = app.source.calls().saturating_sub(calls),
            seconds = started.elapsed().as_secs(),
            "depth measured"
        );
        // A constituent whose feed and pool prices disagree in this pass
        // stays in the index and is posted from the feed all the same:
        // said here, once a token, and on the index's view.
        let disputed: Vec<&Disagreement> = snapshot
            .price_disagreements
            .iter()
            .filter(|d| d.held)
            .collect();
        for d in &disputed {
            tracing::warn!(
                index = index.id,
                mint = d.mint,
                symbol = d.symbol,
                feed_usd = d.feed_usd,
                pool_usd = d.pool_usd,
                bps = d.bps,
                "feed and pool prices of a constituent disagree; it is still posted from the feed"
            );
        }
        let disputes: Vec<String> = disputed.iter().map(|d| d.note()).collect();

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
            view.notes = disputes;
        }
    }
    Ok(())
}

/// Posts every price that is due, of the tokens served indices hold
/// ([`priced_mints`]) and of no other.
///
/// A reading is posted as the feed gives it, under the program's move cap
/// and with the confidence the last depth pass measured. Whether the feed
/// and a token's pools agree is asked when the token is measured
/// (`snapshot`), not here: a pool price minutes old says nothing against
/// a live one.
pub async fn price_tick(config: &Config, app: &App) -> Result<()> {
    let now = feed_kit::now_s();
    let payer = payer_state(config).await?;
    let boards = boards(config, &payer).await?;
    // What served indices hold, as `reconcile` read it a few seconds ago:
    // a tick does not read every spec again for that. Only when that
    // loop has fallen behind does it read the chain itself.
    let held = app.held.read().expect("held lock").clone();
    let wanted = match held {
        Some((read_at, mints)) if now.saturating_sub(read_at) <= HELD_MAX_AGE_S => mints,
        _ => held_mints(&refresh_chain(config, app, &payer).await?.indices),
    };
    let mints: Vec<String> = priced_mints(&boards, &wanted)
        .iter()
        .map(|mint| b58(mint))
        .collect();
    // What the last depth pass saw of each token: its spread across
    // pools, which is the confidence its posts carry.
    let seen: HashMap<String, Option<u16>> = {
        let views = app.indices.read().expect("index lock");
        views
            .values()
            .filter_map(|view| view.snapshot.as_ref())
            .flat_map(|snapshot| snapshot.tokens.iter())
            .map(|token| (token.mint.clone(), token.price_spread_bps))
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
            let spread = seen.get(&token.address).copied().flatten();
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
/// Around that, in order: visitors' indices past their time are suspended
/// ([`expire_visitors`]), visitors' drafts are activated where there is
/// room ([`admit_drafts`]), and what suspended, retired and closed indices
/// left in the rollup is cancelled and closed ([`sweep`]).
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
    let chain = refresh_chain(config, app, &payer).await?;
    let all = &chain.indices;
    // Only these are kept alive. The rest are read, to be listed.
    let indices: Vec<&OnChain> = all.iter().filter(|index| index.served).collect();
    // What served indices hold: nothing of theirs is given away below.
    let wanted = held_mints(all);
    // The room for another index, as `/v1/admit` is to see it. A draft
    // whose first weights landed counts as served before Solana says so.
    app.admissions.settle(|id| {
        all.iter()
            .any(|i| i.id == id && i.spec.status == status::DRAFT)
    });
    let mut room = capacity_of(config.max_live, &boards, all, now as u64);
    for (_, mints) in app.admissions.in_flight() {
        room.take(&mints);
    }
    *app.capacity.write().expect("capacity lock") = Some(room.clone());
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
                || !chain.orphans.is_empty()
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
    expire_visitors(config, app, all, now).await;
    admit_drafts(config, app, all, &mut room).await;
    *app.capacity.write().expect("capacity lock") = Some(room);
    for index in indices {
        let spec = &index.spec;
        let mut state_nonce = index.state_nonce();
        if spec.status == status::DRAFT {
            // A pinned draft: its first weights come from a preview of its
            // rule if one is fresh, else from the next depth pass.
            let Some(rule) = published_rule(spec) else {
                continue;
            };
            let Some((snapshot, history)) = app.prepared.get(&rule.canonical()) else {
                continue;
            };
            if !snapshot.selection.active || spec.epoch != 0 {
                continue;
            }
            activate(config, app, index.id, snapshot, history).await;
            continue; // wait for the chain to report the new epoch
        }
        if spec.status != status::ACTIVE {
            // Suspended: [`sweep`] cancels its cranks.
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
                cancel_crank(config, app, crank_kind::UPDATE_LEVEL, index.id, &named).await;
            }
            cancel_roll_crank(config, app, index.id, state).await;
            if roll_due(state, &boards, now) && ready(app, "roll", index.id) {
                let roll = program.roll(&payer, index.id, &state_nonce, &pages);
                match send(&config.er, &config.reporter, &[roll]).await {
                    Ok(()) => {
                        landed(app, "roll", index.id);
                        tracing::info!(index = index.id, "rolled");
                    }
                    Err(error) => {
                        failed(app, "roll", index.id);
                        tracing::warn!(index = index.id, %error, "Roll failed; tried again later");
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
        let mut assigned = assign_slots(&boards, &mints);
        // No room as the board stands: take back the slots of tokens that
        // nobody holds any more, then look again.
        while assigned.is_none() && reclaim(config, &payer, &mut boards, &wanted).await {
            assigned = assign_slots(&boards, &mints);
        }
        let Some((places, new)) = assigned else {
            // Another token page: the first the payer has no nonce for.
            // Only for a pinned index: a visitor's was admitted into the
            // slots there are, and waits for them.
            if !index.pinned {
                continue;
            }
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
                tracing::info!(
                    index = index.id,
                    epoch = spec.epoch,
                    constituents = places.len(),
                    "reseeded"
                );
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
                        cancel_crank(config, app, crank_kind::UPDATE_LEVEL, index.id, &named).await;
                    }
                }
                if let Some(old) = held {
                    cancel_roll_crank(config, app, index.id, old).await;
                }
            }
            Err(error) => {
                tracing::warn!(index = index.id, %error, "Reseed failed; the next pass tries again")
            }
        }
    }
    sweep(config, app, &payer, &chain).await;
    Ok(())
}

/// Whether `what` may be sent for index `id` now: not while it is waiting
/// after a failure ([`admit::Backoff`]).
fn ready(app: &App, what: &'static str, id: u32) -> bool {
    let notes = app.notes.lock().expect("notes lock");
    notes.backoff.ready(what, id, feed_kit::now_s())
}

fn failed(app: &App, what: &'static str, id: u32) {
    let mut notes = app.notes.lock().expect("notes lock");
    notes.backoff.failed(what, id, feed_kit::now_s());
}

fn landed(app: &App, what: &'static str, id: u32) {
    app.notes
        .lock()
        .expect("notes lock")
        .backoff
        .landed(what, id);
}

/// Sends draft `id` its first weights, from `snapshot`; true if they
/// landed. Solana simulates first, so weights it would refuse cost
/// nothing; they are then offered again after a growing wait, not every
/// pass. A draft whose weights landed is left alone while Solana still
/// shows it as a draft.
async fn activate(
    config: &Config,
    app: &App,
    id: u32,
    snapshot: Snapshot,
    history: Vec<Point>,
) -> bool {
    let now = feed_kit::now_s();
    {
        let notes = app.notes.lock().expect("notes lock");
        let settling = notes
            .activated
            .get(&id)
            .is_some_and(|at| now.saturating_sub(*at) < admit::ACTIVATION_SETTLE_S);
        if settling || !notes.backoff.ready("activate", id, now) {
            return false;
        }
    }
    let weights = snapshot.selection.weights();
    let first = config
        .program
        .set_weights(&config.reporter.pubkey(), id, 1, false, &weights);
    match send(&config.l1, &config.reporter, &[first]).await {
        Ok(()) => {
            {
                let mut notes = app.notes.lock().expect("notes lock");
                notes.backoff.landed("activate", id);
                notes.activated.insert(id, now);
            }
            tracing::info!(
                index = id,
                epoch = 1,
                emergency = false,
                constituents = weights.len(),
                "weights set"
            );
            if let Some(view) = app.indices.write().expect("index lock").get_mut(&id) {
                view.snapshot = Some(snapshot);
                view.history = history;
                view.waiting = None;
            }
            true
        }
        Err(error) => {
            failed(app, "activate", id);
            tracing::warn!(index = id, %error, "draft activation failed; tried again later");
            false
        }
    }
}

/// Suspends every visitor's index that has had its time: active, not
/// pinned, and created `VISITOR_TTL_S` or longer ago. `SetWeights` with no
/// constituents does that and changes nothing else: its last weights stay
/// on record (`spec.rs`). Sent once: the program would take the same
/// instruction again while Solana's answer is on its way. Nothing here or
/// elsewhere gives a suspended visitor's index weights again.
async fn expire_visitors(config: &Config, app: &App, all: &[OnChain], now: i64) {
    for index in all.iter().filter(|index| {
        !index.pinned
            && index.spec.status == status::ACTIVE
            && now.saturating_sub(index.spec.created_at) >= config.visitor_ttl_s
    }) {
        let done = app
            .notes
            .lock()
            .expect("notes lock")
            .suspended
            .contains(&index.id);
        if done || !ready(app, "suspend", index.id) {
            continue;
        }
        let end = config.program.set_weights(
            &config.reporter.pubkey(),
            index.id,
            index.spec.epoch + 1,
            true,
            &[],
        );
        match send(&config.l1, &config.reporter, &[end]).await {
            Ok(()) => {
                let mut notes = app.notes.lock().expect("notes lock");
                notes.suspended.insert(index.id);
                notes.backoff.landed("suspend", index.id);
                tracing::info!(
                    index = index.id,
                    emergency = true,
                    constituents = 0,
                    "weights set: a visitor's index has had its time and is suspended"
                );
            }
            Err(error) => {
                failed(app, "suspend", index.id);
                tracing::warn!(index = index.id, %error, "suspending a visitor's index failed; tried again later");
            }
        }
    }
}

/// Gives visitors' drafts their first weights, oldest first, where there
/// is room. The depth pass never does: a draft anyone can create must not
/// be able to spend a measurement.
///
/// A draft is activated from the snapshot `/v1/admit` kept for its rule
/// and creator. Without one it is left alone, unless the sponsor paid for
/// it: such a draft (its admission lapsed, or the service restarted) is
/// measured by the service, once, and admitted with that. What a draft is
/// still waiting for is on its view.
async fn admit_drafts(config: &Config, app: &App, all: &[OnChain], room: &mut Capacity) {
    let now = feed_kit::now_s();
    for index in all
        .iter()
        .filter(|index| !index.pinned && index.spec.status == status::DRAFT)
    {
        let waiting = admit_draft(config, app, index, room, now).await;
        if let Some(view) = app.indices.write().expect("index lock").get_mut(&index.id) {
            view.waiting = waiting;
        }
    }
}

/// One visitor's draft: activates it if it can, and says what it is
/// waiting for if not (`IndexView::waiting`).
async fn admit_draft(
    config: &Config,
    app: &App,
    index: &OnChain,
    room: &mut Capacity,
    now: u64,
) -> Option<&'static str> {
    let spec = &index.spec;
    let settling = app
        .notes
        .lock()
        .expect("notes lock")
        .activated
        .get(&index.id)
        .is_some_and(|at| now.saturating_sub(*at) < admit::ACTIVATION_SETTLE_S);
    if settling {
        return None; // its weights landed; Solana will say so
    }
    let Some(rule) = published_rule(spec).filter(|_| spec.epoch == 0) else {
        return Some("a supported rule");
    };
    let (key, creator) = (rule.canonical(), b58(&spec.creator));
    let admission = match app.admissions.claim(&key, &creator, index.id, now) {
        Some(admission) => admission,
        None if config.sponsor != Some(spec.payer) => return Some("admission"),
        None => {
            let measured = app
                .notes
                .lock()
                .expect("notes lock")
                .measured
                .get(&index.id)
                .copied();
            if let Some(reason) = measured {
                return Some(reason);
            }
            // A place first: a measurement is a few hundred calls.
            if room
                .check(&[], &app.admissions.reserved(now, |_| false))
                .is_err()
            {
                return Some("capacity");
            }
            if measure_draft(app, index.id, &rule, &key, &creator, now)
                .await
                .is_none()
            {
                let notes = app.notes.lock().expect("notes lock");
                return notes.measured.get(&index.id).copied();
            }
            app.admissions.claim(&key, &creator, index.id, now)?
        }
    };
    let mints = admission.mints();
    let reserved = app.admissions.reserved(now, |a| a.index == Some(index.id));
    if room.check(&mints, &reserved).is_err() {
        return Some("capacity");
    }
    let Admission {
        snapshot, history, ..
    } = admission;
    if activate(config, app, index.id, snapshot, history).await {
        app.admissions.sent(index.id);
        room.take(&mints);
    }
    None
}

/// The one measurement of a sponsor-paid draft that arrived without a
/// snapshot: admits it with the result. `None`, with what it now waits for
/// noted, when the measurement failed or selects too few tokens. Its calls
/// are counted with the previews'. Fresh data, as for a depth pass: these
/// are the weights the index keeps.
async fn measure_draft(
    app: &App,
    id: u32,
    rule: &Rule,
    key: &str,
    creator: &str,
    now: u64,
) -> Option<()> {
    let note = |reason: &'static str| {
        let mut notes = app.notes.lock().expect("notes lock");
        notes.measured.insert(id, reason);
    };
    // Noted before it runs: whatever happens, there is no second one.
    note("a measurement");
    let (started, before) = (std::time::Instant::now(), app.source.calls());
    let built = snapshot::build(&app.source, rule, &[], now).await;
    let history = match &built {
        Ok(snapshot) => history_of(&app.source, snapshot).await.unwrap_or_default(),
        Err(_) => vec![],
    };
    let calls = app.source.calls().saturating_sub(before);
    app.meter
        .lock()
        .expect("meter lock")
        .charge(feed_kit::now_s(), calls);
    let snapshot = match built {
        Ok(snapshot) => snapshot,
        Err(error) => {
            tracing::warn!(index = id, %error, "measuring a sponsored draft failed; it is not measured again");
            return None;
        }
    };
    tracing::info!(
        index = id,
        constituents = snapshot.selection.constituents.len(),
        active = snapshot.selection.active,
        calls,
        seconds = started.elapsed().as_secs(),
        "depth measured for a sponsored draft"
    );
    if !snapshot.selection.active {
        note("enough sellable tokens");
        return None;
    }
    app.admissions
        .pin(key.to_string(), creator.to_string(), snapshot, history, now);
    Some(())
}

/// Retires up to [`RETIRE_PER_SEND`] [`abandoned`] slots of one board
/// page, so `SetToken` can name new mints into them; true if any were.
/// `boards` is brought up to date. Only called when an index has no room.
async fn reclaim(
    config: &Config,
    payer: &Payer,
    boards: &mut [TokenBoard],
    wanted: &[Pubkey],
) -> bool {
    let reporter = config.reporter.pubkey();
    let Some((page, slots)) = boards.iter().find_map(|board| {
        let slots: Vec<u8> = (0..board.slots.len())
            .filter(|i| abandoned(&board.slots[*i], wanted))
            .take(RETIRE_PER_SEND)
            .map(|i| i as u8)
            .collect();
        (!slots.is_empty()).then_some((board.page, slots))
    }) else {
        return false;
    };
    // The zero mint retires a slot: it keeps its mint and takes no posts.
    let retire: Vec<Instruction> = slots
        .iter()
        .map(|slot| {
            config
                .program
                .set_token(&reporter, payer, page, *slot, &[0; 32])
        })
        .collect();
    match send(&config.er, &config.reporter, &retire).await {
        Ok(()) => {
            tracing::info!(
                page,
                slots = slots.len(),
                "board slots nobody holds retired"
            );
            if let Some(board) = boards.iter_mut().find(|board| board.page == page) {
                for slot in slots {
                    board.slots[usize::from(slot)].flags |= TOKEN_RETIRED;
                }
            }
            true
        }
        Err(error) => {
            tracing::warn!(page, %error, "retiring board slots failed; the next pass tries again");
            false
        }
    }
}

/// Clears what indices that ended left in the rollup.
///
/// * A suspended index: its cranks, which can only fail now.
/// * A retired index, pinned or not, and a spec that was closed: its
///   cranks, then its state (`CloseState`), which lets go of its board
///   slots and clears its level. The state names its cranks, so it is
///   closed only once both are gone.
async fn sweep(config: &Config, app: &App, payer: &Payer, chain: &Chain) {
    let reporter = config.reporter.pubkey();
    let kinds = [crank_kind::UPDATE_LEVEL, crank_kind::ROLL];
    let mut ended: Vec<(u32, &IndexState, Nonce)> = vec![];
    for index in &chain.indices {
        let Some(state) = index.state.as_ref() else {
            continue;
        };
        match index.spec.status {
            status::SUSPENDED if state.n > 0 => {
                for kind in kinds {
                    let named = &state.cranks[usize::from(kind)];
                    cancel_crank(config, app, kind, index.id, named).await;
                }
            }
            status::RETIRED => ended.push((index.id, state, index.state_nonce())),
            _ => {}
        }
    }
    ended.extend(
        chain
            .orphans
            .iter()
            .map(|orphan| (orphan.id, &orphan.state, orphan.state_nonce)),
    );
    for (id, state, state_nonce) in ended {
        let mut clear = true;
        for kind in kinds {
            clear &= cancel_crank(config, app, kind, id, &state.cranks[usize::from(kind)]).await;
        }
        if !clear || !ready(app, "close", id) {
            continue;
        }
        let close =
            config
                .program
                .close_state(&reporter, payer, id, &state_nonce, &pages_of(state));
        match send(&config.er, &config.reporter, &[close]).await {
            Ok(()) => {
                landed(app, "close", id);
                tracing::info!(index = id, "state closed: its index is retired or closed");
            }
            Err(error) => {
                failed(app, "close", id);
                tracing::warn!(index = id, %error, "CloseState failed; tried again later");
            }
        }
    }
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
        Ok(()) => {
            tracing::info!(
                index = id,
                epoch,
                every_slots = config.update_every_slots(),
                "crank scheduled"
            );
            true
        }
        Err(error) => {
            tracing::warn!(index = id, kind, %error, "ScheduleCrank failed; the next pass tries again and the service updates the level itself");
            false
        }
    }
}

/// Cancels the `Roll` crank the state names, if there still is one: a
/// service before this one scheduled it, and it can only fail.
async fn cancel_roll_crank(config: &Config, app: &App, id: u32, state: &IndexState) {
    let named = state.cranks[usize::from(crank_kind::ROLL)];
    cancel_crank(config, app, crank_kind::ROLL, id, &named).await;
}

/// Cancels the index's crank of `kind` made at `nonce`, if it is still
/// there; true once it is gone. Left alone it would hold its rent and keep
/// running or failing: a wallet cannot cancel it in the rollup, only the
/// program can. A crank seen gone is not looked for again: the state goes
/// on naming it, and its address is never used twice.
async fn cancel_crank(config: &Config, app: &App, kind: u8, id: u32, nonce: &Nonce) -> bool {
    if *nonce == [0; 8] {
        return true;
    }
    let program = &config.program;
    let address = program.crank(kind, id, nonce);
    let gone = || {
        let mut notes = app.notes.lock().expect("notes lock");
        notes.gone.insert(address);
        true
    };
    if app
        .notes
        .lock()
        .expect("notes lock")
        .gone
        .contains(&address)
    {
        return true;
    }
    match config.er.account(&address).await {
        Ok(Some(data)) if !data.is_empty() => {}
        Ok(_) => return gone(),
        // Not known to be gone.
        Err(_) => return false,
    }
    let cancel = program.cancel_crank(&config.reporter.pubkey(), kind, id, nonce);
    match send(&config.er, &config.reporter, &[cancel]).await {
        Ok(()) => {
            tracing::info!(index = id, kind, "crank cancelled");
            gone()
        }
        Err(error) => {
            tracing::warn!(index = id, kind, %error, "CancelCrank failed; the next pass tries again");
            false
        }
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
    let planned = budget.status();
    app.preview_calls_per_hour.store(
        admit::preview_calls_per_hour(
            planned.monthly,
            planned.planned_per_month,
            config.preview_calls_per_hour,
        ),
        Ordering::Relaxed,
    );
    app.preview_calls_per_month.store(
        admit::preview_calls_per_month(planned.monthly, planned.planned_per_month),
        Ordering::Relaxed,
    );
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
    // Hosts only: a keyed endpoint carries its key in the path or query.
    tracing::info!(
        program = %b58(&config.program.id),
        reporter = %b58(&config.reporter.pubkey()),
        l1 = crate::log::host(&config.l1_url),
        l1_send = crate::log::host(&config.send_url),
        rollup = crate::log::host(&config.er_url),
        slot_ms = config.slot_ms,
        update_every_slots = config.update_every_slots(),
        pinned = ?config.pinned,
        max_live = config.max_live,
        planned_calls_per_month = planned.planned_per_month,
        preview_calls_per_hour = app.preview_calls_per_hour.load(Ordering::Relaxed),
        "depthmarkd started"
    );
    *app.slot_ms.write().expect("slot lock") = Some(config.slot_ms);
    *app.pinned.write().expect("pinned lock") = config.pinned.clone();
    app.depth_every_s
        .store(config.depth_every.as_secs(), Ordering::Relaxed);
    app.visitor_ttl_s
        .store(config.visitor_ttl_s.max(0) as u64, Ordering::Relaxed);
    *app.reporter.write().expect("reporter lock") = Some(ReporterStatus {
        address: b58(&config.reporter.pubkey()),
        lamports: None,
    });
    *app.payer.write().expect("payer lock") = Some(PayerStatus {
        address: b58(&config.program.payer()),
        min_lamports: (config.payer_min_sol * LAMPORTS_PER_SOL) as u64,
        ..PayerStatus::default()
    });
    tokio::spawn(
        Arc::new(config.topup()?)
            .run(TOPUP_EVERY)
            .instrument(tracing::info_span!("top-up")),
    );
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
                // What the pages print as the next measurement: this pass
                // starts now, the next one an interval on.
                app.next_depth_at.store(
                    feed_kit::now_s().saturating_add(config.depth_every.as_secs()),
                    Ordering::Relaxed,
                );
                async {
                    if let Err(error) = depth_pass(&config, &app).await {
                        tracing::warn!(%error, "depth pass failed");
                    }
                }
                .instrument(tracing::info_span!("depth pass"))
                .await;
            }
        })
    };
    let prices = {
        let (config, app) = (config.clone(), app.clone());
        tokio::spawn(async move {
            let mut every = tokio::time::interval(config.price_every);
            loop {
                every.tick().await;
                async {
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
                .instrument(tracing::info_span!("price tick"))
                .await;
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
                async {
                    if let Err(error) = reconcile(&config, &app).await {
                        tracing::warn!(%error, "reconcile failed");
                    }
                }
                .instrument(tracing::info_span!("reconcile"))
                .await;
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
        // The senders the service itself builds.
        let (l1_rpc, er_rpc) = ledgers(l1, None, er).unwrap();
        Config {
            program: Program { id: [9; 32] },
            l1: l1_rpc,
            er: er_rpc,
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
            max_live: 5,
            visitor_ttl_s: 172_800,
            sponsor: None,
            preview_calls_per_hour: None,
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
    async fn health_holds_through_one_missed_price_tick() {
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
        // And one tick that is slow or fails does not take it down.
        for age in [1, every / 2, every - 1, every + 15, 2 * every + 15] {
            app.last_landed
                .store(feed_kit::now_s() - age, Ordering::Relaxed);
            assert_eq!(
                health(app.clone()).await,
                StatusCode::OK,
                "unhealthy {age} s after a post, with posts due every {every} s"
            );
        }
        // One that missed three ticks is down: every index's prices are stale.
        app.last_landed
            .store(feed_kit::now_s() - 3 * every - 1, Ordering::Relaxed);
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
        // lands, some seconds after that tick, or the one after it if
        // that tick was slow or failed.
        let held = StateConstituent {
            mint: [1; 32],
            base_price: price,
            dw_sell: WEIGHT_ONE,
            dw_cap: WEIGHT_ONE,
            ..StateConstituent::default()
        };
        let max_age = i64::from(config.price_max_age_s());
        for now in [tick + every / 2, tick + every + 10, tick + 2 * every + 10] {
            let mut totals = Totals::default();
            totals.add(&held, &posted, now, max_age).unwrap();
            assert_eq!(
                (totals.live, totals.flags(1)),
                (1, 0),
                "stale {} s after its post: every index halts",
                now - tick
            );
        }
        // The program takes it, and a price that missed three ticks is stale.
        assert!((5..=900).contains(&config.price_max_age_s()));
        let mut totals = Totals::default();
        totals
            .add(&held, &posted, tick + 3 * every + 10, max_age)
            .unwrap();
        assert_eq!(totals.live, 0);
    }

    #[tokio::test]
    async fn the_service_rations_previews_from_its_budget_when_it_starts() {
        // No registry to read: `run` stops there, after the budget's checks.
        let (url, _) = rpc_server(vec![]).await;
        let allowance = |app: &App| {
            (
                app.preview_calls_per_hour.load(Ordering::Relaxed),
                app.preview_calls_per_month.load(Ordering::Relaxed),
            )
        };
        let app = App::new(crate::source::Source::Dir("/nonexistent".into()), None);
        // Before `run`, and in the demo: no limit.
        assert_eq!(allowance(&app), (u64::MAX, u64::MAX));
        // One pinned index and five places on the 500,000 key: 216,000
        // calls for prices and 108,000 for depth leave 176,000 a month,
        // 244 an hour; the floor is 300.
        let budget = Budget::new(500, 500_000);
        assert!(run(config(&url, &url), app.clone(), &budget).await.is_err());
        assert_eq!(allowance(&app), (300, 176_000));
        // `PREVIEW_CALLS_PER_HOUR` replaces the hour's; the month's stays.
        let configured = Config {
            preview_calls_per_hour: Some(1_000),
            ..config(&url, &url)
        };
        assert!(run(configured, app.clone(), &budget).await.is_err());
        assert_eq!(allowance(&app), (1_000, 176_000));
    }

    #[tokio::test]
    async fn live_service_stops_before_funding_or_posting_to_the_wrong_ledger() {
        use crate::chain::tests::{fixture, unhex};
        let bytes = unhex(fixture()["samples"]["registry"]["hex"].as_str().unwrap());
        let mut registry = read::<Registry>(&bytes).unwrap();
        let chain = Arc::new(Mutex::new(Ledger::default()));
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
    struct Ledger {
        /// `getMultipleAccounts` calls answered.
        reads: usize,
        accounts: HashMap<Pubkey, Vec<u8>>,
        sent: Vec<(u8, Vec<u8>)>,
        fail: Vec<u8>,
        statuses: HashMap<String, bool>,
    }

    /// A JSON-RPC server for both layers: account reads from the shared
    /// `Ledger`, and every transaction lands at once unless its opcode for
    /// `program` is one `Ledger::fail` names.
    async fn chain_server(program: Pubkey, chain: Arc<Mutex<Ledger>>) -> String {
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
                            chain.reads += 1;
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
        let chain = Arc::new(Mutex::new(Ledger::default()));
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
        // One pinned index and five places: up to 125 mints are 5 price
        // calls a minute, and 300 calls a depth pass, every 2 hours.
        assert_eq!(month(&config), 216_000 + 108_000);
        // Three pinned, measured every 4 hours: a pass is 900 calls.
        // Visitors' indices are priced, and never measured again.
        config.pinned = vec![2, 3, 4];
        config.depth_every = Duration::from_secs(14_400);
        let calls: Vec<u32> = config.polls().iter().map(|poll| poll.calls).collect();
        assert_eq!(calls, [5, 900]);
        assert_eq!(month(&config), 216_000 + 162_000);
        assert!(Budget::new(500, 500_000).plan(&config.polls()).is_ok());
        // The demo plan's 10,000 calls a month cannot carry it, and the
        // service says so at startup instead of running dry mid-month.
        assert!(Budget::new(30, 10_000).plan(&config.polls()).is_err());
        // More pinned than places: every pinned index is still priced.
        config.max_live = 2;
        assert_eq!((config.places(), config.polls()[0].calls), (3, 3));
        // Nothing pinned and no place is nothing polled: the service
        // starts on any key.
        (config.pinned, config.max_live) = (vec![], 0);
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
        let chain = Arc::new(Mutex::new(Ledger::default()));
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

        let chain = Arc::new(Mutex::new(Ledger::default()));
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
        app.preview_calls_per_hour.store(300, Ordering::Relaxed);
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
        {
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
        // Solana goes on showing the draft for a moment: the weights that
        // landed are not sent again.
        reconcile(&config, &app).await.unwrap();
        assert_eq!(chain.lock().unwrap().sent.len(), 1);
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
        fn install(&self, program: &Program, chain: &mut Ledger) {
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

    fn opcodes(chain: &Mutex<Ledger>) -> Vec<u8> {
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
        let chain = Arc::new(Mutex::new(Ledger::default()));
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
            pinned: false,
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
            priced_mints(&boards, &held_mints(&indices)),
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
        assert!(priced_mints(&boards, &held_mints(&nobody)).is_empty());
    }

    #[test]
    fn the_served_set_is_the_pinned_ids_then_young_visitors_oldest_first() {
        let now = 1_800_000_000;
        let ttl = 172_800;
        let pinned = [1, 2, 3, 4, 5];
        // `(id, status, seconds since it was created)`.
        let indices: Vec<OnChain> = [
            (2, status::DRAFT, 10),
            (3, status::ACTIVE, 900_000),
            (4, status::SUSPENDED, 10),
            (5, status::RETIRED, 10),
            (6, status::ACTIVE, 3_000),
            (7, status::ACTIVE, ttl),
            (8, status::ACTIVE, ttl - 1),
            (9, status::DRAFT, 5),
            (10, status::SUSPENDED, 5),
            (11, status::ACTIVE, 2_000),
            (12, status::ACTIVE, 1_000),
        ]
        .into_iter()
        .map(|(id, status, age)| OnChain {
            pinned: pinned.contains(&id),
            ..on_chain(spec_of(id, status, 1, &[], now - age), None, false)
        })
        .collect();
        let serve = |pinned: &[u32], max_live| served(pinned, max_live, ttl, &indices, now);
        // Pinned: 1 was closed (no spec) and 5 is retired; a draft, an old
        // index and a suspended one are served all the same.
        assert_eq!(serve(&pinned, 0), [2, 3, 4]);
        assert_eq!(serve(&pinned, 3), [2, 3, 4]);
        // Visitors take what is left, the oldest first: 8, then 6. Never
        // a draft, a suspended index or one that has had its two days (7).
        assert_eq!(serve(&pinned, 4), [2, 3, 4, 8]);
        assert_eq!(serve(&pinned, 5), [2, 3, 4, 6, 8]);
        // The newest is the one that waits, and nothing older gives way.
        assert_eq!(serve(&pinned, 6), [2, 3, 4, 6, 8, 11]);
        assert_eq!(serve(&pinned, 99), [2, 3, 4, 6, 8, 11, 12]);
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

        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        // No place beside the pinned ones: nothing else is served.
        let serving = |pinned: &[u32]| Config {
            pinned: pinned.to_vec(),
            max_live: pinned.len(),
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
            app.preview_calls_per_hour.store(300, Ordering::Relaxed);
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
        let sent = |chain: &Mutex<Ledger>| std::mem::take(&mut chain.lock().unwrap().sent);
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
        let chain = Arc::new(Mutex::new(Ledger::default()));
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
        // Before the depth loop's first tick nothing is planned.
        refresh_chain(&config, &app, &world.payer).await.unwrap();
        assert_eq!(app.indices.read().unwrap()[&1].next_depth_at, None);
        // The loop announced its next pass.
        let next = now as u64 + 43_200;
        app.next_depth_at.store(next, Ordering::Relaxed);
        let found = refresh_chain(&config, &app, &world.payer).await.unwrap();
        assert!(found.orphans.is_empty());
        assert_eq!(
            found
                .indices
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
        // A pinned index that is served is measured again at the next
        // pass, and holds a price fresh for as long as its state says.
        assert_eq!(
            json!([one["nextDepthAt"], one["maxAgeS"]]),
            json!([next, 30])
        );
        assert_eq!(crate::http::summary(&views[&1])["nextDepthAt"], json!(next));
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
        // Nobody measures it again, and it has no state to hold a price.
        assert_eq!(
            json!([two["nextDepthAt"], two["maxAgeS"]]),
            json!([null, null])
        );
        assert_eq!(crate::http::summary(&views[&2])["nextDepthAt"], Value::Null);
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

    /// The sample rule, canonical, with a snapshot of it over the fixtures.
    async fn measured() -> (String, Snapshot, Vec<Point>) {
        let fixtures =
            crate::source::Source::Dir(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures").into());
        let text = crate::chain::tests::fixture()["inputs"]["index"]["rule"]
            .as_str()
            .unwrap()
            .to_string();
        let rule = Rule::parse(&text).unwrap();
        let snapshot = snapshot::build(&fixtures, &rule, &[], 1_796_817_600)
            .await
            .unwrap();
        let history = history_of(&fixtures, &snapshot).await.unwrap();
        assert!(snapshot.selection.active);
        (rule.canonical(), snapshot, history)
    }

    /// A visitor's wallet.
    const VISITOR: Pubkey = [0xC7; 32];

    /// A visitor's spec of the sample rule.
    fn visitor(id: u32, status: u8, epoch: u32, mints: &[Pubkey], created_at: i64) -> IndexSpec {
        let rule = crate::chain::tests::fixture()["inputs"]["index"]["rule"]
            .as_str()
            .unwrap()
            .to_string();
        let mut spec = with_rule(spec_of(id, status, epoch, mints, created_at), &rule);
        spec.creator = VISITOR;
        spec
    }

    /// [`world`], with index 1 pinned and at rest: its crank is the one
    /// its state names, so a pass has nothing to send for it.
    fn resting(now: i64) -> World {
        let mut world = world(now);
        world.held.cranks[usize::from(crank_kind::UPDATE_LEVEL)] = crank_nonce(1);
        world
    }

    fn taken(chain: &Mutex<Ledger>) -> Vec<(u8, Vec<u8>)> {
        std::mem::take(&mut chain.lock().unwrap().sent)
    }

    fn ops(sent: &[(u8, Vec<u8>)]) -> Vec<u8> {
        sent.iter().map(|(op, _)| *op).collect()
    }

    fn waiting(app: &App, id: u32) -> Option<&'static str> {
        app.indices.read().unwrap()[&id].waiting
    }

    fn served_ids(app: &App) -> Vec<u32> {
        let views = app.indices.read().unwrap();
        views.values().filter(|v| v.served).map(|v| v.id).collect()
    }

    fn mints_of(snapshot: &Snapshot) -> Vec<Pubkey> {
        let weights = snapshot.selection.weights();
        weights.iter().map(|(mint, _, _)| *mint).collect()
    }

    #[tokio::test]
    async fn a_visitors_draft_gets_its_weights_from_its_admission_and_nowhere_else() {
        use depthmark::opcode::{SET_TOKEN, SET_WEIGHTS};
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let p = config.program;
        // A source every rule could be measured from, were anyone to.
        let app = App::new(
            crate::source::Source::Dir(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures").into()),
            None,
        );
        let now = feed_kit::now_s() as i64;
        let (key, snapshot, history) = measured().await;
        let mut world = resting(now);
        world.registry.index_count = 2;
        {
            let mut chain = chain.lock().unwrap();
            world.install(&p, &mut chain);
            let draft = visitor(2, status::DRAFT, 0, &[], now);
            chain.accounts.insert(p.spec(2), raw(&draft));
        }

        // Nobody admitted it: no weights, from any loop.
        reconcile(&config, &app).await.unwrap();
        depth_pass(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        assert_eq!(waiting(&app, 2), Some("admission"));
        // A preview of its rule is not an admission...
        app.prepared
            .insert(key.clone(), (snapshot.clone(), history.clone()));
        // ...nor is another wallet's admission of the same rule.
        let pin = |creator: &Pubkey| {
            let (snapshot, history) = (snapshot.clone(), history.clone());
            app.admissions
                .pin(key.clone(), b58(creator), snapshot, history, now as u64)
        };
        pin(&[0xAA; 32]);
        reconcile(&config, &app).await.unwrap();
        depth_pass(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        assert_eq!(waiting(&app, 2), Some("admission"));
        assert_eq!(served_ids(&app), [1]);

        // Its own: the first weights are the admitted snapshot's.
        pin(&VISITOR);
        reconcile(&config, &app).await.unwrap();
        let sent = taken(&chain);
        assert_eq!(ops(&sent), [SET_WEIGHTS]);
        let (keys, instructions) = decode(&sent[0].1);
        let expected = p.set_weights(
            &config.reporter.pubkey(),
            2,
            1,
            false,
            &snapshot.selection.weights(),
        );
        assert_eq!(instructions[0].2, expected.data);
        assert!(keys.contains(&p.spec(2)));
        {
            let views = app.indices.read().unwrap();
            assert_eq!(views[&2].waiting, None);
            assert_eq!(views[&2].history.len(), 30);
            let shown = views[&2].snapshot.as_ref().unwrap();
            assert_eq!(shown.selection.weights(), snapshot.selection.weights());
        }
        // It has its place before Solana says so; the other wallet's
        // admission still holds one.
        let room = app.capacity.read().unwrap().clone().unwrap();
        assert_eq!((room.served, room.max_live), (2, 5));
        assert_eq!(app.admissions.reserved(now as u64, |_| false).len(), 1);

        // Solana still shows a draft: it is not sent its weights twice.
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        assert_eq!(app.capacity.read().unwrap().as_ref().unwrap().served, 2);

        // Active on Solana: served like any index, starting with a slot
        // for each of its tokens that has none (the sample sector shares
        // four with index 1). The admission is spent.
        let mut active = visitor(2, status::ACTIVE, 1, &mints_of(&snapshot), now);
        chain
            .lock()
            .unwrap()
            .accounts
            .insert(p.spec(2), raw(&active));
        reconcile(&config, &app).await.unwrap();
        assert_eq!(served_ids(&app), [1, 2]);
        assert!(app.admissions.in_flight().is_empty());
        assert_eq!(ops(&taken(&chain)), [SET_TOKEN; 3]);
        // No depth pass measures it again, a week on either: it keeps the
        // weights, and the snapshot, it was activated with.
        active.rebalanced_at = now - 8 * 86_400;
        chain
            .lock()
            .unwrap()
            .accounts
            .insert(p.spec(2), raw(&active));
        depth_pass(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        let views = app.indices.read().unwrap();
        assert_eq!(views[&2].snapshot.as_ref().unwrap().as_of, snapshot.as_of);
    }

    #[tokio::test]
    async fn the_board_grows_for_a_pinned_index_and_not_for_a_visitors() {
        use depthmark::opcode::INIT_PAGE;
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let p = config.program;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        let now = feed_kit::now_s() as i64;
        // The one page is full, every slot counted on by some state, and
        // index 2 is active on five tokens that have no slot.
        let mut world = resting(now);
        world.registry.index_count = 2;
        let counted = TokenSlot {
            refs: 1,
            ..priced(200, now)
        };
        world
            .tokens
            .extend((5..TOKENS_PER_PAGE).map(|slot| (slot, counted)));
        let mints: Vec<Pubkey> = (50..55u8).map(|mint| [mint; 32]).collect();
        {
            let mut chain = chain.lock().unwrap();
            world.install(&p, &mut chain);
            let second = visitor(2, status::ACTIVE, 1, &mints, now);
            chain.accounts.insert(p.spec(2), raw(&second));
        }
        // A visitor's: it waits for slots; nothing is made for it.
        reconcile(&config, &app).await.unwrap();
        assert_eq!(served_ids(&app), [1, 2]);
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        // Pinned: another token page, the first the payer has none for.
        let pinned = Config {
            pinned: vec![1, 2],
            ..config
        };
        reconcile(&pinned, &app).await.unwrap();
        let sent = taken(&chain);
        assert_eq!(ops(&sent), [INIT_PAGE]);
        let data = &decode(&sent[0].1).1[0].2;
        assert_eq!((data[1], data[2]), (page_kind::TOKEN_BOARD, 1));
    }

    #[tokio::test]
    async fn a_full_served_set_leaves_a_draft_waiting_and_ends_nothing_early() {
        use depthmark::opcode::SET_WEIGHTS;
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        // Two places: the pinned index and one visitor's.
        let config = Config {
            max_live: 2,
            ..config(&url, &url)
        };
        let p = config.program;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        let now = feed_kit::now_s() as i64;
        let (key, snapshot, history) = measured().await;
        let mut world = resting(now);
        world.registry.index_count = 3;
        // Index 2: a visitor's, an hour old, on the tokens index 1 holds.
        let held: Vec<Pubkey> = (1..=5u8).map(|mint| [mint; 32]).collect();
        let older = |created_at| visitor(2, status::ACTIVE, 3, &held, created_at);
        {
            let mut chain = chain.lock().unwrap();
            world.install(&p, &mut chain);
            chain.accounts.insert(p.spec(2), raw(&older(now - 3_600)));
            let draft = visitor(3, status::DRAFT, 0, &[], now);
            chain.accounts.insert(p.spec(3), raw(&draft));
        }
        app.admissions
            .pin(key, b58(&VISITOR), snapshot.clone(), history, now as u64);

        // Admitted, and still it waits: nothing gives way to it.
        for _ in 0..2 {
            reconcile(&config, &app).await.unwrap();
            let sent = taken(&chain);
            assert!(!ops(&sent).contains(&SET_WEIGHTS), "{:?}", ops(&sent));
            assert_eq!(waiting(&app, 3), Some("capacity"));
            assert_eq!(served_ids(&app), [1, 2]);
        }
        let (_, status) = status_of(&app).await;
        assert_eq!(status["waiting"], json!([{"id": 3, "reason": "capacity"}]));
        assert_eq!(
            json!([status["served"], status["maxLive"]]),
            json!([[1, 2], 2])
        );

        // The older index reaches its two days: it is suspended, and the
        // draft has its place in the same pass.
        chain
            .lock()
            .unwrap()
            .accounts
            .insert(p.spec(2), raw(&older(now - config.visitor_ttl_s)));
        reconcile(&config, &app).await.unwrap();
        let sent = taken(&chain);
        let weights: Vec<&(u8, Vec<u8>)> =
            sent.iter().filter(|(op, _)| *op == SET_WEIGHTS).collect();
        assert_eq!(weights.len(), 2, "{:?}", ops(&sent));
        let reporter = config.reporter.pubkey();
        let ended = p.set_weights(&reporter, 2, 4, true, &[]);
        let first = p.set_weights(&reporter, 3, 1, false, &snapshot.selection.weights());
        assert_eq!(decode(&weights[0].1).1[0].2, ended.data);
        assert_eq!(decode(&weights[1].1).1[0].2, first.data);
        assert_eq!(waiting(&app, 3), None);
    }

    async fn status_of(app: &Arc<App>) -> (axum::http::StatusCode, Value) {
        use axum::{body::Body, http::Request};
        use tower::ServiceExt;
        let response = crate::http::router(app.clone(), 120)
            .oneshot(Request::get("/status").body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }

    #[tokio::test]
    async fn a_draft_whose_tokens_do_not_fit_the_board_is_not_activated() {
        use depthmark::opcode::{INIT_PAGE, SET_TOKEN, SET_WEIGHTS};
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let p = config.program;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        let now = feed_kit::now_s() as i64;
        let (key, snapshot, history) = measured().await;
        // Of its seven tokens, four are index 1's and have a slot.
        let mints = mints_of(&snapshot);
        let new: Vec<Pubkey> = mints
            .iter()
            .copied()
            .filter(|mint| !(1..=5u8).any(|held| *mint == [held; 32]))
            .collect();
        assert_eq!((mints.len(), new.len()), (7, 3));
        let mut world = resting(now);
        world.registry.index_count = 2;
        // The one board page is full of tokens some state still counts
        // on (a suspended index's, say), but for its last slot.
        let counted = TokenSlot {
            refs: 1,
            ..priced(200, now)
        };
        world
            .tokens
            .extend((5..TOKENS_PER_PAGE - 1).map(|slot| (slot, counted)));
        {
            let mut chain = chain.lock().unwrap();
            world.install(&p, &mut chain);
            let draft = visitor(2, status::DRAFT, 0, &[], now);
            chain.accounts.insert(p.spec(2), raw(&draft));
        }
        app.admissions
            .pin(key, b58(&VISITOR), snapshot.clone(), history, now as u64);

        // Three new tokens, one free slot: no weights.
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        assert_eq!(waiting(&app, 2), Some("capacity"));
        assert_eq!(status_of(&app).await.1["freeBoardSlots"], 1);

        // Two slots lose their last holder (its state was closed): the
        // tokens in them are nobody's, and the three fit.
        let dropped = TokenSlot {
            refs: 0,
            ..priced(201, now)
        };
        for slot in 10..12 {
            world.tokens[slot].1 = dropped;
        }
        world.install(&p, &mut chain.lock().unwrap());
        reconcile(&config, &app).await.unwrap();
        assert_eq!(ops(&taken(&chain)), [SET_WEIGHTS]);
        assert_eq!(waiting(&app, 2), None);
        // Those slots are spoken for: nothing is left for another index.
        let room = app.capacity.read().unwrap().clone().unwrap();
        assert_eq!((room.served, room.free_slots), (2, 0));

        // Active: the nobody's slots are retired in one transaction, then
        // named again with the empty ones. The board does not grow for a
        // visitor's index.
        let active = visitor(2, status::ACTIVE, 1, &mints, now);
        chain
            .lock()
            .unwrap()
            .accounts
            .insert(p.spec(2), raw(&active));
        reconcile(&config, &app).await.unwrap();
        let sent = taken(&chain);
        assert!(!ops(&sent).contains(&INIT_PAGE));
        assert_eq!(ops(&sent), [SET_TOKEN; 4]);
        let retired: Vec<(u8, Pubkey)> = decode(&sent[0].1)
            .1
            .iter()
            .map(|(_, _, data)| (data[1], data[2..34].try_into().unwrap()))
            .collect();
        assert_eq!(retired, [(10, [0; 32]), (11, [0; 32])]);
        let named: Vec<(u8, Pubkey)> = sent[1..]
            .iter()
            .map(|(_, wire)| {
                let data = &decode(wire).1[0].2;
                (data[1], data[2..34].try_into().unwrap())
            })
            .collect();
        let slots: Vec<u8> = named.iter().map(|(slot, _)| *slot).collect();
        assert_eq!(slots, [10, 11, 149]);
        assert_eq!(named.iter().map(|(_, mint)| *mint).collect::<Vec<_>>(), new);
    }

    #[tokio::test]
    async fn a_visitors_index_is_suspended_once_when_its_time_is_up() {
        use depthmark::opcode::{CANCEL_CRANK, SET_WEIGHTS};
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let p = config.program;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        let now = feed_kit::now_s() as i64;
        // Index 1 is a visitor's this time: nothing is pinned.
        let config = Config {
            pinned: vec![],
            ..config
        };
        let ttl = config.visitor_ttl_s;
        let mut world = resting(now);
        world.spec.creator = VISITOR;
        let crank = world.held.cranks[0];
        let install = |world: &World| {
            let mut chain = chain.lock().unwrap();
            world.install(&p, &mut chain);
            chain
                .accounts
                .insert(p.crank(crank_kind::UPDATE_LEVEL, 1, &crank), vec![0; 322]);
        };

        // A second short of two days: served, and left as it is.
        world.spec.created_at = now - ttl + 30;
        install(&world);
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        assert_eq!(served_ids(&app), [1]);

        // Two days: Solana refuses the suspension at first (simulated, so
        // nothing is paid), and it is not offered again every pass.
        world.spec.created_at = now - ttl;
        install(&world);
        chain.lock().unwrap().fail = vec![SET_WEIGHTS];
        reconcile(&config, &app).await.unwrap();
        assert_eq!(ops(&taken(&chain)), [SET_WEIGHTS]);
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        assert_eq!(served_ids(&app), Vec::<u32>::new());
        assert_eq!(app.indices.read().unwrap()[&1].status, "active");

        // Its wait over, it lands: weights of the next epoch, flagged an
        // emergency, with no constituents. That suspends it (`spec.rs`).
        chain.lock().unwrap().fail.clear();
        app.notes.lock().unwrap().backoff = Default::default();
        reconcile(&config, &app).await.unwrap();
        let sent = taken(&chain);
        assert_eq!(ops(&sent), [SET_WEIGHTS]);
        let (keys, instructions) = decode(&sent[0].1);
        let end = p.set_weights(
            &config.reporter.pubkey(),
            1,
            world.spec.epoch + 1,
            true,
            &[],
        );
        assert_eq!(instructions[0].2, end.data);
        assert_eq!(*instructions[0].2.last().unwrap(), 0, "n = 0");
        assert!(keys.contains(&p.spec(1)));
        // Solana still shows it active for a moment, where the program
        // would take the same instruction again: it is not sent twice.
        for _ in 0..3 {
            reconcile(&config, &app).await.unwrap();
        }
        assert_eq!(opcodes(&chain), Vec::<u8>::new());

        // Suspended: its crank is cancelled, once, and nothing gives it
        // weights again, whatever is on record for its rule.
        world.spec.status = status::SUSPENDED;
        install(&world);
        let (key, snapshot, history) = measured().await;
        app.prepared
            .insert(key.clone(), (snapshot.clone(), history.clone()));
        app.admissions
            .pin(key, b58(&VISITOR), snapshot, history, now as u64);
        reconcile(&config, &app).await.unwrap();
        assert_eq!(ops(&taken(&chain)), [CANCEL_CRANK]);
        for _ in 0..2 {
            reconcile(&config, &app).await.unwrap();
            depth_pass(&config, &app).await.unwrap();
        }
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        assert_eq!(waiting(&app, 1), None);
    }

    #[tokio::test]
    async fn the_state_of_a_retired_and_of_a_closed_index_is_swept_away() {
        use depthmark::opcode::{CANCEL_CRANK, CLOSE_STATE};
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let p = config.program;
        let app = App::new(crate::source::Source::Dir("/nowhere".into()), None);
        let now = feed_kit::now_s() as i64;
        // Index 1, pinned, was retired by its creator with both cranks
        // still scheduled. Index 2's spec was retired and closed: all that
        // is left of it is a state, on board page 1, and its level crank.
        let mut world = world(now);
        world.registry.index_count = 2;
        world.spec.status = status::RETIRED;
        world.held.cranks = [[0xC0; 8], [0xC1; 8]];
        let orphan_nonce = [0x0F; 8];
        let mut orphan = state(&[(6, 1, 0), (7, 1, 1)]);
        orphan.id = 2;
        orphan.cranks[0] = [0xC2; 8];
        world.levels.slots[2] = LevelSlot {
            index_id: 2,
            state_nonce: orphan_nonce,
            ..LevelSlot::default()
        };
        world.payer.boards[1] = [0xB1; 8];
        let cranks = [
            p.crank(crank_kind::UPDATE_LEVEL, 1, &[0xC0; 8]),
            p.crank(crank_kind::ROLL, 1, &[0xC1; 8]),
            p.crank(crank_kind::UPDATE_LEVEL, 2, &[0xC2; 8]),
        ];
        {
            let mut chain = chain.lock().unwrap();
            world.install(&p, &mut chain);
            let second = board(1, &[(0, priced(6, now)), (1, priced(7, now))]);
            chain.accounts.insert(p.board(1, &[0xB1; 8]), raw(&second));
            chain
                .accounts
                .insert(p.state(2, &orphan_nonce), raw(&orphan));
            for crank in cranks {
                chain.accounts.insert(crank, vec![0; 322]);
            }
            // A crank that cannot be cancelled: its state is not closed
            // over it, or nothing would name the crank again.
            chain.fail = vec![CANCEL_CRANK];
        }
        reconcile(&config, &app).await.unwrap();
        assert_eq!(ops(&taken(&chain)), [CANCEL_CRANK; 3]);
        // The closed spec is not listed; the retired one is, unserved.
        assert_eq!(
            app.indices
                .read()
                .unwrap()
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            [1]
        );
        assert_eq!(served_ids(&app), Vec::<u32>::new());

        chain.lock().unwrap().fail.clear();
        reconcile(&config, &app).await.unwrap();
        let sent = taken(&chain);
        assert_eq!(
            ops(&sent),
            [
                CANCEL_CRANK,
                CANCEL_CRANK,
                CLOSE_STATE,
                CANCEL_CRANK,
                CLOSE_STATE
            ]
        );
        let reporter = config.reporter.pubkey();
        let sent_as = |wire: &[u8]| {
            let (keys, instructions) = decode(wire);
            let (_, accounts, data) = &instructions[0];
            let keys: Vec<Pubkey> = accounts.iter().map(|i| keys[*i]).collect();
            (data.clone(), keys)
        };
        let built = |ix: Instruction| {
            let keys: Vec<Pubkey> = ix.accounts.iter().map(|meta| meta.pubkey).collect();
            (ix.data, keys)
        };
        for (wire, crank) in [&sent[0].1, &sent[1].1, &sent[3].1].into_iter().zip(cranks) {
            assert!(sent_as(wire).1.contains(&crank));
        }
        // The retired index's state, with the page it draws on...
        assert_eq!(
            sent_as(&sent[2].1),
            built(p.close_state(&reporter, &world.payer, 1, &world.state_nonce, &[0]))
        );
        // ...and the closed one's, named by the address its spec had.
        let closed = p.close_state(&reporter, &world.payer, 2, &orphan_nonce, &[1]);
        assert!(closed.accounts.iter().any(|meta| meta.pubkey == p.spec(2)));
        assert_eq!(sent_as(&sent[4].1), built(closed));

        // Closed in the rollup: nothing is left to do, or to look for.
        {
            let mut chain = chain.lock().unwrap();
            chain.accounts.remove(&p.state(1, &world.state_nonce));
            chain.accounts.remove(&p.state(2, &orphan_nonce));
            for crank in cranks {
                chain.accounts.remove(&crank);
            }
            world.levels.slots[1] = LevelSlot::default();
            world.levels.slots[2] = LevelSlot::default();
            chain
                .accounts
                .insert(p.levels(0, &world.levels_nonce), raw(&world.levels));
        }
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
    }

    #[tokio::test]
    async fn a_sponsored_draft_without_a_snapshot_is_measured_exactly_once() {
        use crate::source::tests::{live_over, mock_coingecko};
        use depthmark::opcode::SET_WEIGHTS;
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let sponsor = [0x5A; 32];
        let config = Config {
            sponsor: Some(sponsor),
            ..config(&url, &url)
        };
        let p = config.program;
        let (base, asked) = mock_coingecko().await;
        let source = live_over(&base, PRICE_CACHE, Duration::from_secs(900));
        let app = App::new(source, None);
        let calls = || asked.lock().unwrap().len() as u64;
        let now = feed_kit::now_s() as i64;
        let mut world = resting(now);
        world.registry.index_count = 3;
        // Draft 2 was paid for by the relayer; draft 3, the same rule, by
        // its own creator. Neither has an admission: the service restarted.
        let mut sponsored = visitor(2, status::DRAFT, 0, &[], now);
        sponsored.payer = sponsor;
        {
            let mut chain = chain.lock().unwrap();
            world.install(&p, &mut chain);
            chain.accounts.insert(p.spec(2), raw(&sponsored));
            let own = visitor(3, status::DRAFT, 0, &[], now);
            chain.accounts.insert(p.spec(3), raw(&own));
            // Its weights do not land at first.
            chain.fail = vec![SET_WEIGHTS];
        }

        reconcile(&config, &app).await.unwrap();
        // One measurement, of the sponsored draft, counted with the
        // previews; its weights were sent from it.
        let measured = calls();
        assert!(measured > 20, "{measured} calls");
        assert_eq!(
            app.meter.lock().unwrap().used(now as u64),
            (measured, measured)
        );
        let sent = taken(&chain);
        assert_eq!(ops(&sent), [SET_WEIGHTS]);
        assert!(decode(&sent[0].1).0.contains(&p.spec(2)));
        // The self-paid draft is nobody's to measure.
        assert_eq!(waiting(&app, 3), Some("admission"));

        // The send is offered again after its wait, from the same
        // snapshot: no second measurement, however many passes.
        for _ in 0..3 {
            reconcile(&config, &app).await.unwrap();
        }
        assert_eq!((opcodes(&chain), calls()), (vec![], measured));
        app.notes.lock().unwrap().backoff = Default::default();
        chain.lock().unwrap().fail.clear();
        reconcile(&config, &app).await.unwrap();
        let again = taken(&chain);
        assert_eq!(ops(&again), [SET_WEIGHTS]);
        assert_eq!(decode(&again[0].1).1[0].2, decode(&sent[0].1).1[0].2);
        assert_eq!(calls(), measured);
        assert_eq!(waiting(&app, 2), None);

        // A sponsored draft whose one measurement is used up or has
        // lapsed is not measured again; it says what it waits for.
        let mut late = visitor(4, status::DRAFT, 0, &[], now);
        late.payer = sponsor;
        late.creator = [0xC8; 32];
        world.registry.index_count = 4;
        {
            let mut chain = chain.lock().unwrap();
            chain.accounts.insert(p.registry(), raw(&world.registry));
            chain.accounts.insert(p.spec(4), raw(&late));
            chain.fail = vec![SET_WEIGHTS];
        }
        reconcile(&config, &app).await.unwrap();
        // The sector's documents are 30 s fresh: only what is not shared
        // was fetched, and the weights were offered once.
        let second = calls();
        assert_eq!(ops(&taken(&chain)), [SET_WEIGHTS]);
        app.admissions
            .purge(now as u64 + admit::ADMISSION_TTL_S + 1);
        app.notes.lock().unwrap().backoff = Default::default();
        for _ in 0..2 {
            reconcile(&config, &app).await.unwrap();
        }
        assert_eq!((opcodes(&chain), calls()), (vec![], second));
        assert_eq!(waiting(&app, 4), Some("a measurement"));
    }

    #[tokio::test]
    async fn the_solana_sender_simulates_first_and_the_rollup_sender_does_not() {
        let answers = || vec![("sendTransaction", json!("sig"))];
        let (l1, l1_seen) = rpc_server(answers()).await;
        let (send, send_seen) = rpc_server(vec![]).await;
        let (er, er_seen) = rpc_server(answers()).await;
        let options = |seen: &Mutex<Vec<Value>>| seen.lock().unwrap()[0]["params"][1].clone();

        // What `Config::from_env` builds, and the tests' `config` with it.
        let (to_l1, to_er) = ledgers(&l1, Some(&send), &er).unwrap();
        to_l1.send_transaction(&[1]).await.unwrap();
        to_er.send_transaction(&[1]).await.unwrap();
        assert_eq!(options(&l1_seen)["skipPreflight"], json!(false));
        assert_eq!(options(&l1_seen)["preflightCommitment"], json!("confirmed"));
        assert_eq!(options(&er_seen)["skipPreflight"], json!(true));
        assert!(send_seen.lock().unwrap().is_empty());

        // The fallback Solana endpoint is asked the same way: a refusal
        // by simulation is never turned into a paid failure there.
        let (refusing, _) = rpc_server(vec![]).await;
        let (to_l1, _) = ledgers(&refusing, Some(&send), &er).unwrap();
        assert!(to_l1.send_transaction(&[1]).await.is_err());
        assert_eq!(options(&send_seen)["skipPreflight"], json!(false));

        let config = config(&l1, &er);
        l1_seen.lock().unwrap().clear();
        er_seen.lock().unwrap().clear();
        config.l1.send_transaction(&[2]).await.unwrap();
        config.er.send_transaction(&[2]).await.unwrap();
        assert_eq!(options(&l1_seen)["skipPreflight"], json!(false));
        assert_eq!(options(&er_seen)["skipPreflight"], json!(true));
    }

    #[tokio::test]
    async fn a_price_tick_does_not_read_every_spec_again() {
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let app = App::new(
            crate::source::Source::Dir(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures").into()),
            None,
        );
        let now = feed_kit::now_s() as i64;
        resting(now).install(&config.program, &mut chain.lock().unwrap());
        let reads = |chain: &Mutex<Ledger>| std::mem::take(&mut chain.lock().unwrap().reads);

        // A reconcile pass reads the payer, the boards, the registry, and
        // each batch of specs with its level pages and states.
        reconcile(&config, &app).await.unwrap();
        assert_eq!(reads(&chain), 6);
        let held = app.held.read().unwrap().clone().unwrap().1;
        assert_eq!(held, (1..=5u8).map(|mint| [mint; 32]).collect::<Vec<_>>());
        // A price tick after it reads the payer and the boards only.
        price_tick(&config, &app).await.unwrap();
        assert_eq!(reads(&chain), 2);
        // Unless that pass is too long ago to go by, or never ran.
        let old = feed_kit::now_s() - HELD_MAX_AGE_S - 1;
        *app.held.write().unwrap() = Some((old, vec![]));
        price_tick(&config, &app).await.unwrap();
        assert_eq!(reads(&chain), 6);
        assert_eq!(app.held.read().unwrap().clone().unwrap().1, held);
        *app.held.write().unwrap() = None;
        price_tick(&config, &app).await.unwrap();
        assert_eq!(reads(&chain), 6);
    }

    #[test]
    fn the_room_on_the_board_is_what_no_state_and_no_served_index_holds() {
        let now = 1_800_000_000;
        let mints = |from: u8| -> Vec<Pubkey> { (from..from + 5).map(|m| [m; 32]).collect() };
        // Index 1 is served and holds tokens 1 to 5; 4 and 5 have no slot
        // yet. Index 2 is not served: its tokens 10 to 14 are nobody's.
        let indices = [
            on_chain(spec_of(1, status::ACTIVE, 1, &mints(1), now), None, true),
            on_chain(spec_of(2, status::ACTIVE, 1, &mints(10), now), None, false),
        ];
        let with = |refs: u16, flags: u16, mint: u8| TokenSlot {
            refs,
            flags,
            ..priced(mint, now)
        };
        let mut slots = vec![
            (0, with(1, 0, 1)),
            (1, with(0, 0, 2)),
            (2, with(0, 0, 3)),
            // Nobody's: no state counts on it, no served index wants it.
            (3, with(0, 0, 10)),
            // Retired and let go of.
            (4, with(0, TOKEN_RETIRED, 11)),
            // A suspended index's state still counts on these, retired or not.
            (5, with(1, 0, 12)),
            (6, with(2, TOKEN_RETIRED, 13)),
        ];
        // Every other slot of the page but two is counted on as well.
        slots.extend((7..TOKENS_PER_PAGE - 2).map(|slot| (slot, with(1, 0, 99))));
        let boards = [board(0, &slots)];
        let room = capacity_of(5, &boards, &indices, 77);
        // Two empty, one nobody's, one retired: four, less the two slots
        // tokens 4 and 5 are waiting for.
        assert_eq!((room.read_at, room.max_live, room.served), (77, 5, 1));
        assert_eq!(room.free_slots, 2);
        let placed: Vec<String> = mints(1).iter().map(|mint| b58(mint)).collect();
        assert_eq!(room.placed, placed.into_iter().collect());
        // Tokens the served index holds cost a newcomer nothing.
        let newcomer =
            |names: &[u8]| -> Vec<String> { names.iter().map(|mint| b58(&[*mint; 32])).collect() };
        assert_eq!(room.check(&newcomer(&[1, 2, 3, 4, 5, 20, 21]), &[]), Ok(()));
        assert_eq!(
            room.check(&newcomer(&[1, 2, 3, 20, 21, 22]), &[]),
            Err(admit::Full::Slots)
        );
        // No page at all is no room.
        assert_eq!(capacity_of(5, &[], &indices, 77).free_slots, 0);
    }

    #[test]
    fn a_price_is_held_fresh_for_three_price_intervals_within_the_programs_limits() {
        let age = |every_s: u64| {
            let config = Config {
                price_every: Duration::from_secs(every_s),
                ..config("http://127.0.0.1:1", "http://127.0.0.1:2")
            };
            config.price_max_age_s()
        };
        // The default: a post a minute, fresh for three.
        assert_eq!(age(60), 180);
        assert_eq!((age(20), age(45), age(120)), (60, 135, 360));
        // Never under the program's default of 30 s...
        assert_eq!((age(0), age(1), age(5), age(10)), (30, 30, 30, 30));
        // ...nor over the 900 s it accepts at a `Reseed`.
        assert_eq!((age(300), age(301), age(3_600)), (900, 900, 900));
        assert_eq!(
            (DEFAULT_MAX_AGE_S, MAX_MAX_AGE_S),
            (30, 900),
            "the program's limits moved"
        );
    }

    /// The posts of a `PostPrices`: `(slot, price in 1e-12 dollars)`.
    fn posts(wire: &[u8]) -> Vec<(u8, u64)> {
        let data = &decode(wire).1[0].2;
        (0..usize::from(data[1]))
            .map(|i| {
                let at = 2 + 19 * i;
                let price = u64::from_le_bytes(data[at + 1..at + 9].try_into().unwrap());
                (data[at], price)
            })
            .collect()
    }

    /// Devnet, 14 Dec 2026: for ten minutes after a depth pass a reading
    /// 2% from the pool price that pass saw was not posted. A token's
    /// price went stale and its five-token index halted.
    #[tokio::test]
    async fn a_price_tick_posts_the_feeds_reading_whatever_the_last_pass_saw_in_a_pool() {
        use depthmark::opcode::POST_PRICES;
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let app = App::new(
            crate::source::Source::Dir(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures").into()),
            None,
        );
        let now = feed_kit::now_s() as i64;
        // Index 1 holds the sample sector's first five tokens.
        resting(now).install(&config.program, &mut chain.lock().unwrap());
        reconcile(&config, &app).await.unwrap();
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        // A depth pass a moment ago saw every one of them at half the
        // feed's price in its deepest pool, and their pools 40 bps apart.
        let (_, mut snapshot, _) = measured().await;
        snapshot.as_of = now as u64;
        for token in &mut snapshot.tokens {
            token.pool_price_usd = token.price_usd.map(|price| price / 2.0);
            token.price_spread_bps = Some(40);
        }
        app.indices.write().unwrap().get_mut(&1).unwrap().snapshot = Some(snapshot);

        price_tick(&config, &app).await.unwrap();
        let sent = taken(&chain);
        assert_eq!(ops(&sent), [POST_PRICES]);
        // All five are posted, towards the feed's price (the board held a
        // millionth of a dollar; the program's cap walks it in)...
        let posted = posts(&sent[0].1);
        assert_eq!(
            posted.iter().map(|(slot, _)| *slot).collect::<Vec<_>>(),
            [0, 1, 2, 3, 4]
        );
        assert!(posted.iter().all(|(_, price)| *price > 1_000_000));
        // ...with the confidence the pass measured.
        let data = &decode(&sent[0].1).1[0].2;
        assert_eq!(u16::from_le_bytes([data[11], data[12]]), 40);
        assert!(app.last_landed.load(Ordering::Relaxed) > 0);
    }

    #[tokio::test]
    async fn a_constituent_whose_prices_disagree_at_a_pass_is_warned_about_and_still_posted() {
        use crate::snapshot::tests::{fixtures_with_pool_prices, CCC_POOL};
        use depthmark::opcode::POST_PRICES;
        use tracing_subscriber::layer::SubscriberExt;
        let faults = crate::log::Faults::default();
        let _guard = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(crate::log::Capture(faults.clone())),
        );
        let chain = Arc::new(Mutex::new(Ledger::default()));
        let url = chain_server([9; 32], chain.clone()).await;
        let config = config(&url, &url);
        let now = feed_kit::now_s() as i64;
        // Index 1, pinned, holds the sample sector's first five tokens at
        // weights set a moment ago, under the sample rule.
        let rule = crate::chain::tests::fixture()["inputs"]["index"]["rule"]
            .as_str()
            .unwrap()
            .to_string();
        let mut world = resting(now);
        world.spec = with_rule(world.spec, &rule);
        world.install(&config.program, &mut chain.lock().unwrap());
        // At this pass CCC's only pool prices it 3% above the feed.
        let dir = fixtures_with_pool_prices("held-disagrees", &[(CCC_POOL, "0.0434")]);
        let app = App::new(crate::source::Source::Dir(dir), None);

        depth_pass(&config, &app).await.unwrap();
        // Nothing is due, so nothing is sent; the pass says what it saw.
        assert_eq!(opcodes(&chain), Vec::<u8>::new());
        let fault = faults.lock().unwrap().clone().expect("a warning");
        assert!(
            fault.message.starts_with(
                "feed and pool prices of a constituent disagree; it is still posted from the feed index=1"
            ),
            "{}",
            fault.message
        );
        for part in [
            r#"symbol="CCC""#,
            "feed_usd=0.0421",
            "pool_usd=0.0434",
            "bps=300",
        ] {
            assert!(fault.message.contains(part), "{}", fault.message);
        }
        {
            let views = app.indices.read().unwrap();
            let view = serde_json::to_value(&views[&1]).unwrap();
            let notes = view["notes"].as_array().unwrap();
            assert_eq!(notes.len(), 1, "{notes:?}");
            let note = notes[0].as_str().unwrap();
            assert!(
                note.starts_with("CCC (") && note.contains("disagree by 3.0%"),
                "{note}"
            );
            assert!(note.ends_with("stays priced from the feed"), "{note}");
            // It stays in the measured selection: nothing drops it at the
            // next weights over one reading.
            let chosen = &views[&1].snapshot.as_ref().unwrap().selection.constituents;
            assert!(chosen.iter().any(|c| c.symbol == "CCC"));
        }

        // And its price goes on being posted, with the others'.
        price_tick(&config, &app).await.unwrap();
        let sent = taken(&chain);
        assert_eq!(ops(&sent), [POST_PRICES]);
        let slots: Vec<u8> = posts(&sent[0].1).iter().map(|(slot, _)| *slot).collect();
        assert_eq!(slots, [0, 1, 2, 3, 4]);

        // A later pass that finds them agreeing takes the note away.
        let plain = App::new(
            crate::source::Source::Dir(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures").into()),
            None,
        );
        *faults.lock().unwrap() = None;
        depth_pass(&config, &plain).await.unwrap();
        assert!(plain.indices.read().unwrap()[&1].notes.is_empty());
        assert_eq!(*faults.lock().unwrap(), None);
    }
}
