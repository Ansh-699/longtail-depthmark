//! Sellable value.
//!
//! For a constant-product pool with reserves `x` (the token) and `y` (the
//! quote), spot is `y / x`. Selling the token until spot has fallen to
//! `1 - impact` of where it started leaves `y * sqrt(1 - impact)` in the
//! pool, so the seller receives `y * (1 - sqrt(1 - impact))`. With `y` in
//! dollars that is the pool's sellable value. At 2% impact the factor is
//! 0.01005.
//!
//! Two corrections keep the number honest:
//!
//! * `y` is the *seasoned* quote side: liquidity added in the last 72 hours
//!   is taken out, so liquidity parked for a day does not count.
//! * A concentrated pool pays more than the constant-product formula says.
//!   `kappa` scales it by what the pool's largest recent sells actually
//!   realised against that formula, between 1 and 4. With fewer than 20
//!   sells to learn from it stays 1, the conservative end.

/// 2%.
pub const DEFAULT_IMPACT_BPS: u16 = 200;
/// Liquidity younger than this is not counted, and neither is a pool.
pub const SEASONING_HOURS: f64 = 72.0;
/// An eligible pool has at least this much seasoned quote liquidity...
pub const MIN_QUOTE_USD: f64 = 10_000.0;
/// ...and at least this much volume in the last 24 hours.
pub const MIN_VOLUME_24H_USD: f64 = 1_000.0;
/// A token's sellable value is summed over at most this many pools.
pub const MAX_POOLS: usize = 5;
/// The lowest entry threshold a rule may set. A token enters an index at
/// its rule's threshold and leaves below half of it, so one near the line
/// does not flap.
pub const ENTER_USD: f64 = 5_000.0;
/// Sells `kappa` is calibrated from.
pub const KAPPA_SAMPLES: usize = 20;
pub const KAPPA_MIN: f64 = 1.0;
pub const KAPPA_MAX: f64 = 4.0;

pub const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
pub const USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";
pub const WSOL: &str = "So11111111111111111111111111111111111111112";

/// The quote tokens a pool may be priced in.
pub fn is_quote(mint: &str) -> bool {
    matches!(mint, USDC | USDT | WSOL)
}

/// Share of a constant-product pool's quote reserve a seller receives
/// before spot has fallen by `impact_bps`.
pub fn impact_fraction(impact_bps: u16) -> f64 {
    1.0 - (1.0 - f64::from(impact_bps.min(10_000)) / 10_000.0).sqrt()
}

/// One sell, as a trade feed reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sell {
    /// Dollars the seller received.
    pub usd_out: f64,
    pub price_before: f64,
    pub price_after: f64,
}

/// What the depth method needs to know about a pool.
#[derive(Clone, Debug, PartialEq)]
pub struct Pool {
    pub address: String,
    /// Whirlpool, CLMM, DLMM and the like.
    pub concentrated: bool,
    pub quote_mint: String,
    /// Hours since the pool was created; `None` when unknown.
    pub age_hours: Option<f64>,
    /// Dollars on the quote side, from the pool's composition; `None` when
    /// the source did not return a composition.
    pub quote_usd: Option<f64>,
    /// Quote-side dollars added in the last [`SEASONING_HOURS`].
    pub recent_adds_usd: f64,
    pub volume_24h_usd: f64,
    /// Sells of the last 7 days, any order. Only used for concentrated pools.
    pub sells: Vec<Sell>,
}

/// Why a pool does not count.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Ineligible {
    /// Not quoted in USDC, USDT or SOL.
    Quote,
    /// Younger than [`SEASONING_HOURS`], or of unknown age.
    Young,
    /// The source returned no composition for it.
    NoComposition,
    /// Less than [`MIN_QUOTE_USD`] of seasoned quote liquidity.
    Thin,
    /// Less than [`MIN_VOLUME_24H_USD`] traded in 24 hours.
    Quiet,
}

/// False for a value that is not a number, unlike `!(value < floor)`.
fn at_least(value: f64, floor: f64) -> bool {
    value >= floor
}

