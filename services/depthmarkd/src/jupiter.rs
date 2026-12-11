//! What an aggregator would pay for a token: Jupiter's public quote API,
//! the yardstick `depthmarkd audit --jupiter` holds the depth method to.
//! Not CoinGecko data, and not part of the method.
//!
//! The quotes go through feed-kit's client (its retries and backoff), with
//! a plan pointed at Jupiter and a budget of its own.

use std::sync::Arc;

use anyhow::{anyhow, Result};
use feed_kit::{budget::Budget, client::Client, plan::Plan};
use indexmath::depth::{self, Quote};
use serde_json::Value;

use crate::snapshot::{audit_row, AuditRow, Snapshot, TokenRow};

/// Jupiter's keyless quote endpoint (answered on 10 Dec 2026).
pub const BASE: &str = "https://lite-api.jup.ag/swap/v1/";
/// The smallest sale quoted, in dollars: below this a quote is all rounding.
const MIN_SALE_USD: f64 = 5.0;
/// The ladder of sale sizes, as multiples of the estimate.
const LADDER: [f64; 5] = [0.25, 0.5, 1.0, 2.0, 4.0];
/// Sizes tried beyond the ladder until the target impact is bracketed.
const WIDER: [f64; 3] = [16.0, 64.0, 256.0];
const NARROWER: [f64; 2] = [1.0 / 16.0, 1.0 / 64.0];
/// A token whose quotes failed is tried once more after this long.
const RETRY_AFTER_S: u64 = 60;

pub struct Jupiter {
    client: Client,
}

impl Jupiter {
    pub fn public() -> Result<Self> {
        let plan = Plan::from_vars(Some("public"), None)?.with_base(BASE);
        // ponytail: 30 a minute, under the keyless tier's limit as far as
        // its docs said; nothing here needs more.
        let budget = Arc::new(Budget::new(30, 5_000));
        Ok(Self {
            // Failures read "Jupiter quote: ...", not "CoinGecko quote".
            client: Client::new(plan, budget)?.named("Jupiter"),
        })
    }

    /// Jupiter's quote for selling `atoms` of `mint` into USDC.
    pub async fn quote(&self, mint: &str, atoms: u64) -> Result<Value> {
        let amount = atoms.to_string();
        self.client
            .get(
                "quote",
                &[
                    ("inputMint", mint),
                    ("outputMint", depth::USDC),
                    ("amount", &amount),
                    ("slippageBps", "50"),
                    ("swapMode", "ExactIn"),
                ],
            )
            .await
    }
}

/// One sale as the aggregator quoted it.
#[derive(Clone, Debug, PartialEq)]
pub struct Sale {
    pub in_atoms: u64,
    /// Dollars out (USDC).
    pub out_usd: f64,
    /// Jupiter's own `priceImpactPct`, for comparison only.
    pub reported: Option<f64>,
    /// The venues of the route, by Jupiter's labels.
    pub venues: Vec<String>,
}

impl Sale {
    pub fn from_quote(quote: &Value) -> Option<Self> {
        let number = |value: &Value| value.as_str()?.parse::<f64>().ok();
        let in_atoms = quote["inAmount"].as_str()?.parse().ok()?;
        let out_usd = number(&quote["outAmount"])? * 1e-6;
        let mut venues: Vec<String> = quote["routePlan"]
            .as_array()?
            .iter()
            .filter_map(|leg| Some(leg["swapInfo"]["label"].as_str()?.to_string()))
            .collect();
        venues.sort();
        venues.dedup();
        (out_usd > 0.0 && in_atoms > 0).then_some(Self {
            in_atoms,
            out_usd,
            reported: number(&quote["priceImpactPct"]),
            venues,
        })
    }

    fn price(&self) -> f64 {
        self.out_usd / self.in_atoms as f64
    }
}

/// Each sale's execution impact, measured against `reference` (a sale too
/// small to move the price): `1 - its price / the reference price`. The
/// same definition the method's audit reads quotes at, and it needs no
/// opinion on what Jupiter's `priceImpactPct` means. Fees cancel, since
/// the small sale pays them too.
pub fn impacts(reference: &Sale, sales: &[Sale]) -> Vec<Quote> {
    sales
        .iter()
        .map(|sale| Quote {
            usd_out: sale.out_usd,
            execution_impact: 1.0 - sale.price() / reference.price(),
        })
        .collect()
}

