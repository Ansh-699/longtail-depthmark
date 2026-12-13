//! The loops that keep indices alive: read the chain, measure depth, set
//! weights, post prices, reseed, and help a crank that fell behind.
//!
//! **None of this has run against a cluster or with a CoinGecko key.** It
//! compiles, and every decision it makes is a tested pure function
//! (`reporter`, `rebalance`, `snapshot`, and the two below). What a real
//! rollup does with the transactions is the first devnet milestone.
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
        LevelSlot, Nonce, Payer, Registry, TokenBoard, TOKEN_RETIRED,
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
    http::{history_of, level_view, slug, App, PayerStatus},
    rebalance::weekly_due,
    reporter::{assign_slots, crank_lagging, cross_checked, plan_posts, Reading, DEFAULT_CONF_BPS},
    snapshot::{self, MULTI},
};

/// A rollup slot, for turning seconds into crank intervals: the rollup's
/// configured block time, and 50.0 ms on average on the local rollup
/// (10 Dec 2026).
const SLOT_MS: u64 = 50;
/// Check drafts and run the level crank every eight seconds. Neither
/// operation calls CoinGecko. Prices keep their independent budget.
const RECONCILE_EVERY: Duration = Duration::from_secs(8);
const UPDATE_EVERY_SLOTS: u64 = RECONCILE_EVERY.as_millis() as u64 / SLOT_MS;
/// Roll's crank: every day and an hour. `Roll` refuses to run before a
/// full day, and Hydra's cranker parks a crank after ten failures in a row
/// (about 13 s on the local rollup), so a crank due a little early would
/// never roll.
const ROLL_EVERY_SLOTS: u64 = (ROLL_INTERVAL as u64 + 3_600) * 1_000 / SLOT_MS;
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
            reporter: Keypair::from_json(&var("REPORTER_KEYPAIR_JSON")?)?,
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

    /// The polling this configuration will do, for the budget to accept or
    /// refuse before the first call: prices for up to 60 tokens, and a
    /// depth pass of up to 300 calls (a 60-coin universe: 2 token calls,
    /// 60 pool lists, 16 composition calls and the tapes of up to about
    /// 220 concentrated pools, which an xStock-like sector reaches).
    pub fn polls(&self) -> Vec<Poll> {
        vec![
            Poll::new("prices", self.price_every, 2),
            Poll::new("depth", self.depth_every, DEPTH_PASS_CALLS),
        ]
    }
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
}

impl OnChain {
    /// The nonce its state was made at; zeros before it has one.
    pub fn state_nonce(&self) -> Nonce {
        self.level.map(|slot| slot.state_nonce).unwrap_or_default()
    }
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
/// and refreshes what the API shows of them.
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
            });
        }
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

