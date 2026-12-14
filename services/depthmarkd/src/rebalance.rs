//! From a sector's tokens to an index: who is in, with what weights.
//! Pure; the service feeds it what the depth pass measured, and sends the
//! result as `SetWeights`.

use feed_kit::solana::{pubkey, Pubkey};
use indexmath::{
    depth::is_member,
    rules::{By, Rule},
    weights::{active_share, cap_weights, exit_ratio, sellable_share},
};
use serde::Serialize;

use crate::chain::Weight;

/// One token a rule could select.
#[derive(Clone, Debug, PartialEq)]
pub struct Candidate {
    pub mint: String,
    pub symbol: String,
    pub sellable_usd: f64,
    /// Market cap, or FDV where there is none.
    pub market_cap_usd: Option<f64>,
    pub fdv_usd: Option<f64>,
    /// In the index's current weights: it stays down to half the entry
    /// threshold.
    pub was_member: bool,
    /// The reporter can post its price: the feed has one, its counted
    /// pools agree within the confidence a post may carry (2%), and, for
    /// a token the index does not hold yet, the feed and its deepest pool
    /// agree within the cross-check (2%).
    pub priceable: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Chosen {
    pub mint: String,
    pub symbol: String,
    pub sellable_usd: f64,
    pub market_cap_usd: f64,
    /// Sellable value over market cap.
    pub exit_ratio: f64,
    pub w_sell_bps: u16,
    pub w_cap_bps: u16,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// Named in the rule's exclude list.
    Excluded,
    /// Neither a market cap nor an FDV: it cannot be cap-weighted.
    NoMarketCap,
    BelowSellableMin,
    BelowFdvMin,
    /// Passed every filter but ranked below the rule's top N.
    NotInTop,
    /// The address is not a Solana address.
    BadMint,
    /// No price the reporter may post or an index should start on: the
    /// feed has none, its pools disagree by more than a post's confidence
    /// allows, or the feed and its deepest pool disagree. A constituent
    /// without a price would hold up the index's reseed.
    Unpriceable,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Dropped {
    pub mint: String,
    pub symbol: String,
    pub sellable_usd: f64,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    /// False with fewer constituents than the rule's minimum: the index is
    /// suspended and the weights are all zero.
    pub active: bool,
    /// Sorted by the mint's bytes, the order `SetWeights` requires.
    pub constituents: Vec<Chosen>,
    pub dropped: Vec<Dropped>,
    /// Total sellable value over total market cap.
    pub sellable_share: Option<f64>,
    /// Half the absolute difference of the two weightings: 0 same, 1 disjoint.
    pub active_share: f64,
    pub sellable_usd: f64,
    pub market_cap_usd: f64,
}

impl Selection {
    /// The weights as `SetWeights` takes them. Empty when suspended, which
    /// is what suspends the index on chain.
    pub fn weights(&self) -> Vec<Weight> {
        if !self.active {
            return vec![];
        }
        self.constituents
            .iter()
            .filter_map(|c| Some((pubkey(&c.mint).ok()?, c.w_sell_bps, c.w_cap_bps)))
            .collect()
    }
}

/// Applies `rule` to `candidates`.
///
/// Filter (exclude list, a market cap, the sellable floor with its dead
/// band, the FDV floor), rank by the rule's `select.by`, keep the top N,
/// then weight: the first column by the rule's `weight.by`, the twin by
/// market cap, both capped at the rule's cap and summing to exactly 10,000.
pub fn select(rule: &Rule, candidates: &[Candidate]) -> Selection {
    let mut dropped = vec![];
    let mut passed: Vec<(&Candidate, Pubkey, f64)> = vec![];
    for candidate in candidates {
        let mut drop = |reason| {
            dropped.push(Dropped {
                mint: candidate.mint.clone(),
                symbol: candidate.symbol.clone(),
                sellable_usd: candidate.sellable_usd,
                reason,
            })
        };
        let Ok(key) = pubkey(&candidate.mint) else {
            drop(Reason::BadMint);
            continue;
        };
        if rule.universe.exclude.contains(&candidate.mint) {
            drop(Reason::Excluded);
            continue;
        }
        let Some(cap) = candidate.market_cap_usd.filter(|cap| *cap > 0.0) else {
            drop(Reason::NoMarketCap);
            continue;
        };
        if !is_member(
            candidate.sellable_usd,
            candidate.was_member,
            rule.filter.sellable_min as f64,
        ) {
            drop(Reason::BelowSellableMin);
            continue;
        }
        if let Some(floor) = rule.filter.fdv_min {
            // A token without an FDV is held to the floor by its cap.
            if candidate.fdv_usd.unwrap_or(cap) < floor as f64 {
                drop(Reason::BelowFdvMin);
                continue;
            }
        }
        if !candidate.priceable {
            drop(Reason::Unpriceable);
            continue;
        }
        passed.push((candidate, key, cap));
    }

    let by = |by: By, entry: &(&Candidate, Pubkey, f64)| match by {
        By::Sellable => entry.0.sellable_usd,
        By::MarketCap => entry.2,
    };
    // Ties go to the lower mint, so the result does not depend on input order.
    passed.sort_by(|a, b| {
        by(rule.select.by, b)
            .total_cmp(&by(rule.select.by, a))
            .then(a.1.cmp(&b.1))
    });
    for entry in passed.iter().skip(usize::from(rule.select.top)) {
        dropped.push(Dropped {
            mint: entry.0.mint.clone(),
            symbol: entry.0.symbol.clone(),
            sellable_usd: entry.0.sellable_usd,
            reason: Reason::NotInTop,
        });
    }
    passed.truncate(usize::from(rule.select.top));
    passed.sort_by_key(|entry| entry.1);

    let active = passed.len() >= usize::from(rule.min_constituents());
    let column = |by: By| -> Vec<u16> {
        let raw: Vec<f64> = passed.iter().map(|entry| by_value(by, entry)).collect();
        if !active {
            return vec![0; raw.len()];
        }
        // `active` means enough constituents for the cap to reach 100%,
        // and every value passed a positive floor.
        cap_weights(&raw, rule.weight.cap_bps).unwrap_or_else(|_| vec![0; raw.len()])
    };
    fn by_value(by: By, entry: &(&Candidate, Pubkey, f64)) -> f64 {
        match by {
            By::Sellable => entry.0.sellable_usd,
            By::MarketCap => entry.2,
        }
    }
    let (w_sell, w_cap) = (column(rule.weight.by), column(By::MarketCap));
    let active = active && w_sell.iter().map(|w| u32::from(*w)).sum::<u32>() == indexmath::BPS;

    let constituents: Vec<Chosen> = passed
        .iter()
        .enumerate()
        .map(|(i, (candidate, _, cap))| Chosen {
            mint: candidate.mint.clone(),
            symbol: candidate.symbol.clone(),
            sellable_usd: candidate.sellable_usd,
            market_cap_usd: *cap,
            exit_ratio: exit_ratio(candidate.sellable_usd, *cap).unwrap_or(0.0),
            w_sell_bps: w_sell[i],
            w_cap_bps: w_cap[i],
        })
        .collect();
    let sellable: Vec<f64> = constituents.iter().map(|c| c.sellable_usd).collect();
    let caps: Vec<f64> = constituents.iter().map(|c| c.market_cap_usd).collect();
    Selection {
        active,
        sellable_share: sellable_share(&sellable, &caps),
        active_share: active_share(&w_sell, &w_cap),
        sellable_usd: sellable.iter().sum(),
        market_cap_usd: caps.iter().sum(),
        constituents,
        dropped,
    }
}

/// Whether new weights are due: every Monday 00:00 UTC, when `now` is in a
/// later week than the last rebalance. (Unix time 0 was a Thursday.)
pub fn weekly_due(rebalanced_at: i64, now: i64) -> bool {
    const WEEK: i64 = 7 * 24 * 3_600;
    const MONDAY: i64 = 4 * 24 * 3_600;
    (now - MONDAY).div_euclid(WEEK) > (rebalanced_at - MONDAY).div_euclid(WEEK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use feed_kit::solana::b58;

    const RULE: &str = r#"{"v":1,"universe":{"categories":["artificial-intelligence"]},"filter":{"sellable_min":5000,"pool_age_h_min":72},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}"#;

    fn mint(i: u8) -> String {
        b58(&[i; 32])
    }

    fn candidate(i: u8, sellable_usd: f64, cap: f64) -> Candidate {
        Candidate {
            mint: mint(i),
            symbol: format!("T{i}"),
            sellable_usd,
            market_cap_usd: Some(cap),
            fdv_usd: Some(cap * 2.0),
            was_member: false,
            priceable: true,
        }
    }

    fn seven() -> Vec<Candidate> {
        vec![
            candidate(7, 44_200.0, 400e6),
            candidate(3, 12_060.0, 250e6),
            candidate(5, 9_050.0, 120e6),
            candidate(1, 6_030.0, 60e6),
            candidate(6, 5_500.0, 30e6),
            candidate(2, 7_000.0, 9e6),
            candidate(4, 5_200.0, 5e6),
        ]
    }

    #[test]
    fn weights_follow_sellable_value_and_the_twin_follows_market_cap() {
        let rule = Rule::parse(RULE).unwrap();
        let selection = select(&rule, &seven());
        assert!(selection.active);
        assert!(selection.dropped.is_empty());
        // Sorted by mint bytes, as SetWeights wants.
        let symbols: Vec<&str> = selection
            .constituents
            .iter()
            .map(|c| c.symbol.as_str())
            .collect();
        assert_eq!(symbols, ["T1", "T2", "T3", "T4", "T5", "T6", "T7"]);
        let sell: Vec<u16> = selection
            .constituents
            .iter()
            .map(|c| c.w_sell_bps)
            .collect();
        let cap: Vec<u16> = selection.constituents.iter().map(|c| c.w_cap_bps).collect();
        assert_eq!(sell.iter().map(|w| u32::from(*w)).sum::<u32>(), 10_000);
        assert_eq!(cap.iter().map(|w| u32::from(*w)).sum::<u32>(), 10_000);
        // The deepest token would have 49.6%: it sits on the 25% cap and
        // the rest share 75% in proportion to their sellable value.
        assert_eq!(sell[6], 2_500);
        let rest = 12_060.0 + 9_050.0 + 6_030.0 + 5_500.0 + 7_000.0 + 5_200.0;
        for (i, sellable) in [
            (0, 6_030.0),
            (1, 7_000.0),
            (2, 12_060.0),
            (3, 5_200.0),
            (4, 9_050.0),
            (5, 5_500.0),
        ] {
            let exact = 7_500.0 * sellable / rest;
            assert!(
                (f64::from(sell[i]) - exact).abs() <= 1.0,
                "{i}: {} against {exact}",
                sell[i]
            );
        }
        // By market cap the three largest all sit on the cap and the two
        // smallest hold 3.5% between them; by sellable value they hold 20%.
        assert_eq!((cap[6], cap[2], cap[4]), (2_500, 2_500, 2_500));
        assert!(cap[1] + cap[3] < 400, "{cap:?}");
        assert!(sell[1] + sell[3] > 2_000, "{sell:?}");
        assert!((selection.active_share - active_share(&sell, &cap)).abs() < 1e-12);
        assert!(selection.active_share > 0.15, "{}", selection.active_share);
        let share = selection.sellable_share.unwrap();
        assert!((share - 89_040.0 / 874e6).abs() < 1e-12);
        // An exit ratio is the token's own sellable value over its cap.
        assert!((selection.constituents[1].exit_ratio - 7_000.0 / 9e6).abs() < 1e-15);

        // The program takes exactly these.
        let weights = selection.weights();
        assert_eq!(weights.len(), 7);
        assert!(weights.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert_eq!(weights[6], ([7; 32], 2_500, 2_500));
    }

    #[test]
    fn a_token_the_reporter_cannot_price_is_not_chosen() {
        let rule = Rule::parse(RULE).unwrap();
        let mut candidates = seven();
        // The deepest token, whose pools disagree by more than a post's
        // confidence allows: its price would never reach the board, and
        // the reseed that loads these weights would wait for it forever.
        candidates[0].priceable = false; // T7
        let selection = select(&rule, &candidates);
        assert!(selection.active);
        let dropped: Vec<(&str, Reason)> = selection
            .dropped
            .iter()
            .map(|d| (d.symbol.as_str(), d.reason))
            .collect();
        assert_eq!(dropped, [("T7", Reason::Unpriceable)]);
        assert_eq!(selection.constituents.len(), 6);
        assert!(selection
            .weights()
            .iter()
            .all(|(mint, ..)| *mint != [7; 32]));
    }

    #[test]
    fn input_order_does_not_change_the_result() {
        let rule = Rule::parse(RULE).unwrap();
        let mut reversed = seven();
        reversed.reverse();
        assert_eq!(
            select(&rule, &seven()).constituents,
            select(&rule, &reversed).constituents
        );
    }

    #[test]
    fn each_filter_drops_a_token_with_its_reason() {
        let mut rule = Rule::parse(RULE).unwrap();
        rule.universe.exclude = vec![mint(2)];
        rule.filter.fdv_min = Some(20_000_000);
        let mut candidates = seven();
        candidates[4].market_cap_usd = None; // T6
        candidates[6].fdv_usd = Some(19_999_999.0); // T4
        candidates.push(candidate(8, 4_999.0, 1e9));
        candidates.push(Candidate {
            mint: "not base58!".into(),
            ..candidate(9, 9e9, 1e9)
        });
        let selection = select(&rule, &candidates);
        let mut dropped: Vec<(&str, Reason)> = selection
            .dropped
            .iter()
            .map(|d| (d.symbol.as_str(), d.reason))
            .collect();
        dropped.sort();
        assert_eq!(
            dropped,
            [
                ("T2", Reason::Excluded),
                ("T4", Reason::BelowFdvMin),
                ("T6", Reason::NoMarketCap),
                ("T8", Reason::BelowSellableMin),
                ("T9", Reason::BadMint),
            ]
        );
        // Four are left: under the minimum of five, so the index is
        // suspended and carries no weights.
        assert_eq!(selection.constituents.len(), 4);
        assert!(!selection.active);
        assert!(selection.weights().is_empty());
        assert!(selection
            .constituents
            .iter()
            .all(|c| c.w_sell_bps == 0 && c.w_cap_bps == 0));
    }

    #[test]
    fn a_member_stays_down_to_half_the_floor() {
        let rule = Rule::parse(RULE).unwrap();
        let mut candidates = seven();
        candidates[6].sellable_usd = 2_600.0; // T4
        let out = select(&rule, &candidates);
        assert_eq!(out.dropped[0].reason, Reason::BelowSellableMin);
        candidates[6].was_member = true;
        let kept = select(&rule, &candidates);
        assert_eq!(kept.constituents.len(), 7);
        candidates[6].sellable_usd = 2_499.0;
        assert_eq!(select(&rule, &candidates).constituents.len(), 6);
    }

    #[test]
    fn only_the_top_n_by_the_rules_ranking_are_kept() {
        let mut rule = Rule::parse(RULE).unwrap();
        rule.select.top = 5;
        let by_sellable = select(&rule, &seven());
        let mut out: Vec<&str> = by_sellable
            .dropped
            .iter()
            .map(|d| d.symbol.as_str())
            .collect();
        out.sort();
        // The two with the least sellable value.
        assert_eq!(out, ["T4", "T6"]);
        assert!(by_sellable
            .dropped
            .iter()
            .all(|d| d.reason == Reason::NotInTop));
        assert!(by_sellable.active);

        rule.select.by = By::MarketCap;
        let by_cap = select(&rule, &seven());
        let mut out: Vec<&str> = by_cap.dropped.iter().map(|d| d.symbol.as_str()).collect();
        out.sort();
        // The two with the smallest market cap.
        assert_eq!(out, ["T2", "T4"]);

        // Weighted by market cap as well, the index is its own twin.
        rule.weight.by = By::MarketCap;
        let twin = select(&rule, &seven());
        assert!(twin
            .constituents
            .iter()
            .all(|c| c.w_sell_bps == c.w_cap_bps));
        assert_eq!(twin.active_share, 0.0);
    }

    #[test]
    fn a_tight_cap_raises_the_minimum() {
        // At 15% an index needs seven constituents to reach 100%.
        let mut rule = Rule::parse(RULE).unwrap();
        rule.weight.cap_bps = 1_500;
        assert!(select(&rule, &seven()).active);
        let six = &seven()[..6];
        let selection = select(&rule, six);
        assert!(!selection.active);
        assert_eq!(selection.constituents.len(), 6);
    }

    #[test]
    fn new_weights_are_due_once_a_week_from_monday() {
        // 2026-12-07 00:00 UTC is a Monday.
        let monday = 1_796_601_600;
        assert_eq!(monday % (24 * 3_600), 0);
        assert_eq!(
            (monday / (24 * 3_600) + 4) % 7,
            1,
            "day 0 was a Thursday, so 1 is a Monday"
        );
        let day = 24 * 3_600;
        // Rebalanced on Monday: not again that week, whatever the hour.
        assert!(!weekly_due(monday, monday));
        assert!(!weekly_due(monday, monday + 6 * day + 86_399));
        assert!(weekly_due(monday, monday + 7 * day));
        // An emergency rebalance on Thursday does not skip next Monday.
        assert!(weekly_due(monday + 3 * day, monday + 7 * day));
        assert!(!weekly_due(monday + 3 * day, monday + 7 * day - 1));
        // Never rebalanced.
        assert!(weekly_due(0, monday));
    }
}
