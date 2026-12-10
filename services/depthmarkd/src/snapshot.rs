//! One pass from a rule to an index: universe, depth, selection.
//!
//! This is the whole method end to end and what the `snapshot` command
//! prints. The service runs the same pass on a timer; the web app's
//! preview runs it for a rule nobody has published yet.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use indexmath::{
    depth::{seasoned_quote, sellable_value, Ineligible, Method, Sellable, MAX_POOLS},
    rules::Rule,
};
use serde::Serialize;
use serde_json::Value;

use crate::{
    cg::{self, Listed, PoolInfo, NETWORK},
    rebalance::{select, Candidate, Selection},
    source::Source,
};

/// `tokens/multi` and `pools/multi` take this many addresses a call.
pub const MULTI: usize = 30;
/// The largest universe one pass looks at, by market cap.
pub const UNIVERSE_MAX: usize = 60;

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PoolRow {
    pub address: String,
    pub dex: String,
    /// `measured`, `bounded` or `composition`; or why the pool is not counted.
    pub method: String,
    pub sells: usize,
    pub seasoned_usd: f64,
    pub depth_usd: f64,
    pub sellable_usd: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenRow {
    pub mint: String,
    pub symbol: String,
    pub name: String,
    pub price_usd: Option<f64>,
    pub market_cap_usd: Option<f64>,
    /// The market cap is the FDV: CoinGecko has no circulating supply.
    pub fdv_as_cap: bool,
    pub sellable_usd: f64,
    /// The token's price in its deepest counted pool, to check the price
    /// feed against.
    pub pool_price_usd: Option<f64>,
    /// How far its counted pools disagree on the price: the confidence
    /// the reporter posts with.
    pub price_spread_bps: Option<u16>,
    pub pools: Vec<PoolRow>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub rule: Rule,
    pub impact_bps: u16,
    pub as_of: u64,
    pub selection: Selection,
    /// Every token of the universe with its pools, selected or not.
    pub tokens: Vec<TokenRow>,
    /// Parts of the rule this pass did not apply.
    pub notes: Vec<String>,
    /// CoinGecko calls this pass made (or would make live).
    pub calls: usize,
    pub attribution: &'static str,
}

fn pool_row(pool: &PoolInfo, sellable: &Sellable, sells: usize) -> PoolRow {
    let counted = sellable.pools.iter().find(|p| p.address == pool.address);
    let skipped = sellable
        .skipped
        .iter()
        .find(|(address, _)| *address == pool.address);
    let method = match (counted, skipped) {
        (Some(p), _) => match p.method {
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
            Ineligible::Unmeasured => "not counted: too few sells to measure",
        },
        (None, None) => "not counted: beyond the five deepest",
    };
    PoolRow {
        address: pool.address.clone(),
        dex: pool.dex.clone(),
        method: method.to_string(),
        sells,
        seasoned_usd: counted.map_or(0.0, |p| p.seasoned_usd),
        depth_usd: counted.map_or(0.0, |p| p.depth_usd),
        sellable_usd: counted.map_or(0.0, |p| p.usd),
    }
}

async fn multi(
    source: &Source,
    kind: &str,
    addresses: &[String],
    query: &[(&str, &str)],
    calls: &mut usize,
) -> Result<Vec<Value>> {
    let mut documents = vec![];
    for chunk in addresses.chunks(MULTI) {
        let path = format!(
            "onchain/networks/{NETWORK}/{kind}/multi/{}",
            chunk.join(",")
        );
        documents.push(source.get(&path, query).await?);
        *calls += 1;
    }
    Ok(documents)
}

/// Runs `rule` against `source` at `now_s`. `members` are the mints in the
/// index's current weights, which stay down to half the entry threshold.
pub async fn build(
    source: &Source,
    rule: &Rule,
    members: &[String],
    now_s: u64,
) -> Result<Snapshot> {
    let mut calls = 0;
    let mut notes = vec![];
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
    universe.truncate(UNIVERSE_MAX);

    // 2. Each token's price and top pools.
    let mints: Vec<String> = universe.iter().map(|coin| coin.mint.clone()).collect();
    let mut tokens = HashMap::new();
    for document in multi(
        source,
        "tokens",
        &mints,
        &[("include", "top_pools")],
        &mut calls,
    )
    .await?
    {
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

    // 3. The composition of those pools.
    let mut wanted: Vec<String> = vec![];
    for mint in &mints {
        for pool in tokens
            .get(mint)
            .map_or(&[][..], |t| &t.top_pools)
            .iter()
            .take(MAX_POOLS)
        {
            if !wanted.contains(pool) {
                wanted.push(pool.clone());
            }
        }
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

    // 4. Depth, measured from each pool's sells.
    let min_age_h = f64::from(rule.filter.pool_age_h_min);
    let mut rows = vec![];
    let mut candidates = vec![];
    for coin in &universe {
        let token = tokens.get(&coin.mint);
        let mut seen_pools = vec![];
        let mut sells = HashMap::new();
        for address in token
            .map_or(&[][..], |t| &t.top_pools)
            .iter()
            .take(MAX_POOLS)
        {
            let Some(info) = pools.get(address) else {
                continue;
            };
            let Some(mut bare) = cg::depth_pool(info, &coin.mint, &[], now_s) else {
                continue;
            };
            // A rule may ask for older pools than the method's 72 hours:
            // a pool younger than that is too young for this index.
            if bare.age_hours.is_some_and(|age| age < min_age_h) {
                bare.age_hours = None;
            }
            // Trades are only fetched for a pool that could count.
            let pool = if seasoned_quote(&bare).is_ok() {
                let path = format!("onchain/networks/{NETWORK}/pools/{address}/trades");
                let trades = cg::trades(&source.get(&path, &[]).await?, &coin.mint)?;
                calls += 1;
                indexmath::depth::Pool {
                    sells: indexmath::depth::sells_from_trades(&trades),
                    ..bare
                }
            } else {
                bare
            };
            sells.insert(address.clone(), pool.sells.len());
            seen_pools.push((info, pool));
        }
        let depth_pools: Vec<_> = seen_pools.iter().map(|(_, pool)| pool.clone()).collect();
        let sellable = sellable_value(&depth_pools, rule.impact_bps);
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
        rows.push(TokenRow {
            pool_price_usd: prices.first().copied(),
            price_spread_bps: crate::reporter::dispersion_bps(&prices),
            mint: coin.mint.clone(),
            symbol: coin.symbol.clone(),
            name: coin.name.clone(),
            price_usd: token.and_then(|t| cg::positive(t.price_usd)),
            market_cap_usd: coin.market_cap_usd,
            fdv_as_cap: coin.fdv_as_cap,
            sellable_usd: sellable.usd,
            pools: seen_pools
                .iter()
                .map(|(info, _)| {
                    pool_row(
                        info,
                        &sellable,
                        sells.get(&info.address).copied().unwrap_or(0),
                    )
                })
                .collect(),
        });
        candidates.push(Candidate {
            mint: coin.mint.clone(),
            symbol: coin.symbol.clone(),
            sellable_usd: sellable.usd,
            market_cap_usd: coin.market_cap_usd,
            fdv_usd: coin.fdv_usd,
            was_member: members.contains(&coin.mint),
        });
    }

    Ok(Snapshot {
        rule: rule.clone(),
        impact_bps: rule.impact_bps,
        as_of: now_s,
        selection: select(rule, &candidates),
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
}

/// Compares every token of `snapshot` that `quotes` covers with the
/// aggregator. `quotes` maps a mint to quotes in Jupiter's shape for
/// selling it into USDC at a few sizes (`outAmount` in USDC atoms).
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
            let result = indexmath::depth::audit(token.sellable_usd, snapshot.impact_bps, &parsed);
            Some(AuditRow {
                mint: token.mint.clone(),
                symbol: token.symbol.clone(),
                sellable_usd: token.sellable_usd,
                quoted_usd: result.map(|a| a.quoted_usd),
                ratio: result.map(|a| a.ratio),
                within: result.is_some_and(|a| a.within),
            })
        })
        .collect()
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
                "{:<10} {:>14.0} {:>14.0} {:>8.2} {}",
                row.symbol,
                row.sellable_usd,
                quoted,
                ratio,
                if row.within { "ok" } else { "OUTSIDE 2x" }
            ),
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
mod tests {
    use super::*;
    use crate::rebalance::Reason;
    use std::path::PathBuf;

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
        assert_eq!(snapshot.attribution, "Powered by CoinGecko");
        assert!(snapshot.notes.is_empty());
        // coins/list, coins/markets, tokens/multi, pools/multi and one
        // trades call for each pool that could count.
        assert_eq!(snapshot.calls, 4 + 10);
    }

    #[tokio::test]
    async fn each_pool_is_valued_by_the_method_that_fits_it() {
        let snapshot = snapshot(RULE).await;
        let fraction = indexmath::depth::impact_fraction(200);

        // AAA: a constant-product pool of $2M and a concentrated pool with
        // $300k on its quote side that trades like $2.4M.
        let aaa = token(&snapshot, "AAA");
        let plain = &aaa.pools[0];
        assert_eq!(
            (plain.dex.as_str(), plain.method.as_str()),
            ("raydium", "measured")
        );
        assert!(
            close(plain.depth_usd, 2_000_000.0, 0.15),
            "{}",
            plain.depth_usd
        );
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

        // GGG: a concentrated pool with three sells cannot be measured.
        let ggg = token(&snapshot, "GGG");
        assert_eq!(ggg.pools[0].method, "not counted: too few sells to measure");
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
        assert!(text.contains("Powered by CoinGecko"), "{text}");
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