/// Whether `quotes` reach the impact `target` on both sides.
pub fn brackets(quotes: &[Quote], target: f64) -> (bool, bool) {
    (
        quotes.iter().any(|q| q.execution_impact <= target),
        quotes.iter().any(|q| q.execution_impact >= target),
    )
}

/// Atoms of a token worth `usd` at `price_usd`.
pub fn atoms(usd: f64, price_usd: f64, decimals: u32) -> Option<u64> {
    let atoms = (usd / price_usd * 10f64.powi(decimals as i32)).round();
    (atoms >= 1.0 && atoms < u64::MAX as f64).then_some(atoms as u64)
}

/// What the aggregator pays for a token around `estimate_usd`: a small
/// reference sale, then the ladder, widened until the quotes bracket the
/// execution impact that matches `impact_bps`.
pub struct Ladder {
    pub sales: Vec<Sale>,
    pub quotes: Vec<Quote>,
}

pub async fn ladder(
    jupiter: &Jupiter,
    mint: &str,
    decimals: u32,
    price_usd: f64,
    estimate_usd: f64,
    impact_bps: u16,
) -> Result<Ladder> {
    let target = depth::execution_impact(impact_bps);
    let sale = |usd: f64| async move {
        let atoms = atoms(usd, price_usd, decimals)
            .ok_or_else(|| anyhow!("{mint}: {usd} dollars is no whole atom"))?;
        Sale::from_quote(&jupiter.quote(mint, atoms).await?)
            .ok_or_else(|| anyhow!("{mint}: a quote without amounts or route"))
    };
    let reference = sale((estimate_usd / 64.0).max(MIN_SALE_USD)).await?;
    let mut sales = vec![];
    for multiple in LADDER {
        sales.push(sale(estimate_usd * multiple).await?);
    }
    let mut quotes = impacts(&reference, &sales);
    for (more, sizes) in [(true, &WIDER[..]), (false, &NARROWER[..])] {
        for multiple in sizes {
            let (low, high) = brackets(&quotes, target);
            if low && high || (more && high) || (!more && low) {
                break;
            }
            let usd = estimate_usd * multiple;
            if usd < MIN_SALE_USD {
                break;
            }
            sales.push(sale(usd).await?);
            quotes = impacts(&reference, &sales);
        }
    }
    Ok(Ladder { sales, quotes })
}

