//! Sellable value: the dollars a holder would receive selling a token into
//! its seasoned pools before the pool price has fallen by `impact`.
//!
//! **One definition of impact, used everywhere:** the fall of a pool's spot
//! price from before the sale to after it. An aggregator reports something
//! else, the average execution price against the starting price, which for
//! the same sale is about half as much; [`execution_impact`] converts.
//!
//! **Version 3** (10 Dec 2026, after the first audit on live data):
//!
//! 1. A constant-product pool (`x * y = k` over the whole range) is worth
//!    its quote side times `1 - sqrt(1 - impact)`: the formula is exact.
//!    Its trades are not needed.
//! 2. Any other pool (concentrated liquidity, bins) is measured from its
//!    recent trades, because its composition says nothing about where in
//!    the price range the liquidity sits. In a pool that is locally
//!    constant product with quote reserve `Y`, every trade of `s` dollars
//!    (positive a buy, negative a sell) executes at `S (1 + s / Y)` against
//!    spot `S`, plus a fee in the direction of the trade, and moves spot to
//!    `S (1 + s / Y)^2`. So the change between two consecutive execution
//!    prices is `(s_k + s_k-1) / Y` plus a fee bounce when the side
//!    changes. [`regressed_depth`] fits `1 / Y` and the bounce over the
//!    whole tape ([`Measure::Regression`]).
//! 3. A measurement is capped at 25 times the quote side; a pool that
//!    cannot be measured is not counted.
//!
//! **Version 4** (11 Dec 2026): a concentrated pool whose liquidity can be
//! read from chain (Orca Whirlpools and Raydium CLMM, walked tick by tick,
//! and Meteora DLMM pairs, bin by bin, in `depthmarkd`'s `onchain`) is worth
//! what that liquidity pays a seller from the current price down to the
//! impact ([`Pool::walked_depth_usd`], [`Measure::Chain`]). Its trades are
//! needed only where the chain cannot be read; there the regression stands.
//!
//! The first measurement ([`Measure::Median`], round 1) took each sell
//! against the execution price of the trade before it. After a buy that
//! price sits a whole fee above the sell's for no movement of the pool at
//! all, so a sale of a few hundred dollars looked like a 0.5% move: on the
//! first live audit it measured constant-product pools at a median of 4%
//! of their known depth. [`Measure::Pairs`] (a sell against a sell just
//! before it) removes the bounce by construction. Both are kept so the
//! audit can show what each says; `docs/depth-audit.md` has the numbers.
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
/// No pool is taken to be deeper than this many times its quote side.
pub const CONCENTRATED_BOUND: f64 = 25.0;
/// The regression needs at least this many price changes...
pub const MIN_TAPE: usize = 30;
/// ...and an impact at least this many standard errors above zero.
pub const MIN_T: f64 = 2.0;
/// A change of more than this (in log terms) between two trades is a
/// broken print, not a measurement.
pub const MAX_TICK: f64 = 0.2;
/// How concentrated pools are measured.
pub const MEASURE: Measure = Measure::Chain;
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
    median_of_largest(
        sells
            .iter()
            .filter_map(|sell| Some((sell.usd_out, sell.depth()?)))
            .collect(),
    )
}

