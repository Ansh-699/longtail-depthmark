//! One pass from a rule to an index: universe, depth, selection.
//!
//! This is the whole method end to end and what the `snapshot` command
//! prints. The service runs the same pass on a timer; the web app's
//! preview runs it for a rule nobody has published yet.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use indexmath::{
    depth::{
        self, seasoned_quote, sellable_value, sellable_value_with, Ineligible, Measure, Method,
        Quote, Sellable, MAX_POOLS,
    },
    rules::Rule,
};
use serde::Serialize;
use serde_json::Value;

use crate::{
    cg::{self, Listed, PoolInfo, NETWORK},
    onchain,
    rebalance::{select, Candidate, Reason, Selection},
    source::Source,
};

/// `tokens/multi` and `pools/multi` take this many addresses a call.
pub const MULTI: usize = 30;
/// The largest universe one pass looks at, by market cap.
pub const UNIVERSE_MAX: usize = 60;
/// A token's pools considered, the largest by reserve among those quoted
/// in USDC, USDT or SOL: the composition of these is fetched.
pub const CANDIDATE_POOLS: usize = 8;

/// What a pass fetches beyond what the method needs.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Extra {
    /// Trades of constant-product pools too, which are valued by their
    /// quote side, and of concentrated pools walked on chain: the control
    /// group the audit checks each measure on.
    pub control_tapes: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolRow {
    pub address: String,
    /// Which side of GeckoTerminal's pool contains this constituent.
    pub candle_side: &'static str,
    pub dex: String,
    /// `walked` (its liquidity on chain), `measured`, `bounded` or
    /// `composition`; or why the pool is not counted.
    pub method: String,
    /// Trades on the tape the pool was measured from (0: not fetched).
    pub trades: usize,
    pub seasoned_usd: f64,
    pub depth_usd: f64,
    /// What the pool's trades measured, before the composition bound.
    pub measured_usd: Option<f64>,
    pub sellable_usd: f64,
    /// What each way of reading the tape says, where there is a tape.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub measures: Vec<Reading>,
}

/// One way of reading a pool's tape.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reading {
    pub measure: &'static str,
    pub depth_usd: Option<f64>,
}

/// A token's sellable value had its concentrated pools been read another way.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Alternative {
    pub measure: &'static str,
    pub sellable_usd: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenRow {
    pub mint: String,
    pub symbol: String,
    pub name: String,
    pub price_usd: Option<f64>,
    pub decimals: Option<u32>,
    pub market_cap_usd: Option<f64>,
    /// The market cap is the FDV: CoinGecko has no circulating supply.
    pub fdv_as_cap: bool,
    pub sellable_usd: f64,
    /// The same, with concentrated pools read by each [`Measure`].
    pub alternatives: Vec<Alternative>,
    /// The token's price in its deepest counted pool, to check the price
    /// feed against.
    pub pool_price_usd: Option<f64>,
    /// How far its counted pools disagree on the price: the confidence
    /// the reporter posts with.
    pub price_spread_bps: Option<u16>,
    pub pools: Vec<PoolRow>,
}

/// A token whose two prices, both read in this pass, are further apart
/// than the reporter's cross-check allows (`reporter::CROSS_CHECK_BPS`):
/// the feed's (`tokens/multi`) and its deepest counted pool's.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Disagreement {
    pub mint: String,
    pub symbol: String,
    pub feed_usd: f64,
    pub pool_usd: f64,
    /// How far the feed is from the pool, in basis points.
    pub bps: u32,
    /// In the index's current weights: it stays there and stays priced
    /// from the feed. Any other token is not selected.
    pub held: bool,
}

