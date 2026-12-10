//! The loops that keep indices alive: read the chain, measure depth, set
//! weights, post prices, reseed, and help a crank that fell behind.
//!
//! **None of this has run against a cluster or with a CoinGecko key.** It
//! compiles, and every decision it makes is a tested pure function
//! (`reporter`, `rebalance`, `snapshot`, and the two below). What a real
//! rollup does with the transactions is the first devnet milestone.
//!
//! Every step is written to be repeated: a pass that fails half way is
//! simply run again, and nothing is remembered between passes but what the
//! chain holds.

use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

use anyhow::{anyhow, bail, Context, Result};
use depthmark::{
    spec::REBALANCE_INTERVAL,
    state::{
        crank_kind, page_kind, slot_of, status, IndexSpec, IndexState, LevelBoard, LevelSlot,
        Registry, TokenBoard, TOKEN_RETIRED,
    },
};
use feed_kit::{
    budget::{Budget, Poll},
    rpc::Rpc,
    solana::{b58, pubkey, sign_transaction, Instruction, Keypair, Pubkey},
};
use indexmath::rules::Rule;

use crate::{
    cg,
    chain::{pages_of, read, Program},
    http::{history_of, level_view, slug, App},
    rebalance::weekly_due,
    reporter::{assign_slots, crank_lagging, cross_checked, plan_posts, Reading},
    snapshot::{self, MULTI},
};

/// Board pages the service looks for.
const MAX_BOARD_PAGES: u8 = 8;
/// A rollup slot, for turning seconds into crank intervals.
// ponytail: MagicBlock's default block time from memory; read it from the
// validator before relying on a crank's period.
const SLOT_MS: u64 = 50;
/// A snapshot's pool price is compared with the feed while it is this fresh.
const CROSS_CHECK_AGE_S: u64 = 600;
/// A constituent without a fresh price for this long is dead.
pub const DEAD_AFTER_S: i64 = 1_800;

pub struct Config {
    pub program: Program,
    pub l1: Rpc,
    pub er: Rpc,
    pub reporter: Keypair,
    pub price_every: Duration,
    pub depth_every: Duration,
    pub bind: SocketAddr,
}

fn var(name: &str) -> Result<String> {
    std::env::var(name).map_err(|_| anyhow!("{name} is not set"))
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
        let l1 = Rpc::new(&var("L1_RPC_URL")?)?;
        Ok(Self {
            program: Program {
                id: pubkey(&var("DEPTHMARK_PROGRAM_ID")?)?,
            },
            l1: match std::env::var("L1_SEND_URL") {
                Ok(url) => l1.with_fallback(&url),
                Err(_) => l1,
            },
            er: Rpc::new(&var("ER_RPC_URL")?)?,
            reporter: Keypair::from_json(&var("REPORTER_KEYPAIR_JSON")?)?,
            price_every: seconds("PRICE_EVERY_S", 60)?,
            depth_every: seconds("DEPTH_EVERY_S", 7_200)?,
            bind: var("HTTP_BIND")
                .unwrap_or_else(|_| "127.0.0.1:8787".into())
                .parse()
                .context("HTTP_BIND")?,
        })
    }

    /// The polling this configuration will do, for the budget to accept or
    /// refuse before the first call: prices for up to 60 tokens, and a
    /// depth pass of up to 120 calls.
    pub fn polls(&self) -> Vec<Poll> {
        vec![
            Poll::new("prices", self.price_every, 2),
            Poll::new("depth", self.depth_every, 120),
        ]
    }
}

