//! Sellable value: the dollars a holder would receive selling a token into
//! its seasoned pools before the pool price has fallen by `impact`.
//!
//! **One definition of impact, used everywhere:** the fall of a pool's spot
//! price from before the sale to after it. An aggregator reports something
//! else, the average execution price against the starting price, which for
//! the same sale is about half as much; [`execution_impact`] converts.
//!
//! **Depth is measured, not assumed.** The first version of this module
//! took a pool's quote side from its composition and applied the
//! constant-product formula, with a correction factor for concentrated
//! pools clamped to `[1, 4]`. Checked against live aggregator quotes
//! (`docs/architecture.md`, "Depth method") that was within 1.2 times for
//! constant-product pools once the impact definitions matched, 4 to 12
//! times too low for concentrated pools and 100 times too high for a bin
//! pool whose quote liquidity sat far from the price. So:
//!
//! 1. Each sell in a pool's recent trades shows what the pool paid and how
//!    far the execution price was below the price before it. In a pool
//!    that is locally constant product with quote reserve `Y`, a sale that
//!    receives `u` dollars has execution impact `e = u / Y` exactly, so
//!    every sell is one measurement `Y = u / e` of the reserve the pool
//!    behaves as if it had ([`measured_depth`], the median over the
//!    largest sells).
//! 2. Sellable value is `Y * (1 - sqrt(1 - impact))`: what such a pool pays
//!    before spot has fallen by `impact`. At 2% the factor is 0.01005.
//! 3. Composition is only a sanity bound ([`sellable_value`]). For a
//!    constant-product pool, where the formula is exact, a measurement
//!    more than 2 times away from the quote side is replaced by it. For
//!    any other pool a measurement is capped at 25 times the quote side.
//! 4. Without enough sells a constant-product pool falls back to its
//!    composition. Any other pool is not counted: nothing here guesses the
//!    depth of a pool it has not seen trade.
//!
//! Liquidity added in the last 72 hours is taken out in proportion, so
//! depth parked for a day does not count. [`audit`] compares an estimate
//! with an aggregator's quotes; it is how the method is checked, not part
//! of it.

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

/// Depth is the median over at most this many of a pool's largest sells...
pub const MEASURE_SAMPLES: usize = 20;
/// ...and is not measured from fewer than this many.
pub const MEASURE_MIN_SELLS: usize = 5;
/// A sell that moved the price by less than this (0.05%) is noise: its
/// impact is smaller than the error in the price before it.
pub const MIN_EXECUTION_IMPACT: f64 = 0.0005;
/// A sell that moved the price by more than this emptied a range rather
/// than measuring one.
pub const MAX_EXECUTION_IMPACT: f64 = 0.5;
/// The trade a sell's price is measured against may be at most this share
/// of the sell's size, so its own impact is small next to the sell's.
// ponytail: the last execution price stands in for spot, which overstates
// depth by up to a third when that trade was a buy at this limit. If audits
// show it matters, track spot through the tape instead.
pub const MAX_REFERENCE_SHARE: f64 = 0.25;
/// A constant-product pool's measured depth is trusted within this factor
/// of its quote side, either way.
pub const CONSTANT_PRODUCT_BOUND: f64 = 2.0;
/// No pool is taken to be deeper than this many times its quote side.
pub const CONCENTRATED_BOUND: f64 = 25.0;
/// An estimate passes an audit within this factor of the aggregator.
pub const AUDIT_FACTOR: f64 = 2.0;

pub const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
pub const USDT: &str = "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB";
pub const WSOL: &str = "So11111111111111111111111111111111111111112";

/// The quote tokens a pool may be priced in.
pub fn is_quote(mint: &str) -> bool {
    matches!(mint, USDC | USDT | WSOL)
}

/// Share of a constant-product pool's quote reserve a seller receives
/// before spot has fallen by `impact_bps`: `1 - sqrt(1 - impact)`.
pub fn impact_fraction(impact_bps: u16) -> f64 {
    1.0 - (1.0 - f64::from(impact_bps.min(10_000)) / 10_000.0).sqrt()
}