impl Disagreement {
    /// One line for the snapshot's notes: the token and both prices.
    pub fn note(&self) -> String {
        format!(
            "{} ({}): feed and pool prices disagree by {:.1}% (feed ${}, deepest pool ${}): {}",
            self.symbol,
            self.mint,
            f64::from(self.bps) / 100.0,
            self.feed_usd,
            self.pool_usd,
            if self.held {
                "it is in the index's weights and stays priced from the feed"
            } else {
                "not selected"
            }
        )
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub rule: Rule,
    pub impact_bps: u16,
    pub as_of: u64,
    pub selection: Selection,
    /// The tokens this pass's price cross-check turned on: one it left
    /// out of the selection for it, or a current constituent it kept.
    pub price_disagreements: Vec<Disagreement>,
    /// Every token of the universe with its pools, selected or not.
    pub tokens: Vec<TokenRow>,
    /// Parts of the rule this pass did not apply.
    pub notes: Vec<String>,
    /// CoinGecko calls this pass made (or would make live).
    pub calls: usize,
    pub attribution: &'static str,
}

pub const UNMEASURED: &str = "not counted: trades do not measure a depth";

fn pool_row(pool: &PoolInfo, mint: &str, sellable: &Sellable, tape: &[depth::Trade]) -> PoolRow {
    let counted = sellable.pools.iter().find(|p| p.address == pool.address);
    let skipped = sellable
        .skipped
        .iter()
        .find(|(address, _)| *address == pool.address);
    let method = match (counted, skipped) {
        (Some(p), _) => match p.method {
            Method::Walked => "walked",
            Method::Measured { .. } => "measured",
            Method::Bounded { .. } => "bounded",
            Method::Composition => "composition",
        },
        (None, Some((_, reason))) => match reason {
            Ineligible::Quote => "not counted: quote token",
            Ineligible::Young => "not counted: too young",
            Ineligible::NoComposition => "not counted: no composition",
            Ineligible::Thin => "not counted: thin",
            Ineligible::Quiet => "not counted: no volume",
            Ineligible::Unmeasured => UNMEASURED,
        },
        (None, None) => "not counted: beyond the five deepest",
    };
    PoolRow {
        address: pool.address.clone(),
        candle_side: if mint == pool.base_mint {
            "base"
        } else {
            "quote"
        },
        dex: pool.dex.clone(),
        method: method.to_string(),
        trades: tape.len(),
        seasoned_usd: counted.map_or(0.0, |p| p.seasoned_usd),
        depth_usd: counted.map_or(0.0, |p| p.depth_usd),
        measured_usd: counted.and_then(|p| match p.method {
            Method::Measured { .. } => Some(p.depth_usd),
            Method::Bounded { measured_usd, .. } => Some(measured_usd),
            Method::Composition | Method::Walked => None,
        }),
        sellable_usd: counted.map_or(0.0, |p| p.usd),
        measures: if tape.is_empty() {
            vec![]
        } else {
            [Measure::Median, Measure::Pairs, Measure::Regression]
                .into_iter()
                .map(|how| Reading {
                    measure: how.name(),
                    depth_usd: how.depth(tape).map(|(depth, _)| depth),
                })
                .collect()
        },
    }
}

async fn multi(
    source: &Source,
    kind: &str,
    addresses: &[String],
    query: &[(&str, &str)],
    calls: &mut usize,
) -> Result<Vec<Value>> {
    let paths: Vec<_> = addresses
        .chunks(MULTI)
        .map(|chunk| {
            format!(
                "onchain/networks/{NETWORK}/{kind}/multi/{}",
                chunk.join(",")
            )
        })
        .collect();
    *calls += paths.len();
    source.get_many(paths, query).await
}

/// Runs `rule` against `source` at `now_s`. `members` are the mints in the
/// index's current weights, which stay down to half the entry threshold.
pub async fn build(
    source: &Source,
    rule: &Rule,
    members: &[String],
    now_s: u64,
) -> Result<Snapshot> {
    build_with(source, rule, members, now_s, UNIVERSE_MAX, Extra::default()).await
}

/// [`build`] over at most `universe_max` coins of the rule's universe,
/// fetching `extra` as well.
pub async fn build_with(
    source: &Source,
    rule: &Rule,
    members: &[String],
    now_s: u64,
    universe_max: usize,
    extra: Extra,
) -> Result<Snapshot> {
    let mut calls = 0;
    let mut notes = vec![];
    let mut disagreements: Vec<Disagreement> = vec![];
    if rule.universe.megafilter.is_some() {
        notes.push("universe.megafilter is not applied yet: new launches enter through a category or the include list".to_string());
    }
    if !rule.filter.checks.is_empty() {
        notes.push("filter.checks are recorded with the rule and not enforced yet".to_string());
    }

    // 1. The universe: the rule's categories joined to Solana mints.
    let mut universe: Vec<Listed> = vec![];
    if !rule.universe.categories.is_empty() {
        let list = source
            .get("coins/list", &[("include_platform", "true")])
            .await?;
        calls += 1;
        for category in &rule.universe.categories {
            let query = [
                ("vs_currency", "usd"),
                ("category", category.as_str()),
                ("order", "market_cap_desc"),
                ("per_page", "100"),
                ("page", "1"),
            ];
            let markets = source.get("coins/markets", &query).await?;
            calls += 1;
            universe.extend(cg::join_universe(&markets, &list)?);
        }
    }
    for mint in &rule.universe.include {
        universe.push(Listed {
            coin_id: String::new(),
            symbol: String::new(),
            name: String::new(),
            mint: mint.clone(),
            market_cap_usd: None,
            fdv_as_cap: false,
            fdv_usd: None,
        });
    }
    let mut seen = HashSet::new();
    universe.retain(|coin| seen.insert(coin.mint.clone()));
    universe.sort_by(|a, b| {
        b.market_cap_usd
            .unwrap_or(f64::MAX)
            .total_cmp(&a.market_cap_usd.unwrap_or(f64::MAX))
    });
    universe.truncate(universe_max);

    // 2. Each token's price, decimals and cap.
    let mints: Vec<String> = universe.iter().map(|coin| coin.mint.clone()).collect();
    let mut tokens = HashMap::new();
    for document in multi(source, "tokens", &mints, &[], &mut calls).await? {
        for token in cg::tokens(&document)? {
            tokens.insert(token.address.clone(), token);
        }
    }
    // An included mint CoinGecko lists no coin for takes its name and cap
    // from the onchain token.
    for coin in &mut universe {
        let Some(token) = tokens.get(&coin.mint) else {
            continue;
        };
        if coin.symbol.is_empty() {
            coin.symbol = cg::symbol(token);
        }
        if coin.market_cap_usd.is_none() {
            let (cap, fdv) = (
                cg::positive(token.market_cap_usd),
                cg::positive(token.fdv_usd),
            );
            coin.market_cap_usd = cap.or(fdv);
            coin.fdv_as_cap = cap.is_none() && fdv.is_some();
            coin.fdv_usd = coin.fdv_usd.or(fdv);
        }
    }

    // 3. Each token's pools: the largest by reserve of those quoted in
    // USDC, USDT or SOL, then their composition.
    let mut listed: HashMap<&str, Vec<String>> = HashMap::new();
    let mut wanted: Vec<String> = vec![];
    let paths = mints
        .iter()
        .map(|mint| format!("onchain/networks/{NETWORK}/tokens/{mint}/pools"))
        .collect();
    let listings = source.get_many(paths, &[("page", "1")]).await?;
    for (mint, document) in mints.iter().zip(listings) {
        let mut found: Vec<PoolInfo> = cg::pools(&document)?
            .into_iter()
            .filter(|pool| {
                (pool.base_mint == *mint && depth::is_quote(&pool.quote_mint))
                    || (pool.quote_mint == *mint && depth::is_quote(&pool.base_mint))
            })
            .collect();
        calls += 1;
        found.sort_by(|a, b| {
            b.reserve_usd
                .unwrap_or(0.0)
                .total_cmp(&a.reserve_usd.unwrap_or(0.0))
        });
        // A repeated listing is one source of liquidity.
        let mut unique = HashSet::new();
        found.retain(|pool| unique.insert(pool.address.clone()));
        found.truncate(CANDIDATE_POOLS);
        for pool in &found {
            if !wanted.contains(&pool.address) {
                wanted.push(pool.address.clone());
            }
        }
        listed.insert(mint, found.into_iter().map(|pool| pool.address).collect());
    }
    let mut pools: HashMap<String, PoolInfo> = HashMap::new();
    let query = [
        ("include", "base_token,quote_token,dex"),
        ("include_composition", "true"),
    ];
    for document in multi(source, "pools", &wanted, &query, &mut calls).await? {
        for pool in cg::pools(&document)? {
            pools.insert(pool.address.clone(), pool);
        }
    }

    // 4. Depth: the quote side of a constant-product pool; for any other
    // among the five deepest that could count, its liquidity on chain, or
    // its tape where the chain cannot be read.
    let min_age_h = f64::from(rule.filter.pool_age_h_min);
    let mut ranked = vec![];
    let mut wants = vec![];
    for coin in &universe {
        let mut bare: Vec<(&PoolInfo, depth::Pool)> = listed
            .get(coin.mint.as_str())
            .map_or(&[][..], Vec::as_slice)
            .iter()
            .filter_map(|address| {
                let info = pools.get(address)?;
                let mut pool = cg::depth_pool(info, &coin.mint, &[], now_s)?;
                // A rule may ask for older pools than the method's 72 hours:
                // a pool younger than that is too young for this index.
                if pool.age_hours.is_some_and(|age| age < min_age_h) {
                    pool.age_hours = None;
                }
                Some((info, pool))
            })
            .collect();
        // Eligible first, by quote side: the first five are the ones that
        // can count.
        let rank = |pool: &depth::Pool| seasoned_quote(pool).unwrap_or(-1.0);
        bare.sort_by(|a, b| rank(&b.1).total_cmp(&rank(&a.1)));
        for (_, pool) in bare.iter().take(MAX_POOLS) {
            if pool.concentrated && seasoned_quote(pool).is_ok() {
                wants.push(onchain::Want {
                    pool: pool.address.clone(),
                    mint: coin.mint.clone(),
                    quote_mint: pool.quote_mint.clone(),
                });
            }
        }
        ranked.push(bare);
    }
    // Every pool's accounts in two batched reads; a pool the chain does
    // not answer for keeps the tape.
    let walks = match onchain::read(source, &wants, rule.impact_bps).await {
        Ok(walks) => walks,
        Err(error) => {
            notes.push(format!(
                "pool accounts could not be read ({error}): concentrated pools were measured from their trades"
            ));
            HashMap::new()
        }
    };
    let fraction = depth::impact_fraction(rule.impact_bps);
    let mut rows = vec![];
    let mut candidates = vec![];
    for (coin, bare) in universe.iter().zip(ranked) {
        let token = tokens.get(&coin.mint);
        let mut seen_pools = vec![];
        let mut tapes = vec![];
        for (i, (info, mut pool)) in bare.into_iter().enumerate() {
            // The walk in dollars at the quote token's price in this pool,
            // as the quote reserve that would pay the same.
            let walked_depth_usd = walks
                .get(&(pool.address.clone(), coin.mint.clone()))
                .and_then(|walk| {
                    Some(walk.quote * cg::pool_price(info, &pool.quote_mint)? / fraction)
                });
            let needs_tape = i < MAX_POOLS
                && seasoned_quote(&pool).is_ok()
                && ((pool.concentrated && walked_depth_usd.is_none()) || extra.control_tapes);
            if needs_tape {
                tapes.push((
                    i,
                    format!("onchain/networks/{NETWORK}/pools/{}/trades", info.address),
                ));
            }
            pool.walked_depth_usd = walked_depth_usd;
            seen_pools.push((info, pool));
        }
        calls += tapes.len();
        let (positions, paths): (Vec<_>, _) = tapes.into_iter().unzip();
        for (i, document) in positions
            .into_iter()
            .zip(source.get_many(paths, &[]).await?)
        {
            seen_pools[i].1.tape = cg::trades(&document, &coin.mint)?;
        }
        let depth_pools: Vec<_> = seen_pools.iter().map(|(_, pool)| pool.clone()).collect();
        let sellable = sellable_value(&depth_pools, rule.impact_bps);
        let alternatives = Measure::ALL
            .into_iter()
            .map(|how| Alternative {
                measure: how.name(),
                sellable_usd: sellable_value_with(&depth_pools, rule.impact_bps, how).usd,
            })
            .collect();
        // Prices of the counted pools, deepest first.
        let prices: Vec<f64> = sellable
            .pools
            .iter()
            .filter_map(|counted| {
                let (info, _) = seen_pools
                    .iter()
                    .find(|(info, _)| info.address == counted.address)?;
                cg::pool_price(info, &coin.mint)
            })
            .collect();
        let spread = crate::reporter::dispersion_bps(&prices);
        let feed = token.and_then(|t| cg::positive(t.price_usd));
        let was_member = members.contains(&coin.mint);
        // The cross-check, on two prices of this pass: a feed price its
        // own deepest pool does not bear out is not one to start an index
        // on. (It was once made at every post, against this pass's pool
        // price for ten minutes after: a live price against an old one,
        // which halted indices over ordinary moves.)
        let disagrees = match (feed, prices.first()) {
            (Some(feed), Some(pool)) if !crate::reporter::cross_checked(feed, *pool) => {
                disagreements.push(Disagreement {
                    mint: coin.mint.clone(),
                    symbol: coin.symbol.clone(),
                    feed_usd: feed,
                    pool_usd: *pool,
                    bps: ((feed / pool - 1.0).abs() * 10_000.0).round() as u32,
                    held: was_member,
                });
                true
            }
            _ => false,
        };
        rows.push(TokenRow {
            pool_price_usd: prices.first().copied(),
            price_spread_bps: spread,
            mint: coin.mint.clone(),
            symbol: coin.symbol.clone(),
            name: coin.name.clone(),
            price_usd: feed,
            decimals: token.and_then(|t| t.decimals),
            market_cap_usd: coin.market_cap_usd,
            fdv_as_cap: coin.fdv_as_cap,
            sellable_usd: sellable.usd,
            alternatives,
            pools: seen_pools
                .iter()
                .map(|(info, pool)| pool_row(info, &coin.mint, &sellable, &pool.tape))
                .collect(),
        });
        candidates.push(Candidate {
            mint: coin.mint.clone(),
            symbol: coin.symbol.clone(),
            sellable_usd: sellable.usd,
            market_cap_usd: coin.market_cap_usd,
            fdv_usd: coin.fdv_usd,
            was_member,
            // A constituent the index already holds is kept through a
            // disagreement: it is on chain and is posted from the feed
            // whatever this pass says, and dropping it could leave the
            // index under its minimum over one reading.
            priceable: crate::reporter::priceable(feed, spread) && (was_member || !disagrees),
        });
    }

    let selection = select(rule, &candidates);
    // Only the disagreements that decided something: a constituent kept,
    // or a token that passed every other filter and was left out.
    disagreements.retain(|d| {
        d.held
            || selection
                .dropped
                .iter()
                .any(|dropped| dropped.mint == d.mint && dropped.reason == Reason::Unpriceable)
    });
    notes.extend(disagreements.iter().map(Disagreement::note));
    Ok(Snapshot {
        rule: rule.clone(),
        impact_bps: rule.impact_bps,
        as_of: now_s,
        selection,
        price_disagreements: disagreements,
        tokens: rows,
        notes,
        calls,
        attribution: cg::ATTRIBUTION,
    })
}

/// A table for a terminal.
pub fn render(snapshot: &Snapshot) -> String {
    use std::fmt::Write;
    let s = &snapshot.selection;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} constituents, {}. Sellable at {:.1}% impact ${:.0} of ${:.0} market cap ({:.4}%). Active share against cap weights {:.1}%.",
        s.constituents.len(),
        if s.active { "active" } else { "SUSPENDED (below the rule's minimum)" },
        f64::from(snapshot.impact_bps) / 100.0,
        s.sellable_usd,
        s.market_cap_usd,
        s.sellable_share.unwrap_or(0.0) * 100.0,
        s.active_share * 100.0,
    );
    let _ = writeln!(
        out,
        "{:<10} {:>14} {:>16} {:>10} {:>9} {:>9}",
        "token", "sellable $", "market cap $", "exit %", "w sell %", "w cap %"
    );
    let mut by_weight: Vec<_> = s.constituents.iter().collect();
    by_weight.sort_by(|a, b| b.w_sell_bps.cmp(&a.w_sell_bps).then(a.mint.cmp(&b.mint)));
    for c in by_weight {
        let _ = writeln!(
            out,
            "{:<10} {:>14.0} {:>16.0} {:>10.4} {:>9.2} {:>9.2}",
            c.symbol,
            c.sellable_usd,
            c.market_cap_usd,
            c.exit_ratio * 100.0,
            f64::from(c.w_sell_bps) / 100.0,
            f64::from(c.w_cap_bps) / 100.0
        );
    }
    for d in &s.dropped {
        let _ = writeln!(
            out,
            "left out  {:<10} sellable ${:.0}: {:?}",
            d.symbol, d.sellable_usd, d.reason
        );
    }
    for note in &snapshot.notes {
        let _ = writeln!(out, "note: {note}");
    }
    let _ = writeln!(
        out,
        "{} CoinGecko calls. {}.",
        snapshot.calls, snapshot.attribution
    );
    out
}