/// One index as the chain holds it.
pub struct OnChain {
    pub id: u32,
    pub spec: IndexSpec,
    pub state: Option<IndexState>,
    pub level: Option<LevelSlot>,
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

async fn boards(config: &Config) -> Result<Vec<TokenBoard>> {
    let keys: Vec<Pubkey> = (0..MAX_BOARD_PAGES)
        .map(|page| config.program.board(page))
        .collect();
    Ok(config
        .er
        .multiple_accounts(&keys)
        .await?
        .into_iter()
        .flatten()
        .filter_map(|bytes| read::<TokenBoard>(&bytes))
        .collect())
}

/// Reads every index from Solana and its state and level from the rollup,
/// and refreshes what the API shows of them.
pub async fn refresh_chain(config: &Config, app: &App) -> Result<Vec<OnChain>> {
    let program = &config.program;
    let registry: Registry = config
        .l1
        .account(&program.registry())
        .await?
        .and_then(|bytes| read(&bytes))
        .ok_or_else(|| anyhow!("no registry: is the program initialised?"))?;
    let ids: Vec<u32> = (1..=registry.index_count).collect();
    let mut found = vec![];
    for chunk in ids.chunks(50) {
        let specs = config
            .l1
            .multiple_accounts(&chunk.iter().map(|id| program.spec(*id)).collect::<Vec<_>>())
            .await?;
        let states = config
            .er
            .multiple_accounts(
                &chunk
                    .iter()
                    .map(|id| program.state(*id))
                    .collect::<Vec<_>>(),
            )
            .await?;
        let pages = config
            .er
            .multiple_accounts(
                &chunk
                    .iter()
                    .map(|id| program.level_page(*id))
                    .collect::<Vec<_>>(),
            )
            .await?;
        for (i, id) in chunk.iter().enumerate() {
            // A closed spec is simply gone.
            let Some(spec) = specs[i].as_deref().and_then(read::<IndexSpec>) else {
                continue;
            };
            found.push(OnChain {
                id: *id,
                spec,
                state: states[i].as_deref().and_then(read::<IndexState>),
                level: pages[i]
                    .as_deref()
                    .and_then(read::<LevelBoard>)
                    .map(|page| page.slots[slot_of(*id)]),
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
        view.level = index.level.as_ref().and_then(level_view);
    }
    Ok(found)
}

fn members(spec: &IndexSpec) -> Vec<Pubkey> {
    spec.constituents[..usize::from(spec.n)]
        .iter()
        .map(|c| c.mint)
        .collect()
}

/// Measures depth for every index, and sends new weights where they are
/// due: a draft's first, the weekly set, or an emergency set without a
/// dead token.
pub async fn depth_pass(config: &Config, app: &App) -> Result<()> {
    let now = feed_kit::now_s();
    let boards = boards(config).await?;
    for index in refresh_chain(config, app).await? {
        let spec = &index.spec;
        if spec.status == status::RETIRED {
            continue;
        }
        let text =
            String::from_utf8_lossy(&spec.rule[..usize::from(spec.rule_len).min(spec.rule.len())])
                .to_string();
        let Ok(mut rule) = Rule::parse(&text) else {
            tracing::warn!(
                index = index.id,
                "the published rule does not parse; skipped"
            );
            continue;
        };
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
        let snapshot = snapshot::build(&app.source, &rule, &held, now).await?;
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
    let boards = boards(config).await?;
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
                    conf_bps: spread.unwrap_or(50),
                },
            );
        }
    }
    for board in &boards {
        for batch in plan_posts(board, &readings, now as i64) {
            let instruction =
                config
                    .program
                    .post_prices(&config.reporter.pubkey(), board.page, &batch);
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
pub async fn reconcile(config: &Config, app: &App) -> Result<()> {
    let now = feed_kit::now_s() as i64;
    let program = &config.program;
    let reporter = config.reporter.pubkey();
    let boards = boards(config).await?;
    for index in refresh_chain(config, app).await? {
        let spec = &index.spec;
        if spec.status != status::ACTIVE {
            continue;
        }
        let held = index.state.as_ref().filter(|state| state.n > 0);
        if held.is_some_and(|state| state.epoch == spec.epoch) {
            // In step. Help the crank if the level is behind.
            let state = held.expect("checked");
            if index
                .level
                .as_ref()
                .is_none_or(|level| crank_lagging(level.updated_at, now, 30))
            {
                let _ = send(
                    &config.er,
                    &config.reporter,
                    &[program.update_level(index.id, &pages_of(state))],
                )
                .await;
            }
            continue;
        }
        // The state is behind the spec (or new, or the rollup was reset).
        let mints = members(spec);
        let Some((places, new)) = assign_slots(&boards, &mints) else {
            let page = boards.len() as u32;
            let _ = send(
                &config.er,
                &config.reporter,
                &[program.init_page(&reporter, page_kind::TOKEN_BOARD, page)],
            )
            .await;
            continue;
        };
        if !new.is_empty() {
            for (page, slot, mint) in new {
                let _ = send(
                    &config.er,
                    &config.reporter,
                    &[program.set_token(&reporter, page, slot, &mint)],
                )
                .await;
            }
            // The next price tick prices them; then the reseed passes.
            continue;
        }
        if index.level.is_none() {
            let _ = send(
                &config.er,
                &config.reporter,
                &[program.init_page(
                    &reporter,
                    page_kind::LEVEL_BOARD,
                    depthmark::state::page_of(index.id),
                )],
            )
            .await;
        }
        if index.state.is_none() {
            let _ = send(
                &config.er,
                &config.reporter,
                &[program.init_page(&reporter, page_kind::INDEX_STATE, index.id)],
            )
            .await;
        }
        if !reseed_ready(&boards, &mints, &places, now, 30) {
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
        // A state that lost its weights to a rollup reset resumes where
        // the level page says it was; a new index starts at 1,000.
        let resume = match (held, index.level.as_ref()) {
            (None, Some(level)) if level.index_id == index.id => (level.level, level.cap_level),
            _ => (0, 0),
        };
        match send(
            &config.er,
            &config.reporter,
            &[program.reseed(&reporter, index.id, resume, 0, &places, &pages)],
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
                let update = program.schedule_crank(
                    &reporter,
                    index.id,
                    crank_kind::UPDATE_LEVEL,
                    30_000 / SLOT_MS,
                    0,
                    spec.epoch,
                    &own,
                );
                let roll = program.schedule_crank(
                    &reporter,
                    index.id,
                    crank_kind::ROLL,
                    86_400_000 / SLOT_MS,
                    0,
                    spec.epoch,
                    &own,
                );
                for instruction in [update, roll] {
                    if let Err(error) = send(&config.er, &config.reporter, &[instruction]).await {
                        tracing::warn!(index = index.id, %error, "ScheduleCrank failed; the service updates the level itself");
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

/// Runs until the process ends.
pub async fn run(config: Config, app: Arc<App>, budget: &Budget) -> Result<()> {
    // Refuse a polling plan the key cannot carry before the first call.
    budget.plan(&config.polls())?;
    let config = Arc::new(config);
    let server = tokio::spawn(feed_kit::status::serve(
        config.bind,
        crate::http::router(app.clone()),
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
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use depthmark::state::{StateConstituent, TokenSlot, MAX_CONSTITUENTS, TOKENS_PER_PAGE};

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
            c,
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

    #[test]
    fn the_default_polling_fits_the_hackathon_key() {
        let polls = [
            Poll::new("prices", Duration::from_secs(60), 2),
            Poll::new("depth", Duration::from_secs(7_200), 120),
        ];
        let month: u64 = polls.iter().map(Poll::per_month).sum();
        // 86,400 for prices and 43,200 for depth.
        assert_eq!(month, 129_600);
        assert!(Budget::new(500, 500_000).plan(&polls).is_ok());
        // The demo plan's 10,000 calls a month cannot carry it, and the
        // service says so at startup instead of running dry mid-month.
        assert!(Budget::new(30, 10_000).plan(&polls).is_err());
    }
}