/// The median depth over the [`MEASURE_SAMPLES`] largest `(size, depth)`
/// measurements, with how many went into it; `None` under
/// [`MEASURE_MIN_SELLS`].
fn median_of_largest(mut usable: Vec<(f64, f64)>) -> Option<(f64, usize)> {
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

/// The usable trades of a tape in time order; equal times keep the order
/// they came in, which is the only record of their sequence.
fn in_order(tape: &[Trade]) -> Vec<&Trade> {
    let mut ordered: Vec<&Trade> = tape
        .iter()
        .filter(|t| {
            t.usd > 0.0 && t.price_usd > 0.0 && t.usd.is_finite() && t.price_usd.is_finite()
        })
        .collect();
    ordered.sort_by_key(|trade| trade.time);
    ordered
}

/// [`Measure::Pairs`]: each sell against a sell just before it. Two sells
/// in a row pay the same fee, so the bounce cancels, and the second
/// executes `(u_k + u_k-1) / Y` below the first: one measurement of `Y`
/// per pair. The median over the largest pairs, as [`measured_depth`].
pub fn paired_depth(tape: &[Trade]) -> Option<(f64, usize)> {
    let ordered = in_order(tape);
    median_of_largest(
        ordered
            .windows(2)
            .filter(|pair| pair[0].side == Side::Sell && pair[1].side == Side::Sell)
            .filter_map(|pair| {
                let size = pair[0].usd + pair[1].usd;
                let impact = 1.0 - pair[1].price_usd / pair[0].price_usd;
                (MIN_EXECUTION_IMPACT..=MAX_EXECUTION_IMPACT)
                    .contains(&impact)
                    .then_some((size, size / impact))
            })
            .collect(),
    )
}

/// What [`regressed_depth`] found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fit {
    /// The quote reserve the pool trades like, in dollars.
    pub depth: f64,
    /// Price changes the fit used.
    pub changes: usize,
    /// Half the gap between a buy's and a sell's execution at the same
    /// spot: the fee, as a fraction.
    pub bounce: f64,
    /// The impact's distance from zero in standard errors.
    pub t: f64,
}

/// [`Measure::Regression`]: every change between consecutive execution
/// prices, `ln(P_k / P_k-1)`, regressed on the two trades around it,
/// `s_k + s_k-1` (dollars, positive a buy), and on the change of side,
/// `d_k - d_k-1` (the fee bounce), with an intercept for drift. The slope
/// on dollars is `1 / Y`.
///
/// `None` with fewer than [`MIN_TAPE`] changes, when nothing separates the
/// two effects, or when the impact is not [`MIN_T`] standard errors above
/// zero (which also refuses a slope of zero or below): a pool that cannot
/// be measured is not guessed at.
pub fn regressed_depth(tape: &[Trade]) -> Option<Fit> {
    fit_tape(tape).filter(|fit| fit.t >= MIN_T)
}

/// The least-squares fit behind [`regressed_depth`], before it is judged:
/// `depth` is `1 / slope` whatever its sign, `t` the slope over its
/// standard error. `None` with fewer than [`MIN_TAPE`] changes or when
/// nothing separates the two effects.
pub fn fit_tape(tape: &[Trade]) -> Option<Fit> {
    let ordered = in_order(tape);
    let signed = |t: &Trade| if t.side == Side::Buy { t.usd } else { -t.usd };
    let sign = |t: &Trade| if t.side == Side::Buy { 1.0 } else { -1.0 };
    let rows: Vec<[f64; 3]> = ordered
        .windows(2)
        .filter_map(|pair| {
            let change = (pair[1].price_usd / pair[0].price_usd).ln();
            (change.abs() <= MAX_TICK).then(|| {
                [
                    signed(pair[1]) + signed(pair[0]),
                    sign(pair[1]) - sign(pair[0]),
                    change,
                ]
            })
        })
        .collect();
    let n = rows.len();
    if n < MIN_TAPE {
        return None;
    }
    let mean = |i: usize| rows.iter().map(|row| row[i]).sum::<f64>() / n as f64;
    let means = [mean(0), mean(1), mean(2)];
    let (mut xx, mut zz, mut xz, mut xr, mut zr) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for row in &rows {
        let (x, z, r) = (row[0] - means[0], row[1] - means[1], row[2] - means[2]);
        xx += x * x;
        zz += z * z;
        xz += x * z;
        xr += x * r;
        zr += z * r;
    }
    // A tape on one side only has no bounce to separate: fit the slope alone.
    let one_sided = zz <= f64::EPSILON * n as f64;
    let det = xx * zz - xz * xz;
    let (slope, bounce, dof) = if one_sided {
        if !xx.is_finite() || xx <= 0.0 {
            return None;
        }
        (xr / xx, 0.0, n - 2)
    } else {
        if !det.is_finite() || det <= 0.0 {
            return None;
        }
        ((zz * xr - xz * zr) / det, (xx * zr - xz * xr) / det, n - 3)
    };
    let squared: f64 = rows
        .iter()
        .map(|row| {
            let residual =
                (row[2] - means[2]) - slope * (row[0] - means[0]) - bounce * (row[1] - means[1]);
            residual * residual
        })
        .sum();
    let variance = squared / dof as f64;
    let error = if one_sided {
        (variance / xx).sqrt()
    } else {
        (variance * zz / det).sqrt()
    };
    let t = if error > 0.0 {
        slope / error
    } else {
        f64::INFINITY * slope.signum()
    };
    Some(Fit {
        depth: 1.0 / slope,
        changes: n,
        bounce,
        t,
    })
}

