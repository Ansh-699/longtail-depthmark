//! What the reporter posts: the decisions, as pure functions.
//!
//! Prices come from `tokens/multi` once a minute. A post is planned for
//! every board slot whose token has a fresh reading, walked in under the
//! program's own move cap (`depthmark::board::PRICE_CAPS`, through the
//! kit's `decide`), so the service and the program cannot disagree about
//! what a post may do. A reading that is old, too uncertain or far from a
//! second source is not posted: the slot goes stale and every index that
//! holds it degrades, which is the honest outcome.

use std::collections::HashMap;

use depthmark::{
    board::{MAX_POSTS, PRICE_CAPS},
    state::{TokenBoard, TokenSlot, MAX_PAGES, TOKENS_PER_PAGE, TOKEN_RETIRED},
};
use feed_kit::{
    reference::{decide, PostPolicy},
    solana::Pubkey,
};
use rollup_kit::reference::Slot;

use crate::chain::Post;

/// Board prices are in 1e-12 dollars.
pub const PRICE_SCALE: f64 = 1e12;
/// Post a slot again when its price is this old: half the 30 s after which
/// an index counts a price as stale.
pub const POST_WHEN_AGE_S: u64 = 15;
/// ...or when the reading is this far from it.
pub const POST_WHEN_MOVED_BPS: u64 = 10;
/// A reading older than this is never given a fresh publish time.
pub const SOURCE_MAX_AGE_S: u64 = 180;
/// Two sources further apart than this do not agree.
pub const CROSS_CHECK_BPS: f64 = 200.0;
/// A reading's confidence when its token's pools give no spread.
pub const DEFAULT_CONF_BPS: u16 = 50;

/// What the source says a token costs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    pub price_usd: f64,
    /// When the source observed it, unix seconds.
    pub as_of: u64,
    pub conf_bps: u16,
}

/// The spread of a token's price across its pools: the largest distance of
/// any pool from the median, in basis points. `None` without a price.
pub fn dispersion_bps(prices: &[f64]) -> Option<u16> {
    let mut sorted: Vec<f64> = prices
        .iter()
        .copied()
        .filter(|p| p.is_finite() && *p > 0.0)
        .collect();
    if sorted.is_empty() {
        return None;
    }
    sorted.sort_by(f64::total_cmp);
    let median = sorted[sorted.len() / 2];
    let widest = sorted
        .iter()
        .map(|p| (p / median - 1.0).abs())
        .fold(0.0, f64::max);
    Some((widest * 10_000.0).round().min(f64::from(u16::MAX)) as u16)
}

/// Whether two sources agree on a price to within [`CROSS_CHECK_BPS`].
pub fn cross_checked(price: f64, other: f64) -> bool {
    price > 0.0 && other > 0.0 && ((price / other - 1.0).abs() * 10_000.0) <= CROSS_CHECK_BPS
}

/// Whether the reporter posts this token's price at all: a feed price the
/// board can hold, and the spread of its pools (or the default) inside the
/// confidence a post may carry. [`decide_post`] refuses everything else, so
/// a token that fails this must not be chosen for an index: its reseed
/// would wait for a price that never comes.
pub fn priceable(price_usd: Option<f64>, spread_bps: Option<u16>) -> bool {
    let target = price_usd.map_or(0.0, |price| (price * PRICE_SCALE).round());
    target >= 1.0
        && target < i64::MAX as f64
        && u64::from(spread_bps.unwrap_or(DEFAULT_CONF_BPS)) <= PRICE_CAPS.max_confidence_bps
}

/// The post for one slot, if one is due and the reading can be trusted.
pub fn decide_post(index: u8, slot: &TokenSlot, reading: &Reading, now: i64) -> Option<Post> {
    if slot.mint == [0; 32] || slot.flags & TOKEN_RETIRED != 0 {
        return None;
    }
    if now.saturating_sub(reading.as_of as i64) > SOURCE_MAX_AGE_S as i64 {
        return None;
    }
    if u64::from(reading.conf_bps) > PRICE_CAPS.max_confidence_bps {
        return None;
    }
    let target = (reading.price_usd * PRICE_SCALE).round();
    if !(target >= 1.0 && target < i64::MAX as f64) {
        return None;
    }
    let previous = Slot {
        value: slot.price as i64,
        confidence: 0,
        publish_time: slot.publish_time,
        sequence: slot.seq,
    };
    let policy = PostPolicy {
        when_age_s: POST_WHEN_AGE_S,
        when_moved_bps: POST_WHEN_MOVED_BPS,
    };
    let post = decide(&previous, target as i64, 0, now, &policy, &PRICE_CAPS)?;
    // The source's own time is not used as the publish time: the board
    // wants a later time each post, and `decide` gives one a second behind
    // the clock.
    Some((
        index,
        post.value as u64,
        reading.conf_bps,
        post.publish_time,
    ))
}