/// Seasoned quote-side dollars, or why the pool does not count.
pub fn seasoned_quote(pool: &Pool) -> Result<f64, Ineligible> {
    if !is_quote(&pool.quote_mint) {
        return Err(Ineligible::Quote);
    }
    if !pool.age_hours.is_some_and(|age| age >= SEASONING_HOURS) {
        return Err(Ineligible::Young);
    }
    let quote = pool
        .quote_usd
        .filter(|q| q.is_finite())
        .ok_or(Ineligible::NoComposition)?;
    let seasoned = quote - pool.recent_adds_usd.max(0.0);
    if !at_least(seasoned, MIN_QUOTE_USD) {
        return Err(Ineligible::Thin);
    }
    if !at_least(pool.volume_24h_usd, MIN_VOLUME_24H_USD) {
        return Err(Ineligible::Quiet);
    }
    Ok(seasoned)
}

/// How much more than the constant-product formula a pool pays, learned
/// from its [`KAPPA_SAMPLES`] largest sells: the median of realised dollars
/// over the formula's prediction for the price move each one caused,
/// clamped to `[1, 4]`. 1 for a constant-product pool and for a pool with
/// fewer usable sells than that.
pub fn kappa(pool: &Pool, seasoned_usd: f64) -> f64 {
    if !pool.concentrated || !at_least(seasoned_usd, f64::MIN_POSITIVE) {
        return KAPPA_MIN;
    }
    let mut sells: Vec<&Sell> = pool.sells.iter().filter(|s| s.usd_out > 0.0).collect();
    sells.sort_by(|a, b| b.usd_out.total_cmp(&a.usd_out));
    let mut ratios: Vec<f64> = sells
        .into_iter()
        .take(KAPPA_SAMPLES)
        .filter_map(|sell| {
            let fell = 1.0 - sell.price_after / sell.price_before;
            if !(fell > 0.0 && fell < 1.0) {
                return None;
            }
            let predicted = seasoned_usd * (1.0 - (1.0 - fell).sqrt());
            Some(sell.usd_out / predicted).filter(|ratio| ratio.is_finite())
        })
        .collect();
    if ratios.len() < KAPPA_SAMPLES {
        return KAPPA_MIN;
    }
    ratios.sort_by(f64::total_cmp);
    let mid = ratios.len() / 2;
    ((ratios[mid - 1] + ratios[mid]) / 2.0).clamp(KAPPA_MIN, KAPPA_MAX)
}

#[derive(Clone, Debug, PartialEq)]
pub struct PoolSellable {
    pub address: String,
    pub seasoned_usd: f64,
    pub kappa: f64,
    pub usd: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sellable {
    /// The token's sellable value in dollars.
    pub usd: f64,
    /// The pools it was summed over, deepest first.
    pub pools: Vec<PoolSellable>,
    /// Eligible pools beyond the first [`MAX_POOLS`].
    pub extra_pools: usize,
    pub skipped: Vec<(String, Ineligible)>,
}

/// A token's sellable value at `impact_bps` over its [`MAX_POOLS`] deepest
/// eligible pools.
pub fn sellable_value(pools: &[Pool], impact_bps: u16) -> Sellable {
    let fraction = impact_fraction(impact_bps);
    let mut out = Sellable::default();
    for pool in pools {
        match seasoned_quote(pool) {
            Ok(seasoned_usd) => {
                let kappa = kappa(pool, seasoned_usd);
                out.pools.push(PoolSellable {
                    address: pool.address.clone(),
                    seasoned_usd,
                    kappa,
                    usd: kappa * seasoned_usd * fraction,
                });
            }
            Err(reason) => out.skipped.push((pool.address.clone(), reason)),
        }
    }
    out.pools.sort_by(|a, b| b.usd.total_cmp(&a.usd));
    out.extra_pools = out.pools.len().saturating_sub(MAX_POOLS);
    out.pools.truncate(MAX_POOLS);
    out.usd = out.pools.iter().map(|pool| pool.usd).sum();
    out
}

/// Whether a token belongs in an index: in at `enter_usd`, out below half
/// of it.
pub fn is_member(sellable_usd: f64, was_member: bool, enter_usd: f64) -> bool {
    sellable_usd
        >= if was_member {
            enter_usd / 2.0
        } else {
            enter_usd
        }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, tolerance: f64) -> bool {
        (a - b).abs() <= tolerance * b.abs().max(1e-12)
    }