/// The audit of a pass against Jupiter: the `max_tokens` constituents with
/// the most sellable value, each read at the execution impact that matches
/// the pass's impact. A token Jupiter cannot quote twice, a minute apart, is
/// shown as not comparable, with the reason printed.
pub async fn audit(jupiter: &Jupiter, snapshot: &Snapshot, max_tokens: usize) -> Vec<AuditRow> {
    let mut chosen: Vec<&TokenRow> = snapshot
        .selection
        .constituents
        .iter()
        .filter_map(|c| snapshot.tokens.iter().find(|t| t.mint == c.mint))
        .filter(|t| t.sellable_usd > 0.0)
        .collect();
    chosen.sort_by(|a, b| b.sellable_usd.total_cmp(&a.sellable_usd));
    let mut rows = vec![];
    for token in chosen.into_iter().take(max_tokens) {
        let (Some(price), Some(decimals)) = (token.price_usd, token.decimals) else {
            eprintln!("{}: no price or decimals to size a sale", token.symbol);
            rows.push(audit_row(snapshot, token, &[], vec![]));
            continue;
        };
        let started = std::time::Instant::now();
        let quote = || {
            ladder(
                jupiter,
                &token.mint,
                decimals,
                price,
                token.sellable_usd,
                snapshot.impact_bps,
            )
        };
        let mut result = quote().await;
        if let Err(error) = &result {
            // The client has retried each quote already; a token lost to an
            // outage would count against the gate, so once more, later.
            eprintln!(
                "{}: {error}; trying again in {RETRY_AFTER_S} s",
                token.symbol
            );
            tokio::time::sleep(std::time::Duration::from_secs(RETRY_AFTER_S)).await;
            result = quote().await;
        }
        match result {
            Ok(ladder) => {
                eprintln!(
                    "{}: {} quotes in {:.0} s",
                    token.symbol,
                    ladder.sales.len() + 1,
                    started.elapsed().as_secs_f64()
                );
                let mut venues: Vec<String> =
                    ladder.sales.iter().flat_map(|s| s.venues.clone()).collect();
                venues.sort();
                venues.dedup();
                rows.push(audit_row(snapshot, token, &ladder.quotes, venues));
            }
            Err(error) => {
                eprintln!(
                    "{}: {error} (after {:.0} s)",
                    token.symbol,
                    started.elapsed().as_secs_f64()
                );
                rows.push(audit_row(snapshot, token, &[], vec![]));
            }
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sale(in_atoms: u64, out_usd: f64) -> Sale {
        Sale {
            in_atoms,
            out_usd,
            reported: None,
            venues: vec![],
        }
    }

    #[test]
    fn a_quote_reads_its_amounts_and_venues() {
        let quote = json!({
            "inAmount": "100000000000", "outAmount": "1890500", "priceImpactPct": "0.0012",
            "routePlan": [
                {"swapInfo": {"label": "Raydium"}}, {"swapInfo": {"label": "Orca"}}, {"swapInfo": {"label": "Raydium"}}
            ]
        });
        let read = Sale::from_quote(&quote).unwrap();
        assert_eq!(read.in_atoms, 100_000_000_000);
        assert!((read.out_usd - 1.8905).abs() < 1e-12);
        assert_eq!(read.reported, Some(0.0012));
        assert_eq!(read.venues, ["Orca", "Raydium"]);
        // Nothing out, or no route, is no sale.
        assert!(
            Sale::from_quote(&json!({"inAmount": "1", "outAmount": "0", "routePlan": []}))
                .is_none()
        );
        assert!(Sale::from_quote(&json!({"inAmount": "1", "outAmount": "5"})).is_none());
    }

    #[test]
    fn impact_is_measured_against_the_small_sale() {
        // A constant-product pool of $1M a side at $1: a sale of u tokens
        // gets u / (1 + u / 1e6) dollars, so its execution impact is
        // u / (1e6 + u). A 0.3% fee on every sale cancels out.
        let pool = |tokens: f64| 0.997 * tokens / (1.0 + tokens / 1e6);
        let atoms_of = |tokens: f64| (tokens * 1e6) as u64;
        let reference = sale(atoms_of(10.0), pool(10.0));
        // 10,152 tokens pay $10,050: a 1.005% sale, the target of a 2% fall.
        let target = depth::execution_impact(200);
        let sizes = [5_000.0, 1e6 * target / (1.0 - target), 40_000.0];
        let sales: Vec<Sale> = sizes.iter().map(|t| sale(atoms_of(*t), pool(*t))).collect();
        let quotes = impacts(&reference, &sales);
        for (quote, tokens) in quotes.iter().zip(sizes) {
            let exact = tokens / (1e6 + tokens);
            // The reference sale's own 0.001% shows up as an error that small.
            assert!(
                (quote.execution_impact - exact).abs() < 2e-5,
                "{tokens}: {}",
                quote.execution_impact
            );
        }
        assert!((quotes[1].execution_impact - target).abs() < 2e-5);
        assert_eq!(brackets(&quotes, target), (true, true));
        assert_eq!(brackets(&quotes[..1], target), (true, false));
        assert_eq!(brackets(&quotes[2..], target), (false, true));
    }

    #[test]
    fn dollars_become_whole_atoms() {
        assert_eq!(atoms(10.0, 2.0, 6), Some(5_000_000));
        assert_eq!(atoms(1.0, 0.000_02, 5), Some(5_000_000_000));
        // Less than one atom, or more than a u64 holds.
        assert_eq!(atoms(1e-9, 2.0, 0), None);
        assert_eq!(atoms(1e30, 1e-9, 9), None);
        assert_eq!(atoms(f64::NAN, 1.0, 6), None);
    }
}