/// How much of a pass the method could see: the statistics the live
/// audit reports for each sector.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Coverage {
    pub tokens: usize,
    /// Tokens with at least one counted pool.
    pub tokens_counted: usize,
    pub constituents: usize,
    /// Every pool looked at (each token's largest by reserve).
    pub pools: usize,
    /// Pools that passed quote token, age, depth and volume.
    pub eligible: usize,
    /// Eligible constant-product pools: valued by their quote side.
    pub composition: usize,
    /// Concentrated pools among a token's five deepest eligible ones,
    /// which must be walked on chain or measured from their trades...
    pub concentrated: usize,
    /// ...those walked on chain...
    pub walked: usize,
    /// ...and those whose trades did measure a depth (taken, or bounded).
    pub measured: usize,
    pub bounded: usize,
    /// Pools whose trades were read, constant-product ones included when
    /// the pass fetched the control group...
    pub tapes: usize,
    /// ...and those the regression could read a depth from.
    pub readable: usize,
    pub sellable_share: Option<f64>,
    pub active_share: f64,
}

impl Coverage {
    /// Share of the concentrated pools that must be valued that got a
    /// depth, walked on chain or measured from their trades.
    pub fn measured_share(&self) -> Option<f64> {
        (self.concentrated > 0)
            .then(|| (self.walked + self.measured) as f64 / self.concentrated as f64)
    }
}