/// How a concentrated pool's depth is read from its trades.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Measure {
    /// No measurement: the quote side, as for a constant-product pool. The
    /// first version of the method, kept only for the audit's comparison.
    Composition,
    /// Round 1: the median over the largest sells of `u / e`, each against
    /// the trade before it ([`measured_depth`]).
    Median,
    /// Each sell against a sell just before it ([`paired_depth`]).
    Pairs,
    /// The regression over the whole tape ([`regressed_depth`]).
    Regression,
    /// The pool's liquidity on chain, walked ([`Pool::walked_depth_usd`]);
    /// the regression where the chain was not read.
    Chain,
}

impl Measure {
    pub const ALL: [Measure; 5] = [
        Measure::Composition,
        Measure::Median,
        Measure::Pairs,
        Measure::Regression,
        Measure::Chain,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Measure::Composition => "composition",
            Measure::Median => "median",
            Measure::Pairs => "pairs",
            Measure::Regression => "regression",
            Measure::Chain => "chain",
        }
    }

    /// The depth `tape` shows, with how many measurements went into it.
    /// `None` for [`Measure::Composition`], which does not read trades;
    /// [`Measure::Chain`] reads a tape as the regression does.
    pub fn depth(self, tape: &[Trade]) -> Option<(f64, usize)> {
        match self {
            Measure::Composition => None,
            Measure::Median => measured_depth(&sells_from_trades(tape)),
            Measure::Pairs => paired_depth(tape),
            Measure::Regression | Measure::Chain => {
                regressed_depth(tape).map(|fit| (fit.depth, fit.changes))
            }
        }
    }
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
    /// The pool's recent trades of the token, oldest first (ties keep
    /// their order).
    pub tape: Vec<Trade>,
    /// What the pool's liquidity on chain pays a seller before spot falls
    /// by the impact it was walked to, as the quote reserve of a
    /// constant-product pool that would pay the same (the dollars divided
    /// by [`impact_fraction`]). Exact at that impact only. `None` when not
    /// read.
    pub walked_depth_usd: Option<f64>,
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
    /// Not a constant-product pool, and its trades do not measure a depth.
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
    /// Measured from this many trades (or pairs, or sells: see [`Measure`]).
    Measured { trades: usize },
    /// Measured above the bound, which was used instead.
    Bounded { trades: usize, measured_usd: f64 },
    /// Its quote side: a constant-product pool, where the formula is exact.
    Composition,
    /// Its liquidity on chain, walked: exact for the pool as it stood.
    Walked,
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

/// One pool's depth: its quote side for a constant-product pool, walked on
/// chain or measured from its trades for any other ([`MEASURE`]), with
/// unseasoned liquidity taken out in proportion.
pub fn pool_depth(pool: &Pool) -> Result<(f64, f64, Method), Ineligible> {
    pool_depth_with(pool, MEASURE)
}