/// The execution impact an aggregator reports for a sale that moves spot
/// by `impact_bps`, as a fraction. In a constant-product pool the average
/// price of a sale is the geometric mean of spot before and after, so this
/// is the same number as [`impact_fraction`]: 1.005% for a 2% fall.
pub fn execution_impact(impact_bps: u16) -> f64 {
    impact_fraction(impact_bps)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Side {
    Buy,
    Sell,
}

/// One trade of a pool, as a trade feed reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trade {
    /// Unix seconds.
    pub time: u64,
    /// Of the token: a sell pays the seller in the quote token.
    pub side: Side,
    /// Dollars that changed hands.
    pub usd: f64,
    /// The token's price in dollars at which the trade executed.
    pub price_usd: f64,
}

/// One sell with the price it is measured against.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sell {
    /// Dollars the seller received.
    pub usd_out: f64,
    /// The pool's price just before the sell.
    pub price_before: f64,
    /// The average price the sell executed at.
    pub price_executed: f64,
}

impl Sell {
    /// How far below the price before it the sell executed, as a fraction.
    pub fn execution_impact(&self) -> f64 {
        1.0 - self.price_executed / self.price_before
    }

    /// The quote reserve of the constant-product pool that would have paid
    /// this: `usd_out / execution_impact`. `None` for a sell that teaches
    /// nothing (too small a move to see, or one that emptied a range).
    pub fn depth(&self) -> Option<f64> {
        let impact = self.execution_impact();
        if !(self.usd_out > 0.0 && (MIN_EXECUTION_IMPACT..=MAX_EXECUTION_IMPACT).contains(&impact))
        {
            return None;
        }
        Some(self.usd_out / impact).filter(|depth| depth.is_finite())
    }
}

/// The sells among `trades`, each against the execution price of the trade
/// just before it. A trade feed has no "price before": the last execution
/// price stands in for it, and only where that trade was at most
/// [`MAX_REFERENCE_SHARE`] of the sell, so that its own impact on the pool
/// is small next to what is being measured. `trades` in any order.
pub fn sells_from_trades(trades: &[Trade]) -> Vec<Sell> {
    let mut ordered: Vec<&Trade> = trades
        .iter()
        .filter(|t| {
            t.usd > 0.0 && t.price_usd > 0.0 && t.usd.is_finite() && t.price_usd.is_finite()
        })
        .collect();
    ordered.sort_by_key(|trade| trade.time);
    ordered
        .windows(2)
        .filter(|pair| {
            pair[1].side == Side::Sell && pair[0].usd <= pair[1].usd * MAX_REFERENCE_SHARE
        })
        .map(|pair| Sell {
            usd_out: pair[1].usd,
            price_before: pair[0].price_usd,
            price_executed: pair[1].price_usd,
        })
        .collect()
}

/// The quote reserve a pool behaves as if it had, measured from its sells:
/// the median of [`Sell::depth`] over the [`MEASURE_SAMPLES`] largest
/// usable sells, with how many went into it. `None` with fewer than
/// [`MEASURE_MIN_SELLS`].
pub fn measured_depth(sells: &[Sell]) -> Option<(f64, usize)> {
    let mut usable: Vec<(f64, f64)> = sells
        .iter()
        .filter_map(|sell| Some((sell.usd_out, sell.depth()?)))
        .collect();
    if usable.len() < MEASURE_MIN_SELLS {
        return None;
    }
    usable.sort_by(|a, b| b.0.total_cmp(&a.0));
    usable.truncate(MEASURE_SAMPLES);
    let mut depths: Vec<f64> = usable.into_iter().map(|(_, depth)| depth).collect();
    depths.sort_by(f64::total_cmp);
    let mid = depths.len() / 2;
    let median = if depths.len() % 2 == 1 {
        depths[mid]
    } else {
        (depths[mid - 1] + depths[mid]) / 2.0
    };
    Some((median, depths.len()))
}