pub fn coverage(snapshot: &Snapshot) -> Coverage {
    let mut out = Coverage {
        tokens: snapshot.tokens.len(),
        tokens_counted: snapshot
            .tokens
            .iter()
            .filter(|t| t.sellable_usd > 0.0)
            .count(),
        constituents: snapshot.selection.constituents.len(),
        sellable_share: snapshot.selection.sellable_share,
        active_share: snapshot.selection.active_share,
        ..Coverage::default()
    };
    for pool in snapshot.tokens.iter().flat_map(|t| &t.pools) {
        out.pools += 1;
        let method = pool.method.as_str();
        match method {
            "walked" => out.walked += 1,
            "measured" => out.measured += 1,
            "bounded" => {
                out.measured += 1;
                out.bounded += 1
            }
            "composition" => out.composition += 1,
            _ => {}
        }
        if matches!(method, "walked" | "measured" | "bounded") || method == UNMEASURED {
            out.concentrated += 1;
        }
        if !method.starts_with("not counted")
            || method == UNMEASURED
            || method.ends_with("five deepest")
        {
            out.eligible += 1;
        }
        if pool.trades > 0 {
            out.tapes += 1;
            if regression(pool).is_some() {
                out.readable += 1;
            }
        }
    }
    out
}

/// What the regression read from a pool's tape.
fn regression(pool: &PoolRow) -> Option<f64> {
    pool.measures
        .iter()
        .find(|reading| reading.measure == Measure::Regression.name())
        .and_then(|reading| reading.depth_usd)
}

/// One token's estimate next to an aggregator.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditRow {
    pub mint: String,
    pub symbol: String,
    pub sellable_usd: f64,
    /// `None`: no quote near the estimate's impact, or nothing to compare.
    pub quoted_usd: Option<f64>,
    pub ratio: Option<f64>,
    pub within: bool,
    /// The aggregator's venues, where known.
    pub venues: Vec<String>,
    /// The aggregator over the estimate with concentrated pools read by
    /// each measure.
    pub alternatives: Vec<(&'static str, Option<f64>)>,
}

/// One token of `snapshot` against `quotes` for it.
pub fn audit_row(
    snapshot: &Snapshot,
    token: &TokenRow,
    quotes: &[Quote],
    venues: Vec<String>,
) -> AuditRow {
    let result = indexmath::depth::audit(token.sellable_usd, snapshot.impact_bps, quotes);
    AuditRow {
        mint: token.mint.clone(),
        symbol: token.symbol.clone(),
        sellable_usd: token.sellable_usd,
        quoted_usd: result.map(|a| a.quoted_usd),
        ratio: result.map(|a| a.ratio),
        within: result.is_some_and(|a| a.within),
        venues,
        alternatives: token
            .alternatives
            .iter()
            .map(|alt| {
                let ratio = result
                    .filter(|_| alt.sellable_usd > 0.0)
                    .map(|a| a.quoted_usd / alt.sellable_usd);
                (alt.measure, ratio)
            })
            .collect(),
    }
}

/// Compares every token of `snapshot` that `quotes` covers with the
/// aggregator. `quotes` maps a mint to quotes in Jupiter's shape for
/// selling it into USDC at a few sizes (`outAmount` in USDC atoms), with
/// `priceImpactPct` as the execution impact.
pub fn audit(snapshot: &Snapshot, quotes: &Value) -> Vec<AuditRow> {
    const USD_PER_USDC_ATOM: f64 = 1e-6;
    snapshot
        .tokens
        .iter()
        .filter_map(|token| {
            let parsed: Vec<_> = quotes[&token.mint]
                .as_array()?
                .iter()
                .filter_map(|quote| cg::parse_jupiter_quote(quote, USD_PER_USDC_ATOM))
                .collect();
            Some(audit_row(snapshot, token, &parsed, vec![]))
        })
        .collect()
}

/// Per DEX: pools looked at, pools whose trades were read, and for each
/// way of reading them the median of the depth read over the quote side.
/// A constant-product pool's quote side is its depth, so on those the
/// ratio shows how right each reading is.
pub fn by_dex(snapshot: &Snapshot) -> Vec<DexRow> {
    let mut dexes: Vec<DexRow> = vec![];
    for pool in snapshot.tokens.iter().flat_map(|t| &t.pools) {
        let at = match dexes.iter().position(|row| row.dex == pool.dex) {
            Some(at) => at,
            None => {
                dexes.push(DexRow {
                    dex: pool.dex.clone(),
                    constant_product: crate::cg::is_constant_product(&pool.dex),
                    ..DexRow::default()
                });
                dexes.len() - 1
            }
        };
        let row = &mut dexes[at];
        row.pools += 1;
        if pool.trades > 0 {
            row.tapes += 1;
        }
        if pool.seasoned_usd > 0.0 {
            for reading in &pool.measures {
                if let Some(depth) = reading.depth_usd {
                    row.ratios
                        .push((reading.measure, depth / pool.seasoned_usd));
                }
            }
            if pool.method == "walked" {
                row.ratios
                    .push((Measure::Chain.name(), pool.depth_usd / pool.seasoned_usd));
            }
        }
    }
    dexes.sort_by(|a, b| b.pools.cmp(&a.pools).then(a.dex.cmp(&b.dex)));
    dexes
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DexRow {
    pub dex: String,
    pub constant_product: bool,
    pub pools: usize,
    pub tapes: usize,
    /// `(measure, depth read / quote side)`, one per pool and measure.
    pub ratios: Vec<(&'static str, f64)>,
}

impl DexRow {
    /// The median ratio of `measure`, with how many pools it read.
    pub fn median(&self, measure: Measure) -> Option<(f64, usize)> {
        let mut ratios: Vec<f64> = self
            .ratios
            .iter()
            .filter(|(name, _)| *name == measure.name())
            .map(|(_, ratio)| *ratio)
            .collect();
        ratios.sort_by(f64::total_cmp);
        let mid = ratios.len() / 2;
        match ratios.len() {
            0 => None,
            n if n % 2 == 1 => Some((ratios[mid], n)),
            n => Some(((ratios[mid - 1] + ratios[mid]) / 2.0, n)),
        }
    }
}

pub fn render_coverage(snapshot: &Snapshot) -> String {
    use std::fmt::Write;
    let c = coverage(snapshot);
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{} tokens, {} with a counted pool, {} constituents. {} pools looked at, {} eligible: {} constant product (quote side), {} concentrated to value, {} walked on chain and {} measured from trades ({}; {} bounded).",
        c.tokens,
        c.tokens_counted,
        c.constituents,
        c.pools,
        c.eligible,
        c.composition,
        c.concentrated,
        c.walked,
        c.measured,
        c.measured_share()
            .map_or("-".into(), |share| format!("{:.0}%", share * 100.0)),
        c.bounded
    );
    let _ = writeln!(
        out,
        "Tapes read {}, the regression read a depth from {}. Active share {:.1}%; sellable share {}.",
        c.tapes,
        c.readable,
        c.active_share * 100.0,
        c.sellable_share.map_or("-".into(), |s| format!("{:.4}%", s * 100.0))
    );
    for row in by_dex(snapshot) {
        let readings: Vec<String> = [
            Measure::Median,
            Measure::Pairs,
            Measure::Regression,
            Measure::Chain,
        ]
        .into_iter()
        .filter_map(|how| {
            let (median, n) = row.median(how)?;
            Some(format!("{} {median:.2} ({n})", how.name()))
        })
        .collect();
        let _ = writeln!(
            out,
            "  {:<22} {:>3} pools, {:>3} tapes{}{}",
            row.dex,
            row.pools,
            row.tapes,
            if row.constant_product {
                " [constant product]"
            } else {
                ""
            },
            if readings.is_empty() {
                String::new()
            } else {
                format!("; read / quote side: {}", readings.join(", "))
            }
        );
    }
    out
}

/// Every token's pools: how each was valued, for reading a live pass.
pub fn render_pools(snapshot: &Snapshot) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for token in &snapshot.tokens {
        let _ = writeln!(
            out,
            "  {:<10} sellable {:>12.0}",
            token.symbol, token.sellable_usd
        );
        for pool in &token.pools {
            let readings: Vec<String> = pool
                .measures
                .iter()
                .map(|r| {
                    format!(
                        "{} {}",
                        r.measure,
                        r.depth_usd.map_or("-".into(), |d| format!("{d:.0}"))
                    )
                })
                .collect();
            let _ = writeln!(
                out,
                "      {:<16} {:<44} trades {:>3}  quote side {:>11.0}  used {:>11.0}  {}",
                pool.dex,
                pool.method,
                pool.trades,
                pool.seasoned_usd,
                pool.depth_usd,
                readings.join(", ")
            );
        }
    }
    out
}