/// [`pool_depth`] with concentrated pools read by `how`.
pub fn pool_depth_with(pool: &Pool, how: Measure) -> Result<(f64, f64, Method), Ineligible> {
    let seasoned = seasoned_quote(pool)?;
    if !pool.concentrated || how == Measure::Composition {
        return Ok((seasoned, seasoned, Method::Composition));
    }
    // `seasoned_quote` passed, so the quote side is a positive number.
    let share = seasoned / pool.quote_usd.unwrap_or(seasoned);
    if let (Measure::Chain, Some(walked)) = (how, pool.walked_depth_usd) {
        // Exact for the pool as read: the bound guards against a noisy
        // fit and does not apply. (A walk pays at most the quote side, but
        // all of it within 2% is a reserve about 100 times as large.)
        return Ok((seasoned, walked * share, Method::Walked));
    }
    let (measured, trades) = how.depth(&pool.tape).ok_or(Ineligible::Unmeasured)?;
    let measured = measured * share;
    let high = seasoned * CONCENTRATED_BOUND;
    Ok(if measured > high {
        (
            seasoned,
            high,
            Method::Bounded {
                trades,
                measured_usd: measured,
            },
        )
    } else {
        (seasoned, measured, Method::Measured { trades })
    })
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
    sellable_value_with(pools, impact_bps, MEASURE)
}