/// Every post due on one board page, in transactions of at most 40.
pub fn plan_posts(
    board: &TokenBoard,
    readings: &HashMap<Pubkey, Reading>,
    now: i64,
) -> Vec<Vec<Post>> {
    let posts: Vec<Post> = board
        .slots
        .iter()
        .enumerate()
        .filter_map(|(index, slot)| decide_post(index as u8, slot, readings.get(&slot.mint)?, now))
        .collect();
    posts.chunks(MAX_POSTS).map(<[Post]>::to_vec).collect()
}

/// Where each of `mints` is on the board, and the `SetToken` calls that
/// put the missing ones there: `(page, slot)` per mint in order, then
/// `(page, slot, mint)` to send first.
///
/// A mint that already has a live slot keeps it. A new one takes the first
/// retired slot no index holds, then the first empty one: what a retired
/// token left behind is written over before the board grows. `Reseed`
/// refuses an index on more than four pages: once the index draws on four,
/// a mint that lives on another page is named again on one of them. `None`
/// when the pages given have no room: the caller creates another page.
#[allow(clippy::type_complexity)]
pub fn assign_slots(
    boards: &[TokenBoard],
    mints: &[Pubkey],
) -> Option<(Vec<(u8, u8)>, Vec<(u8, u8, Pubkey)>)> {
    let mut taken: Vec<(u8, u8)> = vec![];
    let mut places = vec![];
    let mut new = vec![];
    let mut pages: Vec<u8> = vec![];
    for mint in mints {
        let fits = |board: &&TokenBoard| pages.contains(&board.page) || pages.len() < MAX_PAGES;
        let live = boards.iter().filter(fits).find_map(|board| {
            let slot = board
                .slots
                .iter()
                .position(|s| s.mint == *mint && s.flags & TOKEN_RETIRED == 0)?;
            Some((board.page, slot as u8))
        });
        let place = match live {
            Some(place) => place,
            None => {
                let free = |want_empty: bool| {
                    boards.iter().filter(fits).find_map(|board| {
                        (0..TOKENS_PER_PAGE).find_map(|i| {
                            let slot = &board.slots[i];
                            let empty = slot.mint == [0; 32];
                            let reusable =
                                !empty && slot.flags & TOKEN_RETIRED != 0 && slot.refs == 0;
                            let place = (board.page, i as u8);
                            ((if want_empty { empty } else { reusable }) && !taken.contains(&place))
                                .then_some(place)
                        })
                    })
                };
                let place = free(false).or_else(|| free(true))?;
                new.push((place.0, place.1, *mint));
                place
            }
        };
        if !pages.contains(&place.0) {
            pages.push(place.0);
        }
        taken.push(place);
        places.push(place);
    }
    Some((places, new))
}

