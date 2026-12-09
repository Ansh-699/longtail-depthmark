//! Capped weights in whole basis points, and the metrics a page shows.
//!
//! [`cap_weights`] is what the program accepts in `SetWeights`: every
//! weight at least 1 bp and at most the cap, the sum exactly 10,000.

use crate::BPS;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WeightError {
    /// No values.
    Empty,
    /// A value is zero, negative or not a number.
    BadValue,
    /// `cap_bps * count` is under 10,000: the weights cannot reach 100%.
    CapTooLow,
}

/// Weights proportional to `raw`, none above `cap_bps`.
///
/// Whatever a capped constituent gives up is shared among the others in
/// proportion to their own values, again and again until nothing is above
/// the cap. Rounding to whole basis points gives the left-over points to
/// the largest remainders, and the smallest constituent still gets 1 bp.
pub fn cap_weights(raw: &[f64], cap_bps: u16) -> Result<Vec<u16>, WeightError> {
    let count = raw.len();
    if count == 0 {
        return Err(WeightError::Empty);
    }
    if raw.iter().any(|value| !(value.is_finite() && *value > 0.0)) {
        return Err(WeightError::BadValue);
    }
    let cap = u32::from(cap_bps).min(BPS);
    if cap * (count as u32) < BPS {
        return Err(WeightError::CapTooLow);
    }

    // Exact shares, in bps, with the cap applied.
    let cap_share = f64::from(cap);
    let mut capped = vec![false; count];
    let mut share = vec![0.0f64; count];
    loop {
        let free: f64 = (0..count).filter(|&i| !capped[i]).map(|i| raw[i]).sum();
        let left = f64::from(BPS) - cap_share * capped.iter().filter(|c| **c).count() as f64;
        let mut changed = false;
        for i in 0..count {
            share[i] = if capped[i] {
                cap_share
            } else {
                raw[i] / free * left
            };
        }
        for i in 0..count {
            if !capped[i] && share[i] > cap_share {
                capped[i] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    // Whole basis points: round down, keep at least one, then settle the
    // difference to 10,000 one point at a time.
    let mut bps: Vec<u32> = share
        .iter()
        .map(|s| (s.floor() as u32).clamp(1, cap))
        .collect();
    let mut total: u32 = bps.iter().sum();
    while total < BPS {
        // The largest remainder that still has room under the cap.
        let i = first_max(count, |i| bps[i] < cap, |i| share[i] - f64::from(bps[i]));
        bps[i] += 1;
        total += 1;
    }
    while total > BPS {
        // Only the 1 bp floor can push the sum over: take it back from the
        // constituent furthest above its exact share.
        let i = first_max(count, |i| bps[i] > 1, |i| f64::from(bps[i]) - share[i]);
        bps[i] -= 1;
        total -= 1;
    }
    Ok(bps.into_iter().map(|w| w as u16).collect())
}

/// The first index that passes `allowed` with the highest `score`. Ties go
/// to the earlier constituent, so the result does not depend on float noise.
fn first_max(count: usize, allowed: impl Fn(usize) -> bool, score: impl Fn(usize) -> f64) -> usize {
    let mut best: Option<usize> = None;
    for i in (0..count).filter(|&i| allowed(i)) {
        if best.is_none_or(|b| score(i) > score(b)) {
            best = Some(i);
        }
    }
    // Adding needs a weight under the cap (cap * count >= 10,000 leaves
    // one); taking back needs a weight above 1 (a sum above 10,000 has one).
    best.expect("a constituent to adjust")
}

/// Half the sum of absolute weight differences, as a fraction: 0 when the
/// two weightings agree, 1 when they share nothing.
pub fn active_share(a: &[u16], b: &[u16]) -> f64 {
    let moved: u32 = a
        .iter()
        .zip(b)
        .map(|(x, y)| u32::from(x.abs_diff(*y)))
        .sum();
    f64::from(moved) / f64::from(2 * BPS)
}

/// Sellable value over market cap: the share of a token's paper value that
/// could be sold at the index's impact.
pub fn exit_ratio(sellable_usd: f64, market_cap_usd: f64) -> Option<f64> {
    (market_cap_usd > 0.0 && sellable_usd >= 0.0).then(|| sellable_usd / market_cap_usd)
}

/// Total sellable value over total market cap of an index.
pub fn sellable_share(sellable_usd: &[f64], market_cap_usd: &[f64]) -> Option<f64> {
    exit_ratio(sellable_usd.iter().sum(), market_cap_usd.iter().sum())
}

/// How far the sellable-weighted level is from its cap-weighted twin, as a
/// fraction of the twin.
pub fn level_spread(level: f64, cap_level: f64) -> Option<f64> {
    (cap_level > 0.0).then(|| level / cap_level - 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uncapped_weights_are_proportional() {
        assert_eq!(
            cap_weights(&[1.0, 1.0, 2.0], 10_000).unwrap(),
            [2_500, 2_500, 5_000]
        );
        assert_eq!(cap_weights(&[7.0], 10_000).unwrap(), [10_000]);
        // Scale does not matter.
        assert_eq!(
            cap_weights(&[3e9, 1e9], 10_000).unwrap(),
            cap_weights(&[3e-3, 1e-3], 10_000).unwrap()
        );
    }

    #[test]
    fn the_excess_of_a_capped_weight_goes_to_the_rest_in_proportion() {
        // 70/20/10 capped at 40%: the 30 points given up split 2:1.
        assert_eq!(
            cap_weights(&[70.0, 20.0, 10.0], 4_000).unwrap(),
            [4_000, 4_000, 2_000]
        );
        // The first redistribution pushes the second over the cap too.
        assert_eq!(
            cap_weights(&[60.0, 25.0, 10.0, 5.0], 3_000).unwrap(),
            [3_000, 3_000, 2_667, 1_333]
        );
        // The cap exactly fills: everything sits on it.
        assert_eq!(
            cap_weights(&[9.0, 5.0, 3.0, 1.0], 2_500).unwrap(),
            [2_500; 4]
        );
    }

    #[test]
    fn rounding_keeps_the_sum_and_the_order() {
        assert_eq!(
            cap_weights(&[1.0, 1.0, 1.0], 10_000).unwrap(),
            [3_334, 3_333, 3_333]
        );
        let weights = cap_weights(&[1.0; 7], 10_000).unwrap();
        assert_eq!(weights.iter().map(|w| u32::from(*w)).sum::<u32>(), 10_000);
        assert!(weights.iter().all(|w| *w == 1_428 || *w == 1_429));
    }

    #[test]
    fn a_tiny_constituent_still_gets_one_basis_point() {
        let weights = cap_weights(&[1e9, 1e9, 1e9, 1e9, 1.0], 2_500).unwrap();
        assert_eq!(weights, [2_500, 2_500, 2_500, 2_499, 1]);
        let weights = cap_weights(&[5e8, 3e8, 2e8, 1.0, 1.0], 10_000).unwrap();
        assert_eq!(weights, [4_999, 2_999, 2_000, 1, 1]);
    }

    #[test]
    fn bad_input_is_refused() {
        assert_eq!(cap_weights(&[], 2_500), Err(WeightError::Empty));
        assert_eq!(cap_weights(&[1.0, 0.0], 10_000), Err(WeightError::BadValue));
        assert_eq!(
            cap_weights(&[1.0, -1.0], 10_000),
            Err(WeightError::BadValue)
        );
        assert_eq!(
            cap_weights(&[1.0, f64::NAN], 10_000),
            Err(WeightError::BadValue)
        );
        assert_eq!(
            cap_weights(&[1.0, f64::INFINITY], 10_000),
            Err(WeightError::BadValue)
        );
        // Three constituents at 25% reach only 75%.
        assert_eq!(
            cap_weights(&[1.0, 1.0, 1.0], 2_500),
            Err(WeightError::CapTooLow)
        );
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            // SplitMix64.
            self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^ (z >> 31)
        }
    }

    #[test]
    fn every_random_input_gives_weights_the_program_accepts() {
        let mut rng = Rng(7);
        let mut proportional = 0;
        for round in 0..20_000 {
            let count = 1 + (rng.next() % 25) as usize;
            // Values spread over up to nine orders of magnitude.
            let raw: Vec<f64> = (0..count)
                .map(|_| {
                    let exponent = (rng.next() % 10) as i32;
                    (1 + rng.next() % 9_999) as f64 * 10f64.powi(exponent)
                })
                .collect();
            let floor = 10_000u32.div_ceil(count as u32);
            let cap = (floor + (rng.next() % (10_001 - u64::from(floor))) as u32) as u16;
            let weights = cap_weights(&raw, cap).unwrap_or_else(|e| panic!("{round}: {e:?}"));

            let sum: u32 = weights.iter().map(|w| u32::from(*w)).sum();
            assert_eq!(sum, 10_000, "{round}: {raw:?} cap {cap}");
            assert!(
                weights.iter().all(|w| (1..=cap).contains(w)),
                "{round}: {weights:?} cap {cap}"
            );
            for i in 0..count {
                for j in 0..count {
                    // A larger value never gets the smaller weight, give or
                    // take the one point rounding moves.
                    if raw[i] > raw[j] {
                        assert!(
                            weights[i] + 1 >= weights[j],
                            "{round}: order {raw:?} -> {weights:?}"
                        );
                    }
                }
            }
            // Among constituents under the cap, weights stay proportional
            // to the values. (Not checked when the 1 bp floor was used: the
            // points it hands out come from the others.)
            if weights.contains(&1) {
                continue;
            }
            proportional += 1;
            let free: Vec<usize> = (0..count).filter(|&i| weights[i] < cap).collect();
            for pair in free.windows(2) {
                let (i, j) = (pair[0], pair[1]);
                let expected = raw[i] / raw[j];
                let low = (f64::from(weights[i]) - 1.5) / (f64::from(weights[j]) + 1.5);
                let high = (f64::from(weights[i]) + 1.5) / (f64::from(weights[j]) - 1.5).max(0.1);
                assert!(
                    low <= expected && expected <= high,
                    "{round}: {raw:?} cap {cap} -> {weights:?}"
                );
            }
        }
        assert!(proportional > 2_000, "only {proportional} rounds checked");
    }

    #[test]
    fn metrics() {
        assert_eq!(active_share(&[5_000, 5_000], &[5_000, 5_000]), 0.0);
        assert_eq!(active_share(&[10_000, 0], &[0, 10_000]), 1.0);
        assert_eq!(active_share(&[6_000, 4_000], &[4_000, 6_000]), 0.2);
        assert_eq!(exit_ratio(50_000.0, 10_000_000.0), Some(0.005));
        assert_eq!(exit_ratio(1.0, 0.0), None);
        assert_eq!(
            sellable_share(&[10.0, 30.0], &[1_000.0, 3_000.0]),
            Some(0.01)
        );
        assert_eq!(
            level_spread(1_050.0, 1_000.0).map(|s| (s * 1e9).round()),
            Some(5e7)
        );
        assert_eq!(level_spread(1.0, 0.0), None);
    }
}