/// [`sellable_value`] with concentrated pools read by `how`.
pub fn sellable_value_with(pools: &[Pool], impact_bps: u16, how: Measure) -> Sellable {
    let fraction = impact_fraction(impact_bps);
    let mut out = Sellable::default();
    for pool in pools {
        match pool_depth_with(pool, how) {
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
            tape: vec![],
            walked_depth_usd: None,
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

    /// A pool that trades like a constant-product pool with quote reserve
    /// `depth` (price 0.5) and a 0.25% fee, as a trade feed shows it: a
    /// deterministic mix of buys and sells from 0.01% to 1% of the reserve,
    /// three to a second, oldest first.
    fn traded(depth: f64, count: usize, seed: u64) -> Vec<Trade> {
        traded_sized(depth, count, seed, 0.01)
    }

    /// [`traded`] with trades from a hundredth of `largest` to `largest`,
    /// as fractions of the reserve.
    fn traded_sized(depth: f64, count: usize, seed: u64, largest: f64) -> Vec<Trade> {
        const FEE: f64 = 0.0025;
        let mut amm = Amm {
            x: depth / 0.5,
            y: depth,
        };
        let mut state = seed.max(1);
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        (0..count)
            .map(|i| {
                let buy = next() % 2 == 0;
                let usd = depth * largest / 100.0 * 100f64.powf((next() % 1_000) as f64 / 1_000.0);
                let (side, price_usd) = if buy {
                    (Side::Buy, amm.buy(usd) * (1.0 + FEE))
                } else {
                    (Side::Sell, amm.sell(usd).price_executed * (1.0 - FEE))
                };
                Trade {
                    time: 1_000 + i as u64 / 3,
                    side,
                    usd,
                    price_usd,
                }
            })
            .collect()
    }

    #[test]
    fn the_regression_reads_the_depth_through_the_fee_bounce() {
        for (depth, seed) in [(80_000.0, 7), (2_500_000.0, 11), (40e6, 13)] {
            let tape = traded(depth, 300, seed);
            let fit = regressed_depth(&tape).unwrap();
            assert!(close(fit.depth, depth, 0.1), "{depth}: {fit:?}");
            assert_eq!(fit.changes, 299);
            // The bounce it separates out is the fee.
            assert!(close(fit.bounce, 0.0025, 0.1), "{fit:?}");
            assert!(fit.t > 10.0, "{fit:?}");
            // Pairs of sells see the same depth, the bounce cancelling.
            let (pairs, _) = paired_depth(&tape).unwrap();
            assert!(close(pairs, depth, 0.15), "{depth}: pairs {pairs}");
            // Round 1's median takes a sell after a buy as a whole fee of
            // movement, and a sell after a sell as its own: it always reads
            // the pool too shallow...
            let (median, _) = measured_depth(&sells_from_trades(&tape)).unwrap();
            assert!(median < depth, "{depth}: median {median}");
        }
        // ...and many times too shallow where trades are small next to the
        // pool, as they are in the deep pools of a live sector: here the
        // largest is 0.05% of the reserve, a tenth of the bounce.
        let tape = traded_sized(4e6, 300, 17, 0.0005);
        let fit = regressed_depth(&tape).unwrap();
        assert!(close(fit.depth, 4e6, 0.1), "{fit:?}");
        let (median, _) = measured_depth(&sells_from_trades(&tape)).unwrap();
        assert!(median < 4e6 / 5.0, "median {median}");
    }

    #[test]
    fn the_regression_does_not_guess() {
        let tape = traded(1e6, 300, 5);
        // Too few changes.
        assert!(regressed_depth(&tape[..MIN_TAPE]).is_none());
        assert!(regressed_depth(&tape[..MIN_TAPE + 1]).is_some());
        assert!(regressed_depth(&[]).is_none());
        // Prices that move with nothing the trades did: no impact to see.
        let mut state = 99u64;
        let noise: Vec<Trade> = tape
            .iter()
            .map(|t| {
                state = state
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1);
                let wobble = (state >> 33) as f64 / (1u64 << 31) as f64 - 0.5;
                Trade {
                    price_usd: 0.5 * (1.0 + 0.01 * wobble),
                    ..*t
                }
            })
            .collect();
        assert!(regressed_depth(&noise).is_none());
        // An impact that is there but drowned in noise is not taken: noise
        // on a tape of small trades brings the fit under two standard errors
        // while its slope is still positive, and there it is refused.
        let small = traded_sized(1e6, 300, 5, 0.0005);
        let noisy = |seed: u64, amplitude: f64| -> Vec<Trade> {
            let mut state = seed;
            small
                .iter()
                .map(|t| {
                    state = state
                        .wrapping_mul(6_364_136_223_846_793_005)
                        .wrapping_add(1);
                    let wobble = (state >> 33) as f64 / (1u64 << 31) as f64 - 0.5;
                    Trade {
                        price_usd: t.price_usd * (1.0 + amplitude * wobble),
                        ..*t
                    }
                })
                .collect()
        };
        let weak = (1..40u64)
            .flat_map(|seed| [3e-3, 1e-2, 3e-2].map(|amplitude| noisy(seed, amplitude)))
            .find(|tape| {
                fit_tape(tape).is_some_and(|fit| fit.depth > 0.0 && fit.t > 0.0 && fit.t < MIN_T)
            })
            .expect("a noisy tape whose slope is positive and weak");
        assert!(regressed_depth(&weak).is_none());
        // Prices that rise on sells: not a pool at all.
        let backwards: Vec<Trade> = tape
            .iter()
            .map(|t| Trade {
                side: if t.side == Side::Buy {
                    Side::Sell
                } else {
                    Side::Buy
                },
                ..*t
            })
            .collect();
        assert!(regressed_depth(&backwards).is_none());
        // A broken print is left out, not fitted.
        let mut broken = tape.clone();
        broken[150].price_usd *= 3.0;
        let fit = regressed_depth(&broken).unwrap();
        assert_eq!(fit.changes, 297);
        assert!(close(fit.depth, 1e6, 0.15), "{fit:?}");
        // Sells only: no bounce to separate, the slope alone.
        let mut amm = Amm { x: 2e6, y: 1e6 };
        let dumping: Vec<Trade> = (0..60)
            .map(|i| {
                let usd = 500.0 + 100.0 * ((i * 7) % 10) as f64;
                Trade {
                    time: i,
                    side: Side::Sell,
                    usd,
                    price_usd: amm.sell(usd).price_executed * 0.9975,
                }
            })
            .collect();
        let fit = regressed_depth(&dumping).unwrap();
        assert_eq!(fit.bounce, 0.0);
        // The reserve falls by about 5% over the tape.
        assert!(close(fit.depth, 0.975e6, 0.05), "{fit:?}");
    }

    #[test]
    fn same_second_trades_keep_their_order() {
        // Three trades a second: sorting by time must not reorder them.
        let tape = traded(500_000.0, 300, 3);
        let mut shuffled_within_seconds = tape.clone();
        shuffled_within_seconds.reverse();
        // Reversed whole, then sorted by time: within each second the order
        // is wrong, and the fit is visibly off.
        let good = regressed_depth(&tape).unwrap();
        assert!(close(good.depth, 500_000.0, 0.1));
        let bad = regressed_depth(&shuffled_within_seconds);
        // Seconds in any order, each second's trades in theirs: sorted by
        // time, the tape is whole again.
        let mut seconds: Vec<Vec<Trade>> = vec![];
        for trade in &tape {
            match seconds.last_mut() {
                Some(last) if last[0].time == trade.time => last.push(*trade),
                _ => seconds.push(vec![*trade]),
            }
        }
        seconds.reverse();
        let regrouped: Vec<Trade> = seconds.into_iter().flatten().collect();
        assert_eq!(regressed_depth(&regrouped), Some(good));
        assert!(
            bad.is_none_or(|fit| !close(fit.depth, 500_000.0, 0.1)),
            "{bad:?}"
        );
    }

    #[test]
    fn a_plain_pool_is_worth_its_quote_side_times_the_fraction() {
        let value = sellable_value(&[pool(400_000.0)], 200);
        assert!(close(value.usd, 4_020.20, 1e-5), "{}", value.usd);
        assert_eq!(value.pools[0].method, Method::Composition);
        // Deeper impact, more dollars.
        assert!(sellable_value(&[pool(400_000.0)], 500).usd > value.usd);
        // The formula is exact for it: whatever its trades say, and however
        // they are read, its quote side is what it pays.
        let traded_ = Pool {
            tape: traded(4_000_000.0, 300, 1),
            ..pool(400_000.0)
        };
        for how in Measure::ALL {
            let value_ = sellable_value_with(std::slice::from_ref(&traded_), 200, how);
            assert!(close(value_.usd, value.usd, 1e-12), "{how:?}");
            assert_eq!(value_.pools[0].method, Method::Composition);
        }
    }

    #[test]
    fn a_pool_walked_on_chain_is_worth_its_walk() {
        // $200k on the quote side, a tape that trades like $1.6M, and a
        // walk of its liquidity that pays what a $3M reserve would.
        let walked = Pool {
            concentrated: true,
            tape: traded(1_600_000.0, 300, 21),
            walked_depth_usd: Some(3_000_000.0),
            ..pool(200_000.0)
        };
        let value = sellable_value(std::slice::from_ref(&walked), 200);
        assert_eq!(value.pools[0].method, Method::Walked);
        assert_eq!(value.pools[0].depth_usd, 3_000_000.0);
        assert!(close(value.usd, 3_000_000.0 * impact_fraction(200), 1e-12));
        // Past the 25 times bound a fit would be held to: a walk is not.
        let thin = Pool {
            walked_depth_usd: Some(400.0 * 20_000.0),
            ..walked.clone()
        };
        let value = sellable_value(std::slice::from_ref(&thin), 200);
        assert_eq!(value.pools[0].depth_usd, 8_000_000.0);
        // The regression alone ignores it and reads the tape.
        let value = sellable_value_with(std::slice::from_ref(&walked), 200, Measure::Regression);
        assert_eq!(value.pools[0].method, Method::Measured { trades: 299 });
        assert!(close(value.pools[0].depth_usd, 1_600_000.0, 0.1));
        // Not walked: the chain measure falls back to the regression.
        let unread = Pool {
            walked_depth_usd: None,
            ..walked.clone()
        };
        assert_eq!(
            sellable_value(std::slice::from_ref(&unread), 200),
            sellable_value_with(&[unread], 200, Measure::Regression)
        );
        // A walk does not make a pool eligible, nor change a
        // constant-product pool's quote side.
        let young = Pool {
            age_hours: Some(10.0),
            ..walked.clone()
        };
        assert_eq!(
            sellable_value(&[young], 200).skipped[0].1,
            Ineligible::Young
        );
        let plain = Pool {
            concentrated: false,
            ..walked
        };
        let value = sellable_value(&[plain], 200);
        assert_eq!(value.pools[0].method, Method::Composition);
        assert_eq!(value.pools[0].depth_usd, 200_000.0);
    }

    #[test]
    fn a_concentrated_pool_is_worth_what_its_trades_show() {
        // $200k on the quote side, concentrated so that it trades like a
        // constant-product pool of $1.6M: the composition formula would be
        // 8 times too low.
        let deep = Pool {
            concentrated: true,
            tape: traded(1_600_000.0, 300, 21),
            ..pool(200_000.0)
        };
        let value = sellable_value(std::slice::from_ref(&deep), 200);
        assert!(
            close(value.pools[0].depth_usd, 1_600_000.0, 0.1),
            "{value:?}"
        );
        assert!(close(
            value.usd,
            value.pools[0].depth_usd * impact_fraction(200),
            1e-12
        ));
        assert_eq!(value.pools[0].method, Method::Measured { trades: 299 });

        // A bin pool whose quote liquidity sits far below the price: $500k
        // by composition, but a trade meets only $20k of it. The formula
        // would be 25 times too high.
        let hollow = Pool {
            concentrated: true,
            tape: traded(20_000.0, 300, 23),
            ..pool(500_000.0)
        };
        let value = sellable_value(&[hollow.clone()], 200);
        assert!(close(value.pools[0].depth_usd, 20_000.0, 0.1), "{value:?}");
        // Read as composition it would be the quote side, as round 1's
        // median would read it far too shallow.
        let as_composition =
            sellable_value_with(std::slice::from_ref(&hollow), 200, Measure::Composition);
        assert!(close(as_composition.pools[0].depth_usd, 500_000.0, 1e-12));
        assert_eq!(as_composition.pools[0].method, Method::Composition);
        let as_pairs = sellable_value_with(std::slice::from_ref(&deep), 200, Measure::Pairs);
        assert!(
            close(as_pairs.pools[0].depth_usd, 1_600_000.0, 0.15),
            "{as_pairs:?}"
        );
    }

    #[test]
    fn an_unmeasured_concentrated_pool_does_not_count() {
        let quiet = Pool {
            concentrated: true,
            tape: traded(1_600_000.0, MIN_TAPE, 2),
            ..pool(200_000.0)
        };
        let value = sellable_value(std::slice::from_ref(&quiet), 200);
        assert_eq!((value.usd, value.pools.len()), (0.0, 0));
        assert!(value.usd.is_sign_positive(), "zero, not minus zero");
        assert_eq!(
            value.skipped,
            [("pool".to_string(), Ineligible::Unmeasured)]
        );
        // The same pool as constant product is its composition.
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
        // quote side deep, whatever its trades suggest.
        let wild = Pool {
            concentrated: true,
            tape: traded(9.0e9, 300, 31),
            ..pool(100_000.0)
        };
        let value = sellable_value(&[wild], 200);
        assert!(close(value.usd, 2_500_000.0 * impact_fraction(200), 1e-9));
        assert!(matches!(
            value.pools[0].method,
            Method::Bounded { trades: 299, measured_usd } if measured_usd > 1e9
        ));
        // Under the bound it stands.
        let edge = Pool {
            concentrated: true,
            tape: traded(2_000_000.0, 300, 33),
            ..pool(100_000.0)
        };
        assert!(matches!(
            sellable_value(&[edge], 200).pools[0].method,
            Method::Measured { .. }
        ));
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
            tape: traded(1_600_000.0, 300, 21),
            ..pool(200_000.0)
        };
        let whole = sellable_value(
            &[Pool {
                recent_adds_usd: 0.0,
                ..deep.clone()
            }],
            200,
        );
        let value = sellable_value(&[deep], 200);
        assert!(close(value.pools[0].seasoned_usd, 50_000.0, 1e-12));
        assert!(close(
            value.pools[0].depth_usd,
            whole.pools[0].depth_usd / 4.0,
            1e-9
        ));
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