/// Measures depth for every index, and sends new weights where they are
/// due: a draft's first, the weekly set, or an emergency set without a
/// dead token.
pub async fn depth_pass(config: &Config, app: &App) -> Result<()> {
    let now = feed_kit::now_s();
    let payer = payer_state(config).await?;
    let boards = boards(config, &payer).await?;
    for index in refresh_chain(config, app, &payer).await? {
        let spec = &index.spec;
        if spec.status == status::RETIRED {
            continue;
        }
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

/// Posts every price that is due.
pub async fn price_tick(config: &Config, app: &App) -> Result<()> {
    let now = feed_kit::now_s();
    let payer = payer_state(config).await?;
    let boards = boards(config, &payer).await?;
    let mints: Vec<String> = boards
        .iter()
        .flat_map(|board| board.slots.iter())
        .filter(|slot| slot.mint != [0; 32] && slot.flags & TOKEN_RETIRED == 0)
        .map(|slot| b58(&slot.mint))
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

/// Brings the rollup in line with Solana: a slot for every constituent, a
/// state for every active index, the spec's weights loaded once prices are
/// fresh, cranks scheduled, and a nudge for a level that fell behind.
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
    let indices = refresh_chain(config, app, &payer).await?;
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
            if boards.iter().any(|b| b.slots.iter().any(|s| s.refs != 0))
                || indices.iter().any(|i| i.state_nonce() != [0; 8])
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
            // A retired or suspended index's cranks can only fail now.
            if let Some(state) = index.state.as_ref().filter(|state| state.n > 0) {
                for kind in [crank_kind::UPDATE_LEVEL, crank_kind::ROLL] {
                    cancel_crank(config, kind, index.id, &state.cranks[usize::from(kind)]).await;
                }
            }
            continue;
        }
        let held = index.state.as_ref().filter(|state| state.n > 0);
        if held.is_some_and(|state| state.epoch == spec.epoch) {
            // In step. Schedule a crank that is missing or was made for
            // older weights (its replacement failed), then cancel that one,
            // and help the crank if the level is behind.
            let state = held.expect("checked");
            let pages = pages_of(state);
            for (kind, every) in CRANKS {
                let named = state.cranks[usize::from(kind)];
                if crank_epoch(&named) != state.epoch
                    && schedule_crank(
                        config,
                        &payer,
                        index.id,
                        &state_nonce,
                        kind,
                        every,
                        &pages,
                        state.epoch,
                    )
                    .await
                {
                    cancel_crank(config, kind, index.id, &named).await;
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
                for (kind, every) in CRANKS {
                    if schedule_crank(
                        config,
                        &payer,
                        index.id,
                        &state_nonce,
                        kind,
                        every,
                        &own,
                        spec.epoch,
                    )
                    .await
                    {
                        // The crank this one replaces, whose nonce the
                        // state kept until now: on other pages it only
                        // fails, on the same pages it runs twice.
                        if let Some(old) = held {
                            cancel_crank(config, kind, index.id, &old.cranks[usize::from(kind)])
                                .await;
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!(index = index.id, %error, "Reseed failed; the next pass tries again")
            }
        }
    }
    Ok(())
}

/// The cranks an index gets: `UpdateLevel` and `Roll`, with their periods.
const CRANKS: [(u8, u64); 2] = [
    (crank_kind::UPDATE_LEVEL, UPDATE_EVERY_SLOTS),
    (crank_kind::ROLL, ROLL_EVERY_SLOTS),
];

/// Schedules the index's crank of `kind` for the weights of `epoch` at a
/// fresh nonce ([`crank_nonce`]), which the state keeps; true if it landed.
#[allow(clippy::too_many_arguments)]
async fn schedule_crank(
    config: &Config,
    payer: &Payer,
    id: u32,
    state_nonce: &Nonce,
    kind: u8,
    every: u64,
    pages: &[u8],
    epoch: u32,
) -> bool {
    let schedule = config.program.schedule_crank(
        &config.reporter.pubkey(),
        payer,
        id,
        state_nonce,
        kind,
        every,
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

/// Runs until the process ends.
pub async fn run(config: Config, app: Arc<App>, budget: &Budget) -> Result<()> {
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
        let (board_nonce, levels_nonce, state_nonce) = ([0xB0; 8], [0x1E; 8], [0x57; 8]);
        // The cranks of the weights before, as the state names them.
        let old = [[0xC0; 8], [0xC1; 8]];
        let places = [(1, 0, 0), (2, 0, 1), (3, 0, 2), (4, 0, 3), (5, 0, 4)];

        let registry = Registry {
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
        };
        let mut constituents = [depthmark::state::Constituent {
            mint: [0; 32],
            w_sell_bps: 0,
            w_cap_bps: 0,
        }; MAX_CONSTITUENTS];
        for (i, (mint, _, _)) in places.iter().enumerate() {
            constituents[i] = depthmark::state::Constituent {
                mint: [*mint; 32],
                w_sell_bps: 2_000,
                w_cap_bps: 2_000,
            };
        }
        // Rebalanced to epoch 2 on Solana.
        let mut rule = [0; 510];
        rule[0] = b'x';
        let spec = IndexSpec {
            disc: *b"DMINDEXS",
            version: 1,
            bump: 255,
            status: status::ACTIVE,
            n: 5,
            min_n: 5,
            top_n: 20,
            cap_bps: 2_500,
            id: 1,
            epoch: 2,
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
        };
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
        let tokens: Vec<(usize, TokenSlot)> = places
            .iter()
            .map(|(mint, _, slot)| (usize::from(*slot), priced(*mint, now)))
            .collect();
        let mut levels = LevelBoard {
            disc: *b"DMLEVELS",
            version: 1,
            bump: 255,
            page: 0,
            _pad: [0; 4],
            slots: [LevelSlot::default(); 128],
        };
        levels.slots[1] = LevelSlot {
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
        };
        let mut held = state(&places);
        held.cranks = old;
        {
            let mut chain = chain.lock().unwrap();
            let accounts = &mut chain.accounts;
            accounts.insert(program.registry(), raw(&registry));
            accounts.insert(program.spec(1), raw(&spec));
            accounts.insert(program.payer(), raw(&payer));
            accounts.insert(program.board(0, &board_nonce), raw(&board(0, &tokens)));
            accounts.insert(program.levels(0, &levels_nonce), raw(&levels));
            accounts.insert(program.state(1, &state_nonce), raw(&held));
            for (kind, nonce) in old.iter().enumerate() {
                accounts.insert(program.crank(kind as u8, 1, nonce), vec![0; 322]);
            }
            // Both replacements fail.
            chain.fail = vec![depthmark::opcode::SCHEDULE_CRANK];
        }
        let opcodes = |chain: &Mutex<Chain>| -> Vec<u8> {
            chain
                .lock()
                .unwrap()
                .sent
                .iter()
                .map(|(op, _)| *op)
                .collect()
        };

        reconcile(&config, &app).await.unwrap();
        use depthmark::opcode::{CANCEL_CRANK, RESEED, SCHEDULE_CRANK};
        assert_eq!(
            opcodes(&chain),
            [RESEED, SCHEDULE_CRANK, SCHEDULE_CRANK],
            "the reseed lands; neither replacement does"
        );
        {
            // What the chain holds now: the state at epoch 2, still naming
            // the old cranks, which still exist.
            let mut chain = chain.lock().unwrap();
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
            [crank_kind::UPDATE_LEVEL, crank_kind::ROLL],
            "a later pass makes both cranks for the new weights: {:?}",
            opcodes(&chain)
        );
        assert_eq!(
            sent.iter().filter(|(op, _)| *op == CANCEL_CRANK).count(),
            2,
            "and cancels the two they replace"
        );

        // Once the chain names the new cranks, a pass leaves them alone.
        {
            let mut chain = chain.lock().unwrap();
            for (kind, nonce) in &made {
                held.cranks[usize::from(*kind)] = *nonce;
                chain
                    .accounts
                    .insert(program.crank(*kind, 1, nonce), vec![0; 322]);
            }
            for (kind, nonce) in old.iter().enumerate() {
                chain.accounts.remove(&program.crank(kind as u8, 1, nonce));
            }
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
        assert_eq!(
            opcodes(&chain),
            [
                RESEED,
                SCHEDULE_CRANK,
                CANCEL_CRANK,
                SCHEDULE_CRANK,
                CANCEL_CRANK
            ]
        );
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
        let polls = config("http://127.0.0.1:1", "http://127.0.0.1:2").polls();
        let month: u64 = polls.iter().map(Poll::per_month).sum();
        // 86,400 for prices and 108,000 for depth.
        assert_eq!(month, 194_400);
        assert!(Budget::new(500, 500_000).plan(&polls).is_ok());
        // The demo plan's 10,000 calls a month cannot carry it, and the
        // service says so at startup instead of running dry mid-month.
        assert!(Budget::new(30, 10_000).plan(&polls).is_err());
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
        assert_eq!(ops, [INIT_PAGE, RESEED, SCHEDULE_CRANK, SCHEDULE_CRANK]);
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
}