/// What the depth method needs to know about a pool.
#[derive(Clone, Debug, PartialEq)]
pub struct Pool {
    pub address: String,
    /// Whirlpool, CLMM, DLMM and the like: anything that is not `x * y = k`
    /// over the whole price range.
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
    /// Recent sells, any order ([`sells_from_trades`]).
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
    /// Not a constant-product pool, and too few usable sells to measure.
    Unmeasured,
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

/// Where a pool's depth came from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Method {
    /// The median of this many sells.
    Measured { sells: usize },
    /// Measured, but outside the sanity bound, which was used instead.
    Bounded { sells: usize, measured_usd: f64 },
    /// A constant-product pool with too few sells: its quote side.
    Composition,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PoolSellable {
    pub address: String,
    /// Quote-side dollars older than [`SEASONING_HOURS`].
    pub seasoned_usd: f64,
    /// The seasoned quote reserve the pool behaves as if it had.
    pub depth_usd: f64,
    pub method: Method,
    pub usd: f64,
}

/// One pool's depth: measured where it can be, inside the composition
/// bound, with unseasoned liquidity taken out in proportion.
pub fn pool_depth(pool: &Pool) -> Result<(f64, f64, Method), Ineligible> {
    let seasoned = seasoned_quote(pool)?;
    // `seasoned_quote` passed, so the quote side is a positive number.
    let share = seasoned / pool.quote_usd.unwrap_or(seasoned);
    let (depth, method) = match measured_depth(&pool.sells) {
        Some((measured, sells)) => {
            let measured = measured * share;
            let (low, high) = if pool.concentrated {
                (0.0, seasoned * CONCENTRATED_BOUND)
            } else {
                (
                    seasoned / CONSTANT_PRODUCT_BOUND,
                    seasoned * CONSTANT_PRODUCT_BOUND,
                )
            };
            if pool.concentrated && measured > high {
                (
                    high,
                    Method::Bounded {
                        sells,
                        measured_usd: measured,
                    },
                )
            } else if !pool.concentrated && !(low..=high).contains(&measured) {
                // The formula is exact for this pool: disbelieve the sells.
                (
                    seasoned,
                    Method::Bounded {
                        sells,
                        measured_usd: measured,
                    },
                )
            } else {
                (measured, Method::Measured { sells })
            }
        }
        None if pool.concentrated => return Err(Ineligible::Unmeasured),
        None => (seasoned, Method::Composition),
    };
    Ok((seasoned, depth, method))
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
        match pool_depth(pool) {
            Ok((seasoned_usd, depth_usd, method)) => out.pools.push(PoolSellable {
                address: pool.address.clone(),
                seasoned_usd,
                depth_usd,
                method,
                usd: depth_usd * fraction,
            }),
            Err(reason) => out.skipped.push((pool.address.clone(), reason)),
        }
    }
    out.pools.sort_by(|a, b| b.usd.total_cmp(&a.usd));
    out.extra_pools = out.pools.len().saturating_sub(MAX_POOLS);
    out.pools.truncate(MAX_POOLS);
    // An empty sum of floats is -0.0; adding zero makes it a plain 0.
    out.usd = out.pools.iter().map(|pool| pool.usd).sum::<f64>() + 0.0;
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

/// One aggregator quote for selling the token: what it would pay and the
/// price impact it reports (average execution against the starting price).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quote {
    pub usd_out: f64,
    /// A fraction: 0.0101 for 1.01%.
    pub execution_impact: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Audit {
    /// What the aggregator pays at the estimate's impact.
    pub quoted_usd: f64,
    /// `quoted_usd / estimate`.
    pub ratio: f64,
    /// Within [`AUDIT_FACTOR`] either way.
    pub within: bool,
}

/// Compares a sellable value estimated at `impact_bps` with an aggregator's
/// quotes for the same token at a few sizes.
///
/// The quotes are read at the execution impact that corresponds to
/// `impact_bps` ([`execution_impact`]), interpolating between the two
/// quotes around it. With quotes on one side only, the nearest is scaled
/// in proportion if it is within a factor of 2 of the target impact;
/// further away there is nothing to compare with and the answer is `None`.
pub fn audit(estimate_usd: f64, impact_bps: u16, quotes: &[Quote]) -> Option<Audit> {
    let target = execution_impact(impact_bps);
    if !(estimate_usd > 0.0 && target > 0.0) {
        return None;
    }
    let mut usable: Vec<Quote> = quotes
        .iter()
        .copied()
        .filter(|q| q.usd_out > 0.0 && q.execution_impact > 0.0 && q.usd_out.is_finite())
        .collect();
    usable.sort_by(|a, b| a.execution_impact.total_cmp(&b.execution_impact));
    let above = usable.iter().position(|q| q.execution_impact >= target);
    let quoted_usd = match above {
        Some(0) | None => {
            let nearest = if above.is_some() {
                usable.first()?
            } else {
                usable.last()?
            };
            let off = nearest.execution_impact / target;
            if !(0.5..=2.0).contains(&off) {
                return None;
            }
            nearest.usd_out / off
        }
        Some(i) => {
            let (low, high) = (usable[i - 1], usable[i]);
            let t =
                (target - low.execution_impact) / (high.execution_impact - low.execution_impact);
            low.usd_out + t * (high.usd_out - low.usd_out)
        }
    };
    let ratio = quoted_usd / estimate_usd;
    Some(Audit {
        quoted_usd,
        ratio,
        within: (1.0 / AUDIT_FACTOR..=AUDIT_FACTOR).contains(&ratio),
    })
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

    /// A constant-product pool: `x` tokens against `y` dollars.
    #[derive(Clone, Copy)]
    struct Amm {
        x: f64,
        y: f64,
    }

    impl Amm {
        fn spot(&self) -> f64 {
            self.y / self.x
        }
        /// Sells tokens for `usd` dollars and returns the sell as a trade
        /// feed would show it next to the spot price before.
        fn sell(&mut self, usd: f64) -> Sell {
            let before = self.spot();
            let dx = self.x * usd / (self.y - usd);
            self.x += dx;
            self.y -= usd;
            Sell {
                usd_out: usd,
                price_before: before,
                price_executed: usd / dx,
            }
        }
        fn buy(&mut self, usd: f64) -> f64 {
            let dx = self.x * usd / (self.y + usd);
            self.x -= dx;
            self.y += usd;
            usd / dx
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
    fn one_sell_measures_the_quote_reserve_exactly() {
        // u = Y * e: any size of sell into any constant-product pool.
        for (x, y) in [(1_000_000.0, 50_000.0), (3.0e12, 812_345.0), (40.0, 9.0e6)] {
            for share in [0.001, 0.01, 0.1, 0.3] {
                let mut amm = Amm { x, y };
                let sell = amm.sell(y * share);
                assert!(close(sell.depth().unwrap(), y, 1e-9), "{x} {y} {share}");
                // Spot fell by 1 - (1 - e)^2: the two definitions of impact.
                let e = sell.execution_impact();
                assert!(close(amm.spot() / (y / x), (1.0 - e) * (1.0 - e), 1e-9));
            }
        }
        // And a 2% fall of spot is a 1.005% execution impact.
        let mut amm = Amm { x: 1e6, y: 1e5 };
        let sell = amm.sell(1e5 * impact_fraction(200));
        assert!(close(amm.spot(), 0.1 * 0.98, 1e-9));
        assert!(close(sell.execution_impact(), execution_impact(200), 1e-9));
    }

    #[test]
    fn a_sell_that_teaches_nothing_is_not_a_measurement() {
        let sell = |usd_out, price_executed| Sell {
            usd_out,
            price_before: 1.0,
            price_executed,
        };
        assert!(sell(100.0, 0.99).depth().is_some());
        // The price did not fall, or fell by less than can be seen.
        assert_eq!(sell(100.0, 1.01).depth(), None);
        assert_eq!(sell(100.0, 1.0).depth(), None);
        assert_eq!(sell(100.0, 0.9996).depth(), None);
        // (0.9995 itself is not exactly 0.05% below 1 in floating point.)
        assert!(sell(100.0, 0.9994).depth().is_some());
        // It emptied a range.
        assert_eq!(sell(100.0, 0.49).depth(), None);
        // Nothing was paid, or the numbers are not numbers.
        assert_eq!(sell(0.0, 0.99).depth(), None);
        assert_eq!(sell(f64::NAN, 0.99).depth(), None);
        assert_eq!(sell(100.0, f64::NAN).depth(), None);
    }

    /// `count` sells of rising size into a pool that behaves like a
    /// constant-product pool with quote reserve `depth`. The pool is
    /// restored between sells, as arbitrage does.
    fn sells_into(depth: f64, count: usize) -> Vec<Sell> {
        (1..=count)
            .map(|i| {
                Amm {
                    x: depth / 2.0,
                    y: depth,
                }
                .sell(depth * 0.001 * i as f64)
            })
            .collect()
    }

    #[test]
    fn depth_is_the_median_of_the_largest_sells() {
        let (depth, used) = measured_depth(&sells_into(300_000.0, 12)).unwrap();
        assert!(close(depth, 300_000.0, 1e-9));
        assert_eq!(used, 12);
        // Four sells are not a measurement; five are.
        assert_eq!(measured_depth(&sells_into(300_000.0, 4)), None);
        assert!(measured_depth(&sells_into(300_000.0, 5)).is_some());
        // Unusable sells do not count towards the five.
        let mut few = sells_into(300_000.0, 5);
        few[0].price_executed = few[0].price_before;
        assert_eq!(measured_depth(&few), None);

        // Only the twenty largest count: forty small sells into a much
        // shallower pool do not move the median.
        let mut mixed: Vec<Sell> = sells_into(300_000.0, 20)
            .into_iter()
            .map(|mut sell| {
                sell.usd_out *= 10.0;
                sell
            })
            .collect();
        let large = measured_depth(&mixed).unwrap();
        mixed.extend(sells_into(1_000.0, 40));
        assert_eq!(measured_depth(&mixed), Some(large));
        assert_eq!(large.1, MEASURE_SAMPLES);

        // A median: two wild sells among seven do not move it.
        let mut noisy = sells_into(300_000.0, 7);
        noisy[0].usd_out *= 50.0;
        noisy[6].usd_out /= 50.0;
        let (depth, _) = measured_depth(&noisy).unwrap();
        assert!(close(depth, 300_000.0, 1e-9), "{depth}");
    }

    #[test]
    fn a_plain_pool_is_worth_its_quote_side_times_the_fraction() {
        let value = sellable_value(&[pool(400_000.0)], 200);
        assert!(close(value.usd, 4_020.20, 1e-5), "{}", value.usd);
        assert_eq!(value.pools[0].method, Method::Composition);
        // Deeper impact, more dollars.
        assert!(sellable_value(&[pool(400_000.0)], 500).usd > value.usd);
        // Its own sells measure the same thing.
        let traded = Pool {
            sells: sells_into(400_000.0, 10),
            ..pool(400_000.0)
        };
        let measured = sellable_value(&[traded], 200);
        assert!(close(measured.usd, value.usd, 1e-9));
        assert_eq!(measured.pools[0].method, Method::Measured { sells: 10 });
    }

    #[test]
    fn a_concentrated_pool_is_worth_what_its_sells_show() {
        // $200k on the quote side, concentrated so that it trades like a
        // constant-product pool of $1.6M: the composition formula would be
        // 8 times too low.
        let deep = Pool {
            concentrated: true,
            sells: sells_into(1_600_000.0, 20),
            ..pool(200_000.0)
        };
        let value = sellable_value(std::slice::from_ref(&deep), 200);
        assert!(close(value.usd, 1_600_000.0 * impact_fraction(200), 1e-9));
        assert_eq!(value.pools[0].method, Method::Measured { sells: 20 });
        assert!(close(value.pools[0].depth_usd, 1_600_000.0, 1e-9));

        // A bin pool whose quote liquidity sits far below the price: $500k
        // by composition, but a sell meets only $5k of it. The formula
        // would be 100 times too high.
        let hollow = Pool {
            concentrated: true,
            sells: sells_into(5_000.0, 20),
            ..pool(500_000.0)
        };
        let value = sellable_value(&[hollow], 200);
        assert!(close(value.usd, 5_000.0 * impact_fraction(200), 1e-9));
    }

    #[test]
    fn an_unmeasured_concentrated_pool_does_not_count() {
        let quiet = Pool {
            concentrated: true,
            sells: sells_into(1_600_000.0, 4),
            ..pool(200_000.0)
        };
        let value = sellable_value(std::slice::from_ref(&quiet), 200);
        assert_eq!((value.usd, value.pools.len()), (0.0, 0));
        assert!(value.usd.is_sign_positive(), "zero, not minus zero");
        assert_eq!(
            value.skipped,
            [("pool".to_string(), Ineligible::Unmeasured)]
        );
        // The same pool as constant product falls back to its composition.
        let plain = Pool {
            concentrated: false,
            ..quiet
        };
        assert_eq!(
            sellable_value(&[plain], 200).pools[0].method,
            Method::Composition
        );
    }

    #[test]
    fn composition_bounds_what_a_measurement_may_say() {
        // A concentrated pool is never taken to be more than 25 times its
        // quote side deep, whatever a few sells suggest.
        let wild = Pool {
            concentrated: true,
            sells: sells_into(9.0e9, 10),
            ..pool(100_000.0)
        };
        let value = sellable_value(&[wild], 200);
        assert!(close(value.usd, 2_500_000.0 * impact_fraction(200), 1e-9));
        assert!(matches!(
            value.pools[0].method,
            Method::Bounded { sells: 10, .. }
        ));
        // At the bound itself it stands.
        let edge = Pool {
            concentrated: true,
            sells: sells_into(2_500_000.0, 10),
            ..pool(100_000.0)
        };
        assert!(matches!(
            sellable_value(&[edge], 200).pools[0].method,
            Method::Measured { .. }
        ));

        // The formula is exact for a constant-product pool: sells that
        // disagree by more than 2 times either way are disbelieved.
        for (measured, believed) in [
            (100_000.0, true),
            (199_000.0, true),
            (201_000.0, false),
            (50_500.0, true),
            (49_000.0, false),
        ] {
            let traded = Pool {
                sells: sells_into(measured, 10),
                ..pool(100_000.0)
            };
            let value = sellable_value(&[traded], 200);
            let depth = if believed { measured } else { 100_000.0 };
            assert!(close(value.pools[0].depth_usd, depth, 1e-9), "{measured}");
            assert_eq!(
                matches!(value.pools[0].method, Method::Measured { .. }),
                believed,
                "{measured}"
            );
        }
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

        // A measured pool loses the same share: three quarters of its
        // quote side is three days old or less.
        let deep = Pool {
            concentrated: true,
            recent_adds_usd: 150_000.0,
            sells: sells_into(1_600_000.0, 20),
            ..pool(200_000.0)
        };
        let value = sellable_value(&[deep], 200);
        assert!(close(value.pools[0].seasoned_usd, 50_000.0, 1e-12));
        assert!(close(value.pools[0].depth_usd, 400_000.0, 1e-9));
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
            assert_eq!(sellable_value(&[pool], 200).usd, 0.0);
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

    #[test]
    fn sells_are_paired_with_the_small_trade_before_them() {
        let trade = |time, side, usd, price_usd| Trade {
            time,
            side,
            usd,
            price_usd,
        };
        let trades = [
            // Out of order on purpose.
            trade(30, Side::Sell, 1_000.0, 0.990),
            trade(10, Side::Buy, 40.0, 1.000),
            trade(20, Side::Buy, 250.0, 1.001),
            // A sell after a trade of more than a quarter of its size: the
            // price before it is not known well enough.
            trade(40, Side::Sell, 2_000.0, 0.970),
            trade(50, Side::Buy, 10.0, 0.975),
            trade(60, Side::Sell, 800.0, 0.968),
            // Buys are never measurements; broken rows are dropped.
            trade(70, Side::Buy, 5_000.0, 1.010),
            trade(80, Side::Sell, 0.0, 1.0),
            trade(90, Side::Sell, 30_000.0, f64::NAN),
        ];
        assert_eq!(
            sells_from_trades(&trades),
            [
                Sell {
                    usd_out: 1_000.0,
                    price_before: 1.001,
                    price_executed: 0.990
                },
                Sell {
                    usd_out: 800.0,
                    price_before: 0.975,
                    price_executed: 0.968
                },
            ]
        );
        assert!(sells_from_trades(&[]).is_empty());
    }

    /// A trade tape: small buys restore the pool, then a sell, the way a
    /// real pool trades. Returns the tape and the pool's true quote side.
    fn tape(quote: f64, sells: usize) -> Vec<Trade> {
        let mut amm = Amm {
            x: quote * 3.0,
            y: quote,
        };
        let mut trades = vec![];
        let mut time = 1_000;
        for i in 1..=sells {
            let size = quote * 0.002 * i as f64;
            // Arbitrage buys the pool back in pieces a tenth the size.
            for _ in 0..10 {
                time += 7;
                let price = amm.buy(size / 10.0);
                trades.push(Trade {
                    time,
                    side: Side::Buy,
                    usd: size / 10.0,
                    price_usd: price,
                });
            }
            time += 7;
            let sell = amm.sell(size);
            trades.push(Trade {
                time,
                side: Side::Sell,
                usd: size,
                price_usd: sell.price_executed,
            });
        }
        trades
    }

    #[test]
    fn a_trade_tape_recovers_the_depth_within_the_reference_error() {
        // The price before each sell is the last small buy's execution
        // price. That buy was a tenth of the sell, so the price it stands
        // in for is about a tenth of the sell's own impact too low and the
        // depth comes out some 12% too high: far inside the 2 times an
        // estimate is held to. (At the size limit of a quarter the same
        // error is a third.)
        for quote in [80_000.0, 2_500_000.0] {
            let sells = sells_from_trades(&tape(quote, 12));
            assert_eq!(sells.len(), 12);
            let (depth, used) = measured_depth(&sells).unwrap();
            assert_eq!(used, 12);
            assert!(depth > quote, "the bias is upward: {depth}");
            assert!(close(depth, quote, 0.15), "{depth} against {quote}");
        }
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

    /// What an aggregator would quote for selling into a constant-product
    /// pool of quote side `y`, at a few sizes.
    fn quotes(y: f64, impacts: &[f64]) -> Vec<Quote> {
        impacts
            .iter()
            .map(|e| Quote {
                usd_out: y * e,
                execution_impact: *e,
            })
            .collect()
    }

    #[test]
    fn an_audit_reads_the_aggregator_at_the_same_impact() {
        let y = 400_000.0;
        let estimate = sellable_value(&[pool(y)], 200).usd;
        // Quotes around the target (1.005% execution for a 2% fall).
        let audit_ = audit(estimate, 200, &quotes(y, &[0.002, 0.005, 0.02, 0.05])).unwrap();
        assert!(close(audit_.ratio, 1.0, 1e-9), "{audit_:?}");
        assert!(audit_.within);
        assert!(close(audit_.quoted_usd, estimate, 1e-9));
        // The order of the quotes does not matter.
        let shuffled = audit(estimate, 200, &quotes(y, &[0.05, 0.002, 0.02, 0.005])).unwrap();
        assert!(close(shuffled.ratio, 1.0, 1e-9));
        // One quote near the target is scaled to it.
        let near = audit(estimate, 200, &quotes(y, &[0.02])).unwrap();
        assert!(close(near.ratio, 1.0, 1e-9));
        let near = audit(estimate, 200, &quotes(y, &[0.0051])).unwrap();
        assert!(close(near.ratio, 1.0, 1e-9));

        // Reading the aggregator at its reported 2% instead of at the
        // matching 1.005% is the definition mismatch M0 found: it alone
        // makes a correct estimate look 2 times too low.
        let mismatch = quotes(y, &[0.02])[0].usd_out / estimate;
        assert!(close(mismatch, 1.99, 1e-3), "{mismatch}");
    }

    #[test]
    fn an_audit_fails_an_estimate_that_is_off_by_more_than_two() {
        let truth = quotes(1_000_000.0, &[0.005, 0.02]);
        let fair = 1_000_000.0 * impact_fraction(200);
        for (estimate, within) in [
            (fair, true),
            (fair * 1.99, true),
            (fair * 2.01, false),
            (fair / 1.99, true),
            (fair / 2.01, false),
            // The composition formula on a concentrated pool: 8 times low.
            (fair / 8.0, false),
            // And on a hollow bin pool: 100 times high.
            (fair * 100.0, false),
        ] {
            let result = audit(estimate, 200, &truth).unwrap();
            assert_eq!(result.within, within, "{estimate}: {result:?}");
            assert!(close(result.ratio, fair / estimate, 1e-9));
        }
    }

    #[test]
    fn an_audit_needs_a_quote_near_the_target() {
        let estimate = 1_000.0;
        assert_eq!(audit(estimate, 200, &[]), None);
        // Only quotes far below, or far above, the target impact.
        assert_eq!(audit(estimate, 200, &quotes(1e6, &[0.001, 0.004])), None);
        assert_eq!(audit(estimate, 200, &quotes(1e6, &[0.03, 0.2])), None);
        // Within a factor of 2 they are used.
        assert!(audit(estimate, 200, &quotes(1e6, &[0.001, 0.0051])).is_some());
        assert!(audit(estimate, 200, &quotes(1e6, &[0.02, 0.2])).is_some());
        // Broken quotes and estimates are not compared.
        let broken = [Quote {
            usd_out: f64::NAN,
            execution_impact: 0.01,
        }];
        assert_eq!(audit(estimate, 200, &broken), None);
        assert_eq!(audit(0.0, 200, &quotes(1e6, &[0.01])), None);
        assert_eq!(audit(f64::NAN, 200, &quotes(1e6, &[0.01])), None);
    }
}