    fn pool(quote_usd: f64) -> Pool {
        Pool {
            address: "pool".into(),
            concentrated: false,
            quote_mint: USDC.into(),
            age_hours: Some(500.0),
            quote_usd: Some(quote_usd),
            recent_adds_usd: 0.0,
            volume_24h_usd: 50_000.0,
            sells: vec![],
        }
    }

    /// Sells the token into `x * y = k` in small pieces until spot has
    /// fallen by `impact`, and returns the quote received.
    fn simulate_swap(mut x: f64, mut y: f64, impact: f64) -> f64 {
        let start = y / x;
        let k = x * y;
        let mut received = 0.0;
        while y / x > start * (1.0 - impact) {
            let dx = x * 1e-7;
            let new_y = k / (x + dx);
            received += y - new_y;
            x += dx;
            y = new_y;
        }
        received
    }

    #[test]
    fn the_formula_is_what_a_constant_product_swap_pays() {
        // Three pools of different shape, four impacts.
        for (x, y) in [(1_000_000.0, 50_000.0), (3.0e12, 812_345.0), (40.0, 9.0e6)] {
            for bps in [50u16, 200, 500, 2_000] {
                let simulated = simulate_swap(x, y, f64::from(bps) / 10_000.0);
                let formula = y * impact_fraction(bps);
                // The simulation overshoots by at most one step of 1e-7.
                assert!(
                    close(simulated, formula, 1e-4),
                    "{x} {y} {bps}: simulated {simulated}, formula {formula}"
                );
            }
        }
        // 1 - sqrt(0.98): the 0.01005 of the method.
        assert!(close(impact_fraction(200), 0.010_050_506_338_833, 1e-12));
        assert_eq!(impact_fraction(0), 0.0);
        assert_eq!(impact_fraction(10_000), 1.0);
    }

    #[test]
    fn a_plain_pool_is_worth_its_quote_side_times_the_fraction() {
        let value = sellable_value(&[pool(400_000.0)], 200);
        assert!(close(value.usd, 4_020.20, 1e-5), "{}", value.usd);
        assert_eq!(value.pools[0].kappa, 1.0);
        // Deeper impact, more dollars.
        assert!(sellable_value(&[pool(400_000.0)], 500).usd > value.usd);
    }

    #[test]
    fn recent_liquidity_is_not_counted() {
        let mut flash = pool(400_000.0);
        flash.recent_adds_usd = 300_000.0;
        let value = sellable_value(&[flash.clone()], 200);
        assert!(close(value.usd, 1_005.05, 1e-5), "{}", value.usd);
        // When what is left is under the floor the pool does not count at all.
        flash.recent_adds_usd = 395_000.0;
        let value = sellable_value(&[flash], 200);
        assert_eq!((value.usd, value.pools.len()), (0.0, 0));
        assert_eq!(value.skipped, [("pool".to_string(), Ineligible::Thin)]);
    }

    #[test]
    fn each_eligibility_rule_excludes_a_pool() {
        let base = pool(50_000.0);
        assert_eq!(seasoned_quote(&base), Ok(50_000.0));
        let cases = [
            (
                Pool {
                    quote_mint: "SomeOtherMint1111111111111111111111111111111".into(),
                    ..base.clone()
                },
                Ineligible::Quote,
            ),
            (
                Pool {
                    age_hours: Some(71.9),
                    ..base.clone()
                },
                Ineligible::Young,
            ),
            (
                Pool {
                    age_hours: None,
                    ..base.clone()
                },
                Ineligible::Young,
            ),
            (
                Pool {
                    quote_usd: None,
                    ..base.clone()
                },
                Ineligible::NoComposition,
            ),
            (
                Pool {
                    quote_usd: Some(9_999.0),
                    ..base.clone()
                },
                Ineligible::Thin,
            ),
            (
                Pool {
                    quote_usd: Some(f64::NAN),
                    ..base.clone()
                },
                Ineligible::NoComposition,
            ),
            (
                Pool {
                    volume_24h_usd: 999.0,
                    ..base.clone()
                },
                Ineligible::Quiet,
            ),
        ];
        for (pool, reason) in cases {
            assert_eq!(seasoned_quote(&pool), Err(reason));
        }
        // The edges are inside.
        let edge = Pool {
            age_hours: Some(72.0),
            quote_usd: Some(10_000.0),
            volume_24h_usd: 1_000.0,
            ..base
        };
        assert_eq!(seasoned_quote(&edge), Ok(10_000.0));
        for quote in [USDC, USDT, WSOL] {
            assert!(is_quote(quote));
        }
    }