/// A crank is behind when the level was last written more than three of
/// its intervals ago: the service then sends `UpdateLevel` itself.
pub fn crank_lagging(updated_at: i64, now: i64, interval_s: i64) -> bool {
    now.saturating_sub(updated_at) > 3 * interval_s.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rollup_kit::reference::check_post;

    const USD: u64 = 1_000_000_000_000;

    fn slot(mint: u8, price: u64, publish_time: i64) -> TokenSlot {
        TokenSlot {
            mint: [mint; 32],
            price,
            publish_time,
            seq: u64::from(price > 0),
            ..TokenSlot::default()
        }
    }

    fn reading(price_usd: f64, as_of: u64) -> Reading {
        Reading {
            price_usd,
            as_of,
            conf_bps: 20,
        }
    }

    /// The program's own check, as `PostPrices` applies it.
    fn accepted(slot: &TokenSlot, post: &Post, now: i64) -> bool {
        let previous = Slot {
            value: slot.price as i64,
            confidence: 0,
            publish_time: slot.publish_time,
            sequence: slot.seq,
        };
        u64::from(post.2) <= PRICE_CAPS.max_confidence_bps
            && check_post(&previous, post.1 as i64, 0, post.3, now, &PRICE_CAPS).is_ok()
    }

    #[test]
    fn priceable_is_what_decide_post_would_ever_post() {
        let empty = slot(1, 0, 0);
        for price in [None, Some(0.82), Some(1e-13), Some(-1.0), Some(f64::NAN)] {
            for spread in [None, Some(0), Some(200), Some(201), Some(u16::MAX)] {
                let posted = price.and_then(|price_usd| {
                    let reading = Reading {
                        price_usd,
                        as_of: 1_000,
                        conf_bps: spread.unwrap_or(DEFAULT_CONF_BPS),
                    };
                    decide_post(0, &empty, &reading, 1_000)
                });
                assert_eq!(
                    priceable(price, spread),
                    posted.is_some(),
                    "{price:?} {spread:?}"
                );
            }
        }
        assert!(priceable(Some(0.82), Some(200)) && !priceable(Some(0.82), Some(201)));
    }

    #[test]
    fn a_first_price_is_posted_as_it_is() {
        let empty = slot(1, 0, 0);
        let post = decide_post(7, &empty, &reading(0.0421, 1_000), 1_000).unwrap();
        assert_eq!(post, (7, 42_100_000_000, 20, 999));
        assert!(accepted(&empty, &post, 1_000));
    }

    #[test]
    fn a_post_is_due_when_the_price_is_old_or_has_moved() {
        let held = slot(1, USD, 1_000);
        // Fresh and unmoved: nothing to do.
        assert_eq!(decide_post(0, &held, &reading(1.0, 1_005), 1_005), None);
        assert_eq!(decide_post(0, &held, &reading(1.0009, 1_005), 1_005), None);
        // Moved by more than 10 bps.
        let moved = decide_post(0, &held, &reading(1.002, 1_005), 1_005).unwrap();
        assert_eq!((moved.1, moved.3), (1_002_000_000_000, 1_004));
        // Fifteen seconds old: restamped even at the same price.
        assert_eq!(decide_post(0, &held, &reading(1.0, 1_014), 1_014), None);
        let due = decide_post(0, &held, &reading(1.0, 1_015), 1_015).unwrap();
        assert_eq!((due.1, due.3), (USD, 1_014));
    }

    #[test]
    fn a_jump_is_walked_in_under_the_programs_cap() {
        // The token doubles. Each post goes as far as the cap allows and
        // every one passes the program's own check.
        let mut held = slot(1, USD, 1_000);
        let mut now = 1_000;
        let mut posts = 0;
        while held.price < 2 * USD {
            now += 15;
            let post = decide_post(0, &held, &reading(2.0, now as u64), now).unwrap();
            assert!(post.1 > held.price && post.1 <= 2 * USD);
            assert!(accepted(&held, &post, now), "{post:?} after {held:?}");
            held.price = post.1;
            held.publish_time = post.3;
            held.seq += 1;
            posts += 1;
            assert!(posts < 100);
        }
        // 0.5% plus 0.1% a second, less the kit's margin: about 1.9% a post.
        assert!((30..50).contains(&posts), "{posts}");
        // And down again the same way.
        let post = decide_post(0, &held, &reading(0.5, now as u64 + 15), now + 15).unwrap();
        assert!(post.1 < held.price);
        assert!(accepted(&held, &post, now + 15));
    }

    #[test]
    fn a_reading_that_cannot_be_trusted_is_not_posted() {
        let held = slot(1, USD, 1_000);
        let now = 2_000;
        assert!(decide_post(0, &held, &reading(1.0, 1_820), now).is_some());
        // Three minutes and a second old: never restamped as fresh.
        assert_eq!(decide_post(0, &held, &reading(1.0, 1_819), now), None);
        // Wider than the program accepts.
        let wide = Reading {
            conf_bps: 201,
            ..reading(1.0, 2_000)
        };
        assert_eq!(decide_post(0, &held, &wide, now), None);
        let edge = Reading {
            conf_bps: 200,
            ..reading(1.0, 2_000)
        };
        assert!(decide_post(0, &held, &edge, now).is_some());
        // Not a price.
        for price in [0.0, -1.0, f64::NAN, f64::INFINITY, 1e-13, 1e30] {
            assert_eq!(
                decide_post(0, &held, &reading(price, 2_000), now),
                None,
                "{price}"
            );
        }
        // No token in the slot, or a retired one.
        assert_eq!(
            decide_post(0, &slot(0, 0, 0), &reading(1.0, 2_000), now),
            None
        );
        let retired = TokenSlot {
            flags: TOKEN_RETIRED,
            ..held
        };
        assert_eq!(decide_post(0, &retired, &reading(1.0, 2_000), now), None);
    }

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

    #[test]
    fn a_page_is_posted_in_batches_of_forty() {
        let slots: Vec<(usize, TokenSlot)> =
            (0..95).map(|i| (i, slot(i as u8 + 1, 0, 0))).collect();
        let board = board(0, &slots);
        // Readings for all but five of them, and one for a token not on the page.
        let mut readings: HashMap<Pubkey, Reading> = (0..90u8)
            .map(|i| ([i + 1; 32], reading(1.0 + f64::from(i), 500)))
            .collect();
        readings.insert([200; 32], reading(9.0, 500));
        let batches = plan_posts(&board, &readings, 500);
        assert_eq!(
            batches.iter().map(Vec::len).collect::<Vec<_>>(),
            [40, 40, 10]
        );
        let all: Vec<&Post> = batches.iter().flatten().collect();
        assert!(all.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert_eq!(all[89], &(89, 90 * USD, 20, 499));
        // Nothing due, nothing sent.
        assert!(plan_posts(&board, &HashMap::new(), 500).is_empty());
    }

    #[test]
    fn pool_prices_give_a_confidence_and_a_cross_check() {
        assert_eq!(dispersion_bps(&[1.0]), Some(0));
        assert_eq!(dispersion_bps(&[1.0, 1.0, 1.01]), Some(100));
        assert_eq!(dispersion_bps(&[0.98, 1.0, 1.01]), Some(200));
        // Broken prices are left out; with nothing left there is no answer.
        assert_eq!(dispersion_bps(&[f64::NAN, 2.0, 0.0]), Some(0));
        assert_eq!(dispersion_bps(&[]), None);
        // Two pools that disagree completely: 100% from the (upper) median.
        assert_eq!(dispersion_bps(&[1.0, 1e9]), Some(10_000));
        assert_eq!(dispersion_bps(&[1.0, 1.0, 1e9]), Some(u16::MAX));

        assert!(cross_checked(1.0, 1.0));
        assert!(cross_checked(1.0199, 1.0));
        assert!(cross_checked(0.9801, 1.0));
        assert!(!cross_checked(1.021, 1.0));
        assert!(!cross_checked(0.979, 1.0));
        assert!(!cross_checked(1.0, 0.0));
        assert!(!cross_checked(f64::NAN, 1.0));
    }

    #[test]
    fn tokens_keep_their_slots_and_new_ones_take_free_ones() {
        let held = TokenSlot {
            refs: 2,
            ..slot(1, USD, 10)
        };
        let retired_held = TokenSlot {
            flags: TOKEN_RETIRED,
            refs: 1,
            ..slot(2, USD, 10)
        };
        let retired_free = TokenSlot {
            flags: TOKEN_RETIRED,
            ..slot(3, USD, 10)
        };
        let mut full: Vec<(usize, TokenSlot)> = (0..TOKENS_PER_PAGE)
            .map(|i| (i, slot(100, USD, 10)))
            .collect();
        full[5].1 = held;
        full[6].1 = retired_held;
        full[7].1 = retired_free;
        let boards = [board(0, &full), board(1, &[(0, slot(9, USD, 10))])];

        let (places, new) = assign_slots(&boards, &[[1; 32], [9; 32], [50; 32], [51; 32]]).unwrap();
        // 1 and 9 keep their slots. 50 writes over the retired slot nobody
        // holds, though page 1 has empty ones; one an index still holds is
        // not reused, so 51 takes the first empty slot.
        assert_eq!(places, [(0, 5), (1, 0), (0, 7), (1, 1)]);
        assert_eq!(new, [(0, 7, [50; 32]), (1, 1, [51; 32])]);

        // With no empty slot there is room for that one alone.
        let only = [board(0, &full)];
        let (places, new) = assign_slots(&only, &[[50; 32]]).unwrap();
        assert_eq!((places, new), (vec![(0, 7)], vec![(0, 7, [50; 32])]));
        assert_eq!(assign_slots(&only, &[[50; 32], [51; 32]]), None);
        // A retired token that comes back is named again: on the slot it
        // left, if nobody took it, since that is the first reusable one.
        let (places, new) = assign_slots(&boards, &[[3; 32]]).unwrap();
        assert_eq!((places, new), (vec![(0, 7)], vec![(0, 7, [3; 32])]));
    }

    /// Devnet's board page 0 holds five made-up mints a script retired
    /// (slots 100 to 104, `refs` 0) on an otherwise empty page.
    #[test]
    fn a_retired_slot_nobody_holds_is_reused_before_an_empty_one() {
        let made_up: Vec<(usize, TokenSlot)> = (100..105)
            .map(|i| {
                let slot = TokenSlot {
                    flags: TOKEN_RETIRED,
                    ..slot(200 + (i - 100) as u8, USD, 10)
                };
                (i, slot)
            })
            .collect();
        let boards = [board(0, &made_up)];
        let mints: Vec<Pubkey> = (1..=7u8).map(|m| [m; 32]).collect();
        let (places, new) = assign_slots(&boards, &mints).unwrap();
        // The first five real tokens write over them, in order; the rest
        // start at the first empty slot.
        assert_eq!(
            places,
            [
                (0, 100),
                (0, 101),
                (0, 102),
                (0, 103),
                (0, 104),
                (0, 0),
                (0, 1)
            ]
        );
        assert_eq!(new.len(), 7);
        assert!(new
            .iter()
            .zip(&places)
            .zip(&mints)
            .all(|((new, place), mint)| (new.0, new.1) == *place && new.2 == *mint));
        // Once written, each keeps its slot and nothing is sent.
        let named: Vec<(usize, TokenSlot)> = places
            .iter()
            .zip(&mints)
            .map(|((_, i), mint)| (usize::from(*i), slot(mint[0], 0, 0)))
            .collect();
        let (again, new) = assign_slots(&[board(0, &named)], &mints).unwrap();
        assert_eq!((again, new), (places, vec![]));
    }

    #[test]
    fn an_index_draws_on_four_board_pages_at_most() {
        use depthmark::state::MAX_PAGES;
        // Five tokens, each live on a page of its own: `Reseed` refuses an
        // index whose constituents sit on a fifth page.
        let boards: Vec<TokenBoard> = (0..5u8)
            .map(|page| board(page, &[(0, slot(page + 1, USD, 10))]))
            .collect();
        let mints: Vec<Pubkey> = (1..=5u8).map(|m| [m; 32]).collect();
        let (places, new) = assign_slots(&boards, &mints).unwrap();
        let mut pages: Vec<u8> = places.iter().map(|(page, _)| *page).collect();
        pages.sort_unstable();
        pages.dedup();
        assert!(pages.len() <= MAX_PAGES, "{places:?}");
        // The fifth is named again on a page the index already draws on.
        assert_eq!(places, [(0, 0), (1, 0), (2, 0), (3, 0), (0, 1)]);
        assert_eq!(new, [(0, 1, [5; 32])]);
        // A token new to the board, when the first free slot is on a fifth
        // page, goes on one of the four as well.
        let mut boards = boards;
        boards.rotate_left(4);
        let mints = [[1; 32], [2; 32], [3; 32], [4; 32], [6; 32]];
        let (places, new) = assign_slots(&boards, &mints).unwrap();
        assert_eq!(places, [(0, 0), (1, 0), (2, 0), (3, 0), (0, 1)]);
        assert_eq!(new, [(0, 1, [6; 32])]);
    }

    #[test]
    fn a_crank_three_intervals_behind_is_helped() {
        assert!(!crank_lagging(1_000, 1_006, 2));
        assert!(crank_lagging(1_000, 1_007, 2));
        assert!(!crank_lagging(1_000, 1_090, 30));
        assert!(crank_lagging(1_000, 1_091, 30));
        assert!(crank_lagging(0, 1_000, 0));
    }
}
