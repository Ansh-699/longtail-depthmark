//! The 30-day backtest a preview and an index page show: what today's
//! weights would have done over the daily closes of each constituent's
//! deepest pool.
//!
//! It is a backtest, not a record. CoinGecko data may not be stored for
//! more than 24 hours, so past levels are recomputed from freshly fetched
//! candles each time, and the constituents are today's: a token that died
//! last month is not in it.

use std::collections::HashMap;

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Point {
    /// Unix seconds of the daily close.
    pub time: u64,
    /// Sellable-weighted, starting at 1,000.
    pub level: f64,
    /// The cap-weighted twin.
    pub cap_level: f64,
}

/// Buy-and-hold of `weights` (`mint, sellable bps, cap bps`) from the
/// first day every constituent has a close: `1,000 * sum(w_i * close_i(t)
/// / close_i(first))`. Days on which any constituent has no close are
/// left out, so a level is never built on a missing price.
pub fn backtest(
    weights: &[(String, u16, u16)],
    closes: &HashMap<String, Vec<(u64, f64)>>,
) -> Vec<Point> {
    let mut series: Vec<HashMap<u64, f64>> = vec![];
    for (mint, _, _) in weights {
        let Some(own) = closes.get(mint) else {
            return vec![];
        };
        series.push(
            own.iter()
                .copied()
                .filter(|(_, close)| *close > 0.0 && close.is_finite())
                .collect(),
        );
    }
    let Some(first) = series.first() else {
        return vec![];
    };
    let mut days: Vec<u64> = first
        .keys()
        .copied()
        .filter(|day| series.iter().all(|s| s.contains_key(day)))
        .collect();
    days.sort();
    let Some(&start) = days.first() else {
        return vec![];
    };
    days.iter()
        .map(|day| {
            let (mut level, mut cap_level) = (0.0, 0.0);
            for ((_, sell, cap), own) in weights.iter().zip(&series) {
                let moved = own[day] / own[&start];
                level += f64::from(*sell) / 10_000.0 * moved;
                cap_level += f64::from(*cap) / 10_000.0 * moved;
            }
            Point {
                time: *day,
                level: 1_000.0 * level,
                cap_level: 1_000.0 * cap_level,
            }
        })
        .collect()
}

/// Compare the same UTC days for both columns. A missing candle
/// must never silently turn a weekly return into an eight-day one.
pub fn change(points: &[Point], days: u64) -> Option<(f64, f64)> {
    let last = points.last()?;
    let start = last.time.checked_sub(days.checked_mul(86_400)?)?;
    let then = points.iter().find(|p| p.time == start)?;
    let sell = last.level / then.level - 1.0;
    let cap = last.cap_level / then.cap_level - 1.0;
    (then.level > 0.0 && then.cap_level > 0.0 && sell.is_finite() && cap.is_finite())
        .then_some((sell, cap))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closes(entries: &[(&str, &[(u64, f64)])]) -> HashMap<String, Vec<(u64, f64)>> {
        entries
            .iter()
            .map(|(mint, own)| (mint.to_string(), own.to_vec()))
            .collect()
    }

    #[test]
    fn a_backtest_is_the_buy_and_hold_of_the_weights() {
        let weights = [
            ("a".to_string(), 7_500, 2_500),
            ("b".to_string(), 2_500, 7_500),
        ];
        let closes = closes(&[
            ("a", &[(1, 2.0), (86_401, 2.2), (172_801, 1.0)]),
            ("b", &[(172_801, 10.0), (1, 10.0), (86_401, 10.0)]),
        ]);
        let points = backtest(&weights, &closes);
        assert_eq!(points.len(), 3);
        assert_eq!(
            points[0],
            Point {
                time: 1,
                level: 1_000.0,
                cap_level: 1_000.0
            }
        );
        // a +10%: 7.5% on the sellable side, 2.5% on the cap side.
        assert!((points[1].level - 1_075.0).abs() < 1e-9);
        assert!((points[1].cap_level - 1_025.0).abs() < 1e-9);
        // a halves.
        assert!((points[2].level - 625.0).abs() < 1e-9);
        assert!((points[2].cap_level - 875.0).abs() < 1e-9);
        assert!((change(&points, 1).unwrap().0 - (625.0 / 1_075.0 - 1.0)).abs() < 1e-12);
        assert!((change(&points, 2).unwrap().0 + 0.375).abs() < 1e-12);
        assert_eq!(change(&points, 3), None);
    }

    #[test]
    fn the_calendar_week_needs_its_own_starting_close() {
        let mut points: Vec<_> = (0..=8)
            .map(|day| Point {
                time: day * 86_400,
                level: 100.0 + day as f64,
                cap_level: 100.0 - day as f64,
            })
            .collect();
        let start = points.remove(1);
        assert_eq!(change(&points, 7), None);
        points[0] = start;
        points.remove(3); // a missing day inside the window is harmless
        assert_eq!(
            change(&points, 7),
            Some((108.0 / 101.0 - 1.0, 92.0 / 99.0 - 1.0))
        );
    }

    #[test]
    fn a_day_without_every_close_is_left_out() {
        let weights = [
            ("a".to_string(), 5_000, 5_000),
            ("b".to_string(), 5_000, 5_000),
        ];
        // b has no close on day 1 and a broken one on day 3.
        let closes_ = closes(&[
            ("a", &[(1, 1.0), (2, 1.0), (3, 1.0), (4, 2.0)]),
            ("b", &[(2, 5.0), (3, 0.0), (4, 5.0)]),
        ]);
        let points = backtest(&weights, &closes_);
        assert_eq!(points.iter().map(|p| p.time).collect::<Vec<_>>(), [2, 4]);
        assert!((points[1].level - 1_500.0).abs() < 1e-9);
        // A constituent with no candles at all: no backtest, not a partial one.
        assert!(backtest(&weights, &closes(&[("a", &[(1, 1.0)])])).is_empty());
        assert!(backtest(&[], &closes_).is_empty());
    }
}