pub fn render_audit(rows: &[AuditRow]) -> String {
    use std::fmt::Write;
    let mut out = format!(
        "{:<10} {:>14} {:>14} {:>8}\n",
        "token", "estimate $", "aggregator $", "ratio"
    );
    for row in rows {
        let _ = match (row.quoted_usd, row.ratio) {
            (Some(quoted), Some(ratio)) => writeln!(
                out,
                "{:<10} {:>14.0} {:>14.0} {:>8.2} {}{}",
                row.symbol,
                row.sellable_usd,
                quoted,
                ratio,
                if row.within { "ok" } else { "OUTSIDE 2x" },
                if row.venues.is_empty() {
                    String::new()
                } else {
                    format!("  via {}", row.venues.join(", "))
                }
            )
            .and_then(|_| {
                let other: Vec<String> = row
                    .alternatives
                    .iter()
                    .map(|(measure, ratio)| {
                        format!(
                            "{measure} {}",
                            ratio.map_or("-".into(), |r| format!("{r:.2}"))
                        )
                    })
                    .collect();
                if other.is_empty() {
                    Ok(())
                } else {
                    writeln!(out, "{:<10} ratio by measure: {}", "", other.join(", "))
                }
            }),
            _ => writeln!(
                out,
                "{:<10} {:>14.0} {:>14} {:>8} NOT COMPARABLE",
                row.symbol, row.sellable_usd, "-", "-"
            ),
        };
    }
    let passed = rows.iter().filter(|row| row.within).count();
    let _ = writeln!(
        out,
        "{passed} of {} within 2x of the aggregator.",
        rows.len()
    );
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::path::PathBuf;

    /// CCC's one pool, and DDD's, in the sample sector.
    pub const CCC_POOL: &str = "solana_8Zv72jA9EQGNd91qrTXub3SSLnZYS7tqaheVXa26gK8B";
    const DDD_POOL: &str = "solana_8qbHbw2BbbTHBW1sbeqakYXVKRQM8Ne7pLK7m6CVfeR1";

    /// The sample sector with the base-token price of some pools changed:
    /// a copy named `name` in the repository's own (ignored) target/.
    pub fn fixtures_with_pool_prices(name: &str, prices: &[(&str, &str)]) -> PathBuf {
        let from = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures"));
        let dir = PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/test-fixtures"
        ))
        .join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for entry in std::fs::read_dir(&from).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
        }
        let pools = std::fs::read_to_string(from.join("pools-multi.sample.json")).unwrap();
        let mut pools: serde_json::Value = serde_json::from_str(&pools).unwrap();
        for pool in pools["data"].as_array_mut().unwrap() {
            if let Some((_, price)) = prices.iter().find(|(id, _)| pool["id"] == *id) {
                pool["attributes"]["base_token_price_usd"] = (*price).into();
            }
        }
        std::fs::write(dir.join("pools-multi.sample.json"), pools.to_string()).unwrap();
        dir
    }

    pub const NOW: u64 = 1_796_817_600; // 2026-12-09 12:00 UTC
    const RULE: &str = r#"{"v":1,"universe":{"categories":["artificial-intelligence"]},"filter":{"sellable_min":5000,"pool_age_h_min":72},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}"#;

    fn fixtures() -> Source {
        Source::Dir(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures"
        )))
    }

    async fn snapshot(rule: &str) -> Snapshot {
        build(&fixtures(), &Rule::parse(rule).unwrap(), &[], NOW)
            .await
            .unwrap()
    }

    fn token<'a>(snapshot: &'a Snapshot, symbol: &str) -> &'a TokenRow {
        snapshot
            .tokens
            .iter()
            .find(|t| t.symbol == symbol)
            .unwrap_or_else(|| panic!("no {symbol}"))
    }

    fn close(a: f64, b: f64, tolerance: f64) -> bool {
        (a - b).abs() <= tolerance * b.abs()
    }

    #[tokio::test]
    async fn a_concentrated_pool_on_chain_is_walked_not_measured() {
        use crate::onchain::{
            array_address, decode_pool,
            tests::{whirlpool, whirlpool_ticks, Q64},
            Account,
        };
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
        use feed_kit::solana::{b58, pubkey};
        use indexmath::depth::USDC;

        // The sample sector, with AAA's Orca pool on chain: a copy in the
        // repository's own (ignored) target/, plus the pool and one tick
        // array in their real layouts with invented values.
        const POOL: &str = "86V32cu56KBneWGHoNFUYv36dg68ig66fqyu7uhuSysE";
        const AAA: &str = "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi";
        let from = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures"));
        let dir = PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/test-fixtures/walked"
        ));
        std::fs::create_dir_all(&dir).unwrap();
        for entry in std::fs::read_dir(&from).unwrap() {
            let path = entry.unwrap().path();
            std::fs::copy(&path, dir.join(path.file_name().unwrap())).unwrap();
        }
        let write = |address: &str, account: &Account| {
            let json = serde_json::json!({"owner": b58(&account.owner), "data": B64.encode(&account.data)});
            std::fs::write(
                dir.join(format!("account.{address}.json")),
                json.to_string(),
            )
            .unwrap();
        };
        // AAA at $0.82 in USDC, both of 6 decimals: tick -1985. L sqrt(P)
        // is $2.4M of USDC; at tick -2080 half of the liquidity ends.
        let liquidity: u128 = 2_650_356_000_000;
        let pool = whirlpool(
            4,
            liquidity,
            (0.82f64.sqrt() * Q64) as u128,
            -1_985,
            AAA,
            USDC,
        );
        write(POOL, &pool);
        let array = array_address(&pubkey(POOL).unwrap(), &decode_pool(&pool).unwrap(), -2_112);
        let half = i128::try_from(liquidity / 2).unwrap();
        write(&b58(&array), &whirlpool_ticks(POOL, -2_112, &[(8, half)]));

        let rule = Rule::parse(RULE).unwrap();
        let walked = build(&Source::Dir(dir.clone()), &rule, &[], NOW)
            .await
            .unwrap();
        let aaa = token(&walked, "AAA");
        let row = aaa.pools.iter().find(|p| p.address == POOL).unwrap();
        assert_eq!((row.method.as_str(), row.trades), ("walked", 0));
        // By hand, in USDC atoms:
        //   sqrt(P) = sqrt(0.82)             = 0.90553851381
        //   sqrt(P) at tick -2080             = 1.0001^-1040 = 0.90122998349
        //   after a 2% fall: sqrt(0.82 x 0.98) = 0.89643739324
        //   2,650,356,000,000 x (0.90553851381 - 0.90122998349) = 11,419,139,188
        //   1,325,178,000,000 x (0.90122998349 - 0.89643739324) =  6,351,035,165
        //   $17,770.17 in all, where a $2.4M constant-product pool pays $24,121.
        assert!(
            close(row.sellable_usd, 17_770.174_352_875, 1e-9),
            "{}",
            row.sellable_usd
        );
        let fraction = indexmath::depth::impact_fraction(200);
        assert!(close(row.depth_usd, row.sellable_usd / fraction, 1e-12));
        assert_eq!(row.measured_usd, None);
        // Its tape is not fetched: one CoinGecko call fewer than the
        // sample's 4 + 9 + 4.
        assert_eq!(walked.calls, 4 + 9 + 3);
        assert!(walked.notes.is_empty());
        let c = coverage(&walked);
        assert_eq!((c.concentrated, c.walked, c.measured), (4, 1, 2));
        let orca = by_dex(&walked)
            .into_iter()
            .find(|row| row.dex == "orca")
            .unwrap();
        let (ratio, n) = orca.median(Measure::Chain).unwrap();
        assert!(n == 1 && close(ratio, row.depth_usd / 300_000.0, 1e-12));
        assert!(render_coverage(&walked).contains("1 walked on chain and 2 measured from trades"));
        // AAA's other pool, and every other token, are as they were.
        let plain = snapshot(RULE).await;
        let other = &token(&plain, "AAA").pools[0];
        assert_eq!(
            (aaa.pools[0].method.as_str(), aaa.pools[0].sellable_usd),
            (other.method.as_str(), other.sellable_usd)
        );
        for (a, b) in walked.tokens.iter().zip(&plain.tokens) {
            if a.symbol != "AAA" {
                assert_eq!(a.sellable_usd, b.sellable_usd, "{}", a.symbol);
            }
        }

        // With the control group its tape is read as well, to show what
        // the regression would have said; the walk is still what counts.
        let control = build_with(
            &Source::Dir(dir),
            &rule,
            &[],
            NOW,
            UNIVERSE_MAX,
            Extra {
                control_tapes: true,
            },
        )
        .await
        .unwrap();
        let aaa_ = token(&control, "AAA");
        let row_ = aaa_.pools.iter().find(|p| p.address == POOL).unwrap();
        assert_eq!(row_.method, "walked");
        assert!(row_.trades > 0 && !row_.measures.is_empty());
        let alternative = |name: &str| {
            aaa_.alternatives
                .iter()
                .find(|a| a.measure == name)
                .unwrap()
                .sellable_usd
        };
        assert_eq!(alternative("chain"), aaa_.sellable_usd);
        assert_eq!(aaa_.sellable_usd, aaa.sellable_usd);
        assert!(close(
            alternative("regression"),
            token(&plain, "AAA").sellable_usd,
            1e-12
        ));
    }

    #[tokio::test]
    async fn a_token_whose_pools_disagree_is_left_out() {
        use crate::reporter::{decide_post, Reading};
        use depthmark::state::TokenSlot;
        // The sample sector, with one of AAA's two pools priced 3.7% above
        // the other.
        let pool = "solana_86V32cu56KBneWGHoNFUYv36dg68ig66fqyu7uhuSysE";
        let dir = fixtures_with_pool_prices("pools-disagree", &[(pool, "0.85")]);

        let snapshot = build(&Source::Dir(dir), &Rule::parse(RULE).unwrap(), &[], NOW)
            .await
            .unwrap();
        let aaa = token(&snapshot, "AAA");
        let spread = aaa.price_spread_bps.unwrap();
        assert!(spread > 200, "{spread}");
        // The reporter never posts a reading that uncertain...
        let reading = Reading {
            price_usd: aaa.price_usd.unwrap(),
            as_of: NOW,
            conf_bps: spread,
        };
        let empty = TokenSlot {
            mint: [1; 32],
            ..TokenSlot::default()
        };
        assert_eq!(decide_post(0, &empty, &reading, NOW as i64), None);
        // ...so the deepest token of the sector is not chosen.
        let s = &snapshot.selection;
        assert!(s.active);
        assert!(s.constituents.iter().all(|c| c.symbol != "AAA"));
        assert!(s
            .dropped
            .iter()
            .any(|d| d.symbol == "AAA" && d.reason == Reason::Unpriceable));
    }

    /// Devnet, 14 Dec 2026: a token entered an index with its feed 2.7%
    /// under its deepest pool, and the reporter then withheld its price
    /// for ten minutes. The check belongs to the measurement.
    #[tokio::test]
    async fn a_token_whose_feed_and_deepest_pool_disagree_is_left_out_and_noted() {
        // CCC's only pool prices it 3% above the feed's 0.0421; DDD's is
        // further off still, and DDD is left out for its depth anyway.
        let prices = [(CCC_POOL, "0.0434"), (DDD_POOL, "0.009")];
        let dir = fixtures_with_pool_prices("feed-disagrees", &prices);
        let rule = Rule::parse(RULE).unwrap();
        let chosen = |snapshot: &Snapshot| -> Vec<String> {
            let chosen = &snapshot.selection.constituents;
            chosen.iter().map(|c| c.symbol.clone()).collect()
        };
        // As the samples are, CCC is in the index and nothing is noted.
        let plain = snapshot(RULE).await;
        assert!(chosen(&plain).contains(&"CCC".to_string()));
        assert!(plain.price_disagreements.is_empty() && plain.notes.is_empty());

        let snapshot = build(&Source::Dir(dir.clone()), &rule, &[], NOW)
            .await
            .unwrap();
        let ccc = token(&snapshot, "CCC");
        // One pool: no spread, and a price the reporter would post.
        assert_eq!(
            (ccc.price_usd, ccc.pool_price_usd, ccc.price_spread_bps),
            (Some(0.0421), Some(0.0434), Some(0))
        );
        assert!(crate::reporter::priceable(
            ccc.price_usd,
            ccc.price_spread_bps
        ));
        // It is not selected all the same...
        assert!(snapshot.selection.active);
        assert!(!chosen(&snapshot).contains(&"CCC".to_string()));
        assert_eq!(chosen(&snapshot).len(), chosen(&plain).len() - 1);
        let dropped = &snapshot.selection.dropped;
        assert!(dropped
            .iter()
            .any(|d| d.symbol == "CCC" && d.reason == Reason::Unpriceable));
        // ...and the snapshot says why, with both prices. DDD's
        // disagreement decided nothing and is not listed.
        let ddd = token(&snapshot, "DDD");
        assert_eq!(
            (ddd.price_usd, ddd.pool_price_usd),
            (Some(0.0077), Some(0.009))
        );
        assert!(dropped
            .iter()
            .any(|d| d.symbol == "DDD" && d.reason == Reason::BelowSellableMin));
        let found = Disagreement {
            mint: ccc.mint.clone(),
            symbol: "CCC".into(),
            feed_usd: 0.0421,
            pool_usd: 0.0434,
            bps: 300,
            held: false,
        };
        assert_eq!(snapshot.price_disagreements, [found.clone()]);
        assert_eq!(snapshot.notes, [found.note()]);
        assert_eq!(
            found.note(),
            format!(
                "CCC ({}): feed and pool prices disagree by 3.0% (feed $0.0421, deepest pool $0.0434): not selected",
                ccc.mint
            )
        );
        let json = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            json["priceDisagreements"][0],
            serde_json::json!({"mint": ccc.mint, "symbol": "CCC", "feedUsd": 0.0421, "poolUsd": 0.0434, "bps": 300, "held": false})
        );

        // A constituent the index already holds is kept, and noted as held.
        let members = [ccc.mint.clone()];
        let held = build(&Source::Dir(dir), &rule, &members, NOW)
            .await
            .unwrap();
        assert_eq!(chosen(&held), chosen(&plain));
        let kept = Disagreement {
            held: true,
            ..found
        };
        assert_eq!(held.price_disagreements, [kept.clone()]);
        assert!(kept
            .note()
            .ends_with("it is in the index's weights and stays priced from the feed"));
        assert_eq!(held.notes, [kept.note()]);
    }

    #[tokio::test]
    async fn the_sample_sector_becomes_an_index() {
        let snapshot = snapshot(RULE).await;
        // Nine coins of the sector are on Solana; the tenth is not.
        assert_eq!(snapshot.tokens.len(), 9);
        let s = &snapshot.selection;
        assert!(s.active);
        let mut chosen: Vec<&str> = s.constituents.iter().map(|c| c.symbol.as_str()).collect();
        chosen.sort();
        assert_eq!(chosen, ["AAA", "BBB", "CCC", "EEE", "FFF", "HHH", "III"]);
        assert_eq!(
            s.constituents
                .iter()
                .map(|c| u32::from(c.w_sell_bps))
                .sum::<u32>(),
            10_000
        );
        assert_eq!(
            s.constituents
                .iter()
                .map(|c| u32::from(c.w_cap_bps))
                .sum::<u32>(),
            10_000
        );
        assert!(s.constituents.windows(2).all(|pair| {
            feed_kit::solana::pubkey(&pair[0].mint).unwrap()
                < feed_kit::solana::pubkey(&pair[1].mint).unwrap()
        }));

        // The two left out are the two the composition formula got wrong.
        let mut dropped: Vec<(&str, Reason)> = s
            .dropped
            .iter()
            .map(|d| (d.symbol.as_str(), d.reason))
            .collect();
        dropped.sort();
        assert_eq!(
            dropped,
            [
                ("DDD", Reason::BelowSellableMin),
                ("GGG", Reason::BelowSellableMin)
            ]
        );
        assert_eq!(
            snapshot.attribution,
            "Data by CoinGecko API. On-chain data provided by GeckoTerminal."
        );
        assert!(snapshot.notes.is_empty());
        // coins/list, coins/markets, tokens/multi, each token's pools (9),
        // pools/multi, and the trades of the four concentrated pools that
        // could count. Constant-product pools need no trades.
        assert_eq!(snapshot.calls, 4 + 9 + 4);
    }

    #[tokio::test]
    async fn each_pool_is_valued_by_the_method_that_fits_it() {
        let snapshot = snapshot(RULE).await;
        let fraction = indexmath::depth::impact_fraction(200);

        // AAA: a constant-product pool of $2M, valued by its quote side
        // without its trades, and a concentrated pool with $300k on its
        // quote side that trades like $2.4M.
        let aaa = token(&snapshot, "AAA");
        let plain = &aaa.pools[0];
        assert_eq!(
            (plain.dex.as_str(), plain.method.as_str(), plain.trades),
            ("raydium", "composition", 0)
        );
        assert_eq!(plain.depth_usd, 2_000_000.0);
        assert!(plain.measures.is_empty());
        let deep = &aaa.pools[1];
        assert_eq!(
            (deep.dex.as_str(), deep.method.as_str()),
            ("orca", "measured")
        );
        assert!(
            close(deep.depth_usd, 2_400_000.0, 0.15),
            "{}",
            deep.depth_usd
        );
        assert!(
            deep.depth_usd > 6.0 * deep.seasoned_usd,
            "composition alone would be 8 times low"
        );
        // Every way of reading its tape is shown; round 1's median reads
        // the fee bounce as movement.
        let reading = |name: &str| {
            deep.measures
                .iter()
                .find(|r| r.measure == name)
                .and_then(|r| r.depth_usd)
        };
        assert_eq!(reading("regression"), Some(deep.depth_usd));
        let median = reading("median").unwrap();
        assert!(median < 0.8 * 2_400_000.0, "{median}");
        // Its tape never has two sells in a row: pairs read nothing.
        assert_eq!(reading("pairs"), None);
        assert!(close(
            aaa.sellable_usd,
            (plain.depth_usd + deep.depth_usd) * fraction,
            1e-9
        ));

        // CCC: a constant-product pool nobody sold into lately: composition.
        let ccc = token(&snapshot, "CCC");
        assert_eq!(ccc.pools[0].method, "composition");
        assert!(close(ccc.sellable_usd, 900_000.0 * fraction, 1e-9));

        // DDD: a bin pool with $500k by composition that pays like $6k.
        let ddd = token(&snapshot, "DDD");
        assert_eq!(ddd.pools[0].method, "measured");
        assert!(
            close(ddd.pools[0].depth_usd, 6_000.0, 0.15),
            "{}",
            ddd.pools[0].depth_usd
        );
        assert!(ddd.sellable_usd < 100.0, "{}", ddd.sellable_usd);

        // Its pools agree on the price, which the reporter posts as a
        // tight confidence; a token with no counted pool has neither.
        assert_eq!(
            (aaa.pool_price_usd, aaa.price_spread_bps),
            (Some(0.82), Some(0))
        );

        // GGG: a concentrated pool with nine trades cannot be measured.
        let ggg = token(&snapshot, "GGG");
        assert_eq!(ggg.pools[0].method, UNMEASURED);
        assert_eq!(ggg.pools[0].trades, 9);
        assert_eq!(ggg.sellable_usd, 0.0);
        assert_eq!((ggg.pool_price_usd, ggg.price_spread_bps), (None, None));

        // FFF: its second pool is ten hours old, and it has no market cap,
        // so its FDV stands in.
        let fff = token(&snapshot, "FFF");
        assert_eq!(fff.pools[1].method, "not counted: too young");
        assert!(fff.fdv_as_cap);
        assert_eq!(fff.market_cap_usd, Some(30e6));
    }

    #[tokio::test]
    async fn the_gap_between_worth_and_sellable_is_the_headline() {
        let snapshot = snapshot(RULE).await;
        let s = &snapshot.selection;
        // About $95k sellable against $874M of market cap: 0.011%.
        assert!(close(s.market_cap_usd, 874e6, 1e-9));
        assert!(
            (80_000.0..110_000.0).contains(&s.sellable_usd),
            "{}",
            s.sellable_usd
        );
        assert!(s.sellable_share.unwrap() < 0.000_15);
        // The weights differ from the cap-weighted twin by about a fifth.
        assert!((0.15..0.30).contains(&s.active_share), "{}", s.active_share);
        let weight = |symbol: &str| {
            s.constituents
                .iter()
                .find(|c| c.symbol == symbol)
                .map(|c| (c.w_sell_bps, c.w_cap_bps))
                .unwrap()
        };
        // AAA sits on the cap both ways; HHH is small but easy to exit.
        assert_eq!(weight("AAA"), (2_500, 2_500));
        let (sell, cap) = weight("HHH");
        assert!(sell > 4 * cap, "{sell} against {cap}");

        let text = render(&snapshot);
        assert!(text.contains("7 constituents, active"), "{text}");
        assert!(text.contains("left out  DDD"), "{text}");
        assert!(
            text.contains("Data by CoinGecko API. On-chain data provided by GeckoTerminal."),
            "{text}"
        );
    }

    #[tokio::test]
    async fn the_audit_compares_each_token_with_the_aggregator() {
        let snapshot = snapshot(RULE).await;
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures/jupiter-quotes.sample.json"
        );
        let quotes: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let rows = audit(&snapshot, &quotes);
        // GGG has no quotes in the sample (nothing countable to sell into).
        assert_eq!(rows.len(), 8);
        for row in &rows {
            // The measured estimate carries a few percent of reference
            // error; all are far inside 2 times.
            let ratio = row
                .ratio
                .unwrap_or_else(|| panic!("{}: not comparable", row.symbol));
            assert!((0.85..=1.05).contains(&ratio), "{}: {ratio}", row.symbol);
            assert!(row.within);
        }
        let text = render_audit(&rows);
        assert!(text.contains("8 of 8 within 2x"), "{text}");

        // The first version of the method, composition times the formula,
        // fails the same audit on the pools it does not fit.
        let fraction = indexmath::depth::impact_fraction(200);
        let by_composition = |symbol: &str, quote_usd: f64| {
            let mint = &token(&snapshot, symbol).mint;
            let parsed: Vec<_> = quotes[mint]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|q| cg::parse_jupiter_quote(q, 1e-6))
                .collect();
            indexmath::depth::audit(quote_usd * fraction, 200, &parsed).unwrap()
        };
        let bbb = by_composition("BBB", 150_000.0);
        assert!(!bbb.within && close(bbb.ratio, 8.0, 1e-6), "{bbb:?}");
        let ddd = by_composition("DDD", 500_000.0);
        assert!(!ddd.within && close(ddd.ratio, 0.012, 1e-6), "{ddd:?}");
        // On a constant-product pool it passes.
        assert!(by_composition("CCC", 900_000.0).within);

        // A token nobody quoted is not in the audit; an estimate with no
        // quote near its impact is shown as not comparable.
        assert!(audit(&snapshot, &serde_json::json!({})).is_empty());
        let aaa = token(&snapshot, "AAA").mint.clone();
        let far = serde_json::json!({ aaa: [{"outAmount": "1000000", "priceImpactPct": "0.3"}] });
        let rows = audit(&snapshot, &far);
        assert_eq!(
            (rows.len(), rows[0].within, rows[0].ratio),
            (1, false, None)
        );
        assert!(render_audit(&rows).contains("NOT COMPARABLE"));
    }

    #[tokio::test]
    async fn coverage_counts_what_the_method_could_see() {
        let snapshot = snapshot(RULE).await;
        let c = coverage(&snapshot);
        assert_eq!((c.tokens, c.constituents), (9, 7));
        assert_eq!(c.tokens_counted, 8, "all but GGG");
        // Eleven pools; FFF's ten-hour pool is the one not eligible.
        assert_eq!((c.pools, c.eligible), (11, 10));
        // Six constant-product pools by their quote side; four concentrated
        // ones to measure, of which GGG's nine trades are too few.
        assert_eq!(
            (c.composition, c.concentrated, c.measured, c.bounded),
            (6, 4, 3, 0)
        );
        assert_eq!(c.measured_share(), Some(0.75));
        assert_eq!((c.tapes, c.readable), (4, 3));
        assert_eq!(c.active_share, snapshot.selection.active_share);
        assert_eq!(Coverage::default().measured_share(), None);

        // The raw measurement is kept next to what was used.
        let aaa = token(&snapshot, "AAA");
        assert_eq!(aaa.pools[1].measured_usd, Some(aaa.pools[1].depth_usd));
        assert_eq!(token(&snapshot, "CCC").pools[0].measured_usd, None);
        assert_eq!(aaa.decimals, Some(6));
        // What each measure would have made of the token.
        let alternative = |name: &str| {
            aaa.alternatives
                .iter()
                .find(|a| a.measure == name)
                .unwrap()
                .sellable_usd
        };
        assert_eq!(alternative("regression"), aaa.sellable_usd);
        assert!(alternative("composition") < alternative("regression") / 1.5);

        let dexes = by_dex(&snapshot);
        let orca = dexes.iter().find(|row| row.dex == "orca").unwrap();
        assert_eq!(
            (orca.pools, orca.tapes, orca.constant_product),
            (2, 2, false)
        );
        // One orca pool read (AAA's, about 8 times its quote side); GGG's
        // tape is too short for any reading.
        let (ratio, n) = orca.median(Measure::Regression).unwrap();
        assert!(n == 1 && ratio > 6.0, "{orca:?}");
        let raydium = dexes.iter().find(|row| row.dex == "raydium").unwrap();
        assert!(raydium.constant_product && raydium.tapes == 0);
        let text = render_coverage(&snapshot);
        assert!(
            text.contains("9 tokens, 8 with a counted pool, 7 constituents"),
            "{text}"
        );

        // The control group: constant-product pools read too, where the
        // quote side is the known answer.
        let control = build_with(
            &fixtures(),
            &Rule::parse(RULE).unwrap(),
            &[],
            NOW,
            UNIVERSE_MAX,
            Extra {
                control_tapes: true,
            },
        )
        .await
        .unwrap();
        let raydium = by_dex(&control)
            .into_iter()
            .find(|row| row.dex == "raydium")
            .unwrap();
        // AAA's and EEE's raydium pools have tapes; the rest traded nothing.
        assert_eq!(raydium.tapes, 2);
        let (ratio, n) = raydium.median(Measure::Regression).unwrap();
        assert!(n == 1 && close(ratio, 1.0, 0.1), "{raydium:?}");
        // The values do not change: those pools are still their quote side.
        assert_eq!(control.selection, snapshot.selection);
        assert!(control.calls > snapshot.calls);
    }

    #[tokio::test]
    async fn the_rule_decides_who_is_in() {
        // A higher floor and an exclusion leave too few: suspended.
        let strict = RULE.replace("\"sellable_min\":5000", "\"sellable_min\":8000");
        let snapshot_ = snapshot(&strict).await;
        assert!(!snapshot_.selection.active);
        assert!(render(&snapshot_).contains("SUSPENDED"));

        // Older pools only: BBB's pool is 30 days old, the rule wants 60.
        let old = RULE.replace("\"pool_age_h_min\":72", "\"pool_age_h_min\":1440");
        let snapshot_ = snapshot(&old).await;
        let bbb = token(&snapshot_, "BBB");
        assert_eq!(bbb.pools[0].method, "not counted: too young");
        assert_eq!(bbb.sellable_usd, 0.0);
        assert!(snapshot_
            .selection
            .dropped
            .iter()
            .any(|d| d.symbol == "BBB"));

        // A member stays below the entry floor, down to half of it.
        let rule = Rule::parse(&strict).unwrap();
        let fff = token(&snapshot_, "FFF").mint.clone();
        let kept = build(&fixtures(), &rule, std::slice::from_ref(&fff), NOW)
            .await
            .unwrap();
        assert!(kept.selection.constituents.iter().any(|c| c.mint == fff));

        // Parts of a rule that are not applied yet are said, not hidden.
        let noted = RULE
            .replace(
                "\"categories\":[\"artificial-intelligence\"]",
                "\"categories\":[\"artificial-intelligence\"],\"megafilter\":{\"age_h_max\":720}",
            )
            .replace(
                "\"pool_age_h_min\":72",
                "\"pool_age_h_min\":72,\"checks\":[\"no_honeypot\"]",
            );
        assert_eq!(snapshot(&noted).await.notes.len(), 2);

        // A category nobody recorded fails loudly rather than returning an
        // empty index.
        let missing = RULE.replace("artificial-intelligence", "no-such-category");
        assert!(
            build(&fixtures(), &Rule::parse(&missing).unwrap(), &[], NOW)
                .await
                .is_err()
        );
    }
}