    #[test]
    fn only_the_five_deepest_pools_add_up() {
        let pools: Vec<Pool> = (1..=7)
            .map(|i| Pool {
                address: format!("pool{i}"),
                ..pool(f64::from(i) * 100_000.0)
            })
            .collect();
        let value = sellable_value(&pools, 200);
        let names: Vec<&str> = value.pools.iter().map(|p| p.address.as_str()).collect();
        assert_eq!(names, ["pool7", "pool6", "pool5", "pool4", "pool3"]);
        assert_eq!(value.extra_pools, 2);
        assert!(close(value.usd, 2_500_000.0 * impact_fraction(200), 1e-12));
    }

    /// A concentrated pool that pays `depth` times what a constant-product
    /// pool of the same quote side would, with `count` sells of rising size.
    fn concentrated(quote_usd: f64, depth: f64, count: usize) -> Pool {
        let sells = (1..=count)
            .map(|i| {
                let fell = 0.001 * i as f64;
                Sell {
                    usd_out: depth * quote_usd * (1.0 - (1.0 - fell).sqrt()),
                    price_before: 2.0,
                    price_after: 2.0 * (1.0 - fell),
                }
            })
            .collect();
        Pool {
            concentrated: true,
            sells,
            ..pool(quote_usd)
        }
    }

    #[test]
    fn kappa_is_learned_from_the_largest_sells_and_clamped() {
        let learned = concentrated(200_000.0, 2.5, 20);
        assert!(close(kappa(&learned, 200_000.0), 2.5, 1e-9));
        let value = sellable_value(std::slice::from_ref(&learned), 200);
        assert!(close(
            value.usd,
            2.5 * 200_000.0 * impact_fraction(200),
            1e-9
        ));

        // Nineteen sells are not enough: stay at the conservative end.
        assert_eq!(kappa(&concentrated(200_000.0, 2.5, 19), 200_000.0), 1.0);
        // Clamped on both sides.
        assert_eq!(kappa(&concentrated(200_000.0, 9.0, 30), 200_000.0), 4.0);
        assert_eq!(kappa(&concentrated(200_000.0, 0.3, 30), 200_000.0), 1.0);
        // A constant-product pool ignores its sells.
        let mut plain = learned.clone();
        plain.concentrated = false;
        assert_eq!(kappa(&plain, 200_000.0), 1.0);

        // Only the twenty largest count: forty small sells at another depth
        // do not move the median.
        let mut mixed = concentrated(200_000.0, 3.0, 20);
        for sell in &mut mixed.sells {
            sell.usd_out *= 1_000.0;
            sell.price_after = sell.price_before * 0.5;
        }
        let expected = kappa(&mixed, 200_000.0);
        mixed.sells.extend(concentrated(200_000.0, 1.2, 40).sells);
        assert_eq!(kappa(&mixed, 200_000.0), expected);

        // A sell that did not move the price down teaches nothing, and
        // leaves too few samples.
        let mut noisy = concentrated(200_000.0, 2.5, 20);
        noisy.sells[19].price_after = noisy.sells[19].price_before * 1.01;
        assert_eq!(kappa(&noisy, 200_000.0), 1.0);
    }

    #[test]
    fn membership_has_a_dead_band() {
        assert!(is_member(5_000.0, false, ENTER_USD));
        assert!(!is_member(4_999.0, false, ENTER_USD));
        assert!(is_member(2_500.0, true, ENTER_USD));
        assert!(!is_member(2_499.0, true, ENTER_USD));
        assert!(!is_member(f64::NAN, true, ENTER_USD));
        // A stricter rule moves both lines.
        assert!(!is_member(19_999.0, false, 20_000.0));
        assert!(is_member(10_000.0, true, 20_000.0));
    }
}
