#![cfg(feature = "runtime-tests")]
//! `Reseed` against the built `depthmark.so`: loading new weights without
//! moving the level, dropping a dead token at its last price, resuming
//! after a reset, and everything it refuses. Local mode.

mod common;
use common::*;

fn reprice(world: &mut World, seconds: i64, prices: &[(u8, u64)]) {
    world.tick(seconds);
    world.price(0, prices);
}

fn weights(set: &[(u8, u16, u16)]) -> Vec<Weight> {
    set.iter()
        .map(|(i, sell, cap)| (mint(*i), *sell, *cap))
        .collect()
}

fn refs(slots: &[u8]) -> Vec<(u8, u8)> {
    slots.iter().map(|slot| (0, *slot)).collect()
}

/// The five-token index after its first token gained 10% and its last lost
/// 10%, with two more tokens on the board (`mint(6)`, `mint(7)` in slots 5
/// and 6) and every price fresh. Levels: 1,015 and 1,035.
fn moved() -> (World, u32) {
    let (mut world, id) = World::five();
    world.set_token(0, 5, mint(6)).unwrap();
    world.set_token(0, 6, mint(7)).unwrap();
    reprice(
        &mut world,
        100,
        &[
            (0, USD * 11 / 10),
            (1, 2 * USD),
            (2, 3 * USD),
            (3, 4 * USD),
            (4, USD * 9 / 2),
            (5, 6 * USD),
            (6, 7 * USD),
        ],
    );
    (world, id)
}

/// Drops `mint(5)`, keeps the first four and adds `mint(6)` and `mint(7)`.
const NEXT: [(u8, u16, u16); 6] = [
    (1, 2_000, 3_000),
    (2, 2_000, 2_500),
    (3, 2_000, 2_000),
    (4, 1_500, 1_000),
    (6, 1_500, 1_000),
    (7, 1_000, 500),
];
const NEXT_SLOTS: [u8; 6] = [0, 1, 2, 3, 5, 6];

#[test]
fn a_rebalance_does_not_move_the_level() {
    let (mut world, id) = moved();
    world.update_level(id, &[0]).unwrap();
    let before = world.level(id);
    assert_eq!(
        (before.level, before.cap_level, before.epoch, before.n),
        (1_015_000_000, 1_035_000_000, 1, 5)
    );

    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights(&NEXT))
        .unwrap();
    world.reseed(id, &refs(&NEXT_SLOTS), &[0]).unwrap();

    let after = world.level(id);
    assert_eq!(
        (after.level, after.cap_level),
        (before.level, before.cap_level),
        "continuous to the atom"
    );
    assert_eq!(
        (after.epoch, after.n, after.live, after.seq),
        (2, 6, 6, before.seq + 1)
    );

    let state = world.state(id);
    assert_eq!((state.epoch, state.n, state.base_time), (2, 6, world.now()));
    assert_eq!(
        (state.base_level, state.base_cap_level),
        (1_015_000_000, 1_035_000_000)
    );
    for (i, (m, sell, cap)) in NEXT.iter().enumerate() {
        let slot = NEXT_SLOTS[i];
        assert_eq!(
            state.c[i],
            StateConstituent {
                mint: mint(*m).to_bytes(),
                base_price: world.token(0, slot).price,
                dw_sell: u32::from(*sell) * 100_000,
                dw_cap: u32::from(*cap) * 100_000,
                page: 0,
                slot,
                _pad: [0; 6],
            }
        );
    }
    assert!(state.c[6..]
        .iter()
        .all(|c| *c == StateConstituent::default()));
    assert_eq!(world.weight_sums(id), (1_000_000_000, 1_000_000_000));
    // The state holds the slots it uses now and has let go of the other.
    let held: Vec<u16> = (0..7).map(|slot| world.token(0, slot).refs).collect();
    assert_eq!(held, [1, 1, 1, 1, 0, 1, 1]);

    // From here the new weights apply: a new 15% (10% by cap) token gains
    // 10%, and the dropped token no longer matters.
    reprice(
        &mut world,
        100,
        &[
            (0, USD * 11 / 10),
            (1, 2 * USD),
            (2, 3 * USD),
            (3, 4 * USD),
            (4, USD * 41 / 10),
            (5, USD * 66 / 10),
            (6, 7 * USD),
        ],
    );
    world.update_level(id, &[0]).unwrap();
    let level = world.level(id);
    assert_eq!(
        (level.level, level.cap_level),
        (1_030_225_000, 1_045_350_000)
    );
}

#[test]
fn the_old_weights_are_valued_at_the_prices_of_the_moment() {
    // Whether or not anyone updated the level before the rebalance, the new
    // base is what the old weights are worth now.
    let (mut updated, id) = moved();
    updated.update_level(id, &[0]).unwrap();
    let (mut silent, _) = moved();
    assert_eq!(silent.level(id).level, 1_000_000_000, "never updated");
    for world in [&mut updated, &mut silent] {
        world
            .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights(&NEXT))
            .unwrap();
        world.reseed(id, &refs(&NEXT_SLOTS), &[0]).unwrap();
    }
    let (a, b) = (updated.level(id), silent.level(id));
    assert_eq!(
        (a.level, a.cap_level, a.ema_level != 0),
        (1_015_000_000, 1_035_000_000, true)
    );
    assert_eq!((b.level, b.cap_level), (a.level, a.cap_level));
    assert_eq!(updated.state(id).base_level, silent.state(id).base_level);
}

#[test]
fn a_dead_token_is_dropped_at_its_last_price() {
    // Seven tokens at $1; the 5% one is walked down 10% a step, three
    // times, then stops trading.
    let mut world = World::local();
    world.tokens(&[USD; 7]);
    let seven = [
        (2_500, 3_000),
        (2_000, 2_500),
        (1_500, 1_500),
        (1_500, 1_000),
        (1_000, 1_000),
        (1_000, 500),
        (500, 500),
    ];
    let id = world.index(&seven);
    let mut price = USD;
    for _ in 0..3 {
        price = price * 9 / 10;
        let mut prices: Vec<(u8, u64)> = (0..6).map(|slot| (slot, USD)).collect();
        prices.push((6, price));
        reprice(&mut world, 100, &prices);
    }
    assert_eq!(price, 729_000_000_000);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).level, 986_450_000);

    // It stops posting: the level carries it at the last price, flagged.
    world.retire_token(0, 6).unwrap();
    let others: Vec<(u8, u64)> = (0..6).map(|slot| (slot, USD)).collect();
    reprice(&mut world, 100, &others);
    world.update_level(id, &[0]).unwrap();
    let level = world.level(id);
    assert_eq!(
        (level.level, level.stale_bps, level.live),
        (986_450_000, 500, 6)
    );

    // The emergency rebalance drops it. The loss stays in the level.
    let six = weights(&[
        (1, 2_500, 3_000),
        (2, 2_500, 2_500),
        (3, 1_500, 1_500),
        (4, 1_500, 1_500),
        (5, 1_000, 1_000),
        (6, 1_000, 500),
    ]);
    world.set_weights(id, 2, WEIGHTS_EMERGENCY, &six).unwrap();
    assert_eq!(world.spec(id).flags, SPEC_EMERGENCY);
    world.reseed(id, &refs(&[0, 1, 2, 3, 4, 5]), &[0]).unwrap();
    let level = world.level(id);
    assert_eq!(
        (
            level.level,
            level.stale_bps,
            level.live,
            level.n,
            level.flags
        ),
        (986_450_000, 0, 6, 6, 0)
    );
    assert_eq!(world.state(id).base_level, 986_450_000);

    // Nothing holds the dead token's slot now: it can take another token.
    assert_eq!(world.token(0, 6).refs, 0);
    world.set_token(0, 6, mint(60)).unwrap();
    world.price(0, &[(6, 3 * USD)]);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).level, 986_450_000);
}

#[test]
fn a_state_catches_up_when_two_weight_sets_landed() {
    let (mut world, id) = moved();
    let first = weights(&[
        (1, 2_500, 2_500),
        (2, 2_500, 2_500),
        (3, 2_000, 2_000),
        (4, 2_000, 2_000),
        (5, 1_000, 1_000),
    ]);
    world.set_weights(id, 2, WEIGHTS_EMERGENCY, &first).unwrap();
    world
        .set_weights(id, 3, WEIGHTS_EMERGENCY, &weights(&NEXT))
        .unwrap();
    assert_err(world.update_level(id, &[0]), Error::EpochMismatch);
    world.reseed(id, &refs(&NEXT_SLOTS), &[0]).unwrap();
    let state = world.state(id);
    assert_eq!(
        (state.epoch, state.n, state.base_level),
        (3, 6, 1_015_000_000)
    );
    assert_eq!(world.level(id).epoch, 3);

    // The same weights are not loaded twice: that would be a rebalance
    // nobody announced.
    world.tick(1);
    assert_err(
        world.reseed(id, &refs(&NEXT_SLOTS), &[0]),
        Error::EpochMismatch,
    );
}

#[test]
fn a_live_index_cannot_be_restated() {
    let (mut world, id) = moved();
    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights(&NEXT))
        .unwrap();
    let reporter = world.reporter_key();
    for resume in [(2_000_000_000, 0), (0, 2_000_000_000), (1, 1)] {
        assert_err(
            world.reseed_as(&reporter, id, resume, 0, &refs(&NEXT_SLOTS), &[0]),
            Error::BadParams,
        );
    }
    world.reseed(id, &refs(&NEXT_SLOTS), &[0]).unwrap();
    assert_eq!(world.level(id).level, 1_015_000_000);
}

#[test]
fn reseed_refuses_what_does_not_match_the_spec_or_the_board() {
    let (mut world, id) = moved();
    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights(&NEXT))
        .unwrap();
    let before = (world.env.data(&state(id)), world.env.data(&board(0)));
    let reporter = world.reporter_key();
    let good = refs(&NEXT_SLOTS);

    // Only a reporter.
    for key in [world.admin_key(), world.creator.insecure_clone()] {
        assert_err(
            world.reseed_as(&key, id, (0, 0), 0, &good, &[0]),
            Error::Unauthorized,
        );
    }
    // As many slots as the spec has constituents.
    assert_err(world.reseed(id, &good[..5], &[0]), Error::BadParams);
    let mut seven = good.clone();
    seven.push((0, 4));
    assert_err(world.reseed(id, &seven, &[0]), Error::BadParams);
    // Each slot must hold the mint the spec names in that place.
    let mut swapped = good.clone();
    swapped.swap(0, 1);
    assert_err(world.reseed(id, &swapped, &[0]), Error::MintMismatch);
    let mut dropped = good.clone();
    dropped[4] = (0, 4);
    assert_err(world.reseed(id, &dropped, &[0]), Error::MintMismatch);
    let mut empty = good.clone();
    empty[5] = (0, 20);
    assert_err(world.reseed(id, &empty, &[0]), Error::MintMismatch);
    let mut beyond = good.clone();
    beyond[5] = (0, 150);
    assert_err(world.reseed(id, &beyond, &[0]), Error::BadParams);
    // The page must be there, and writable.
    assert_err(world.reseed(id, &good, &[]), Error::MissingPage);
    let mut read_only = world.reseed_ix(&reporter.pubkey(), id, (0, 0), 0, &good, &[0]);
    read_only.accounts[6] = r(board(0));
    assert_err(
        world.env.send(read_only, &[&reporter]),
        KitError::InvalidAccount,
    );
    // Something else where the payer, which keeps the pages' nonces, belongs.
    let mut no_payer = world.reseed_ix(&reporter.pubkey(), id, (0, 0), 0, &good, &[0]);
    no_payer.accounts[5] = r(registry());
    assert_err(
        world.env.send(no_payer, &[&reporter]),
        KitError::InvalidAccount,
    );
    // Data shorter or longer than it says.
    let ix = world.reseed_ix(&reporter.pubkey(), id, (0, 0), 0, &good, &[0]);
    let mut short = ix.clone();
    short.data.pop();
    assert_err(
        world.env.send(short, &[&reporter]),
        KitError::InvalidInstruction,
    );
    let mut long = ix.clone();
    long.data.push(0);
    assert_err(
        world.env.send(long, &[&reporter]),
        KitError::InvalidInstruction,
    );
    // A price age outside 5 to 900 seconds.
    for age in [1, 4, 901, u16::MAX] {
        assert_err(
            world.reseed_as(&reporter, id, (0, 0), age, &good, &[0]),
            Error::BadParams,
        );
    }
    // The state or level page of another index.
    let other = world.create_index(&IndexParams::default());
    world.init_state(other).unwrap();
    let mut wrong_state = ix.clone();
    wrong_state.accounts[3] = w(state(other));
    assert_err(
        world.env.send(wrong_state, &[&reporter]),
        KitError::InvalidAccount,
    );
    world.init_levels(1).unwrap();
    let mut wrong_page = ix.clone();
    wrong_page.accounts[4] = w(levels(1));
    assert_err(
        world.env.send(wrong_page, &[&reporter]),
        KitError::InvalidAccount,
    );

    // Nothing changed, and the right call still goes through.
    assert_eq!(
        (world.env.data(&state(id)), world.env.data(&board(0))),
        before
    );
    world.env.send(ix, &[&reporter]).unwrap();
    assert_eq!(world.state(id).epoch, 2);
}

#[test]
fn a_new_constituent_needs_a_fresh_price() {
    let (mut world, id) = moved();
    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights(&NEXT))
        .unwrap();
    let good = refs(&NEXT_SLOTS);
    // Thirty seconds is the limit by default.
    world.tick(30);
    world.reseed(id, &good, &[0]).unwrap();

    let (mut world, id) = moved();
    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights(&NEXT))
        .unwrap();
    world.tick(31);
    assert_err(world.reseed(id, &good, &[0]), Error::StalePrice);
    // Fresh prices for all but one new constituent are not enough.
    let fresh: Vec<(u8, u64)> = [0u8, 1, 2, 3, 5]
        .iter()
        .map(|slot| (*slot, world.token(0, *slot).price))
        .collect();
    world.price(0, &fresh);
    assert_err(world.reseed(id, &good, &[0]), Error::StalePrice);
    // A longer age can be asked for, and then holds for the index.
    let reporter = world.reporter_key();
    world
        .reseed_as(&reporter, id, (0, 0), 120, &good, &[0])
        .unwrap();
    assert_eq!(world.state(id).max_age_s, 120);
    world.tick(89);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).live, 6, "120 seconds old is still fresh");
    world.tick(1);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).live, 5);
}

#[test]
fn a_retired_or_unpriced_token_cannot_enter_an_index() {
    let (mut world, id) = moved();
    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights(&NEXT))
        .unwrap();
    let good = refs(&NEXT_SLOTS);
    world.retire_token(0, 6).unwrap();
    assert_err(world.reseed(id, &good, &[0]), Error::StalePrice);

    let (mut world, id) = moved();
    world.set_token(0, 7, mint(8)).unwrap();
    let mut set = weights(&NEXT);
    set[5].1 = 500;
    set[5].2 = 250;
    set.push((mint(8), 500, 250));
    world.set_weights(id, 2, WEIGHTS_EMERGENCY, &set).unwrap();
    let mut slots = good.clone();
    slots.push((0, 7));
    assert_err(world.reseed(id, &slots, &[0]), Error::StalePrice);
    world.price(0, &[(7, USD)]);
    world.reseed(id, &slots, &[0]).unwrap();
    assert_eq!(world.state(id).n, 7);
}

#[test]
fn reseed_needs_an_active_spec() {
    let mut world = World::local();
    world.tokens(&[USD, 2 * USD, 3 * USD, 4 * USD, 5 * USD]);
    world.init_levels(0).unwrap();
    let id = world.create_index(&IndexParams::default());
    world.init_state(id).unwrap();
    let five = refs(&[0, 1, 2, 3, 4]);
    let set: Vec<Weight> = FIVE
        .iter()
        .enumerate()
        .map(|(i, (sell, cap))| (mint(i as u8 + 1), *sell, *cap))
        .collect();
    // A draft has no constituents to seed.
    assert_err(world.reseed(id, &[], &[0]), Error::IndexNotActive);
    world.set_weights(id, 1, 0, &set[..4]).unwrap();
    assert_err(world.reseed(id, &[], &[0]), Error::IndexNotActive);
    world.set_weights(id, 1, 0, &set).unwrap();
    world.reseed(id, &five, &[0]).unwrap();

    let creator = world.creator.insecure_clone();
    world.retire_as(&creator, id).unwrap();
    assert_err(world.reseed(id, &five, &[0]), Error::IndexNotActive);
}

#[test]
fn a_suspended_index_comes_back_where_its_tokens_stand() {
    let (mut world, id) = moved();
    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights(&NEXT)[..4])
        .unwrap();
    assert_eq!(world.spec(id).status, status::SUSPENDED);
    assert_err(world.update_level(id, &[0]), Error::IndexNotActive);

    // A week later the first token is up another 10%; the index returns.
    reprice(
        &mut world,
        REBALANCE_INTERVAL,
        &[
            (0, USD * 121 / 100),
            (1, 2 * USD),
            (2, 3 * USD),
            (3, 4 * USD),
            (4, USD * 9 / 2),
            (5, 6 * USD),
            (6, 7 * USD),
        ],
    );
    world.set_weights(id, 2, 0, &weights(&NEXT)).unwrap();
    world.reseed(id, &refs(&NEXT_SLOTS), &[0]).unwrap();
    // 25% in a token now at 1.21, 10% in one at 0.9.
    assert_eq!(world.level(id).level, 1_042_500_000);
    assert_eq!(world.state(id).base_level, 1_042_500_000);
}

/// Nothing at `address`: what is left of a rollup-only account after the
/// rollup was reset.
fn wipe(world: &mut World, address: Address) {
    world
        .env
        .svm
        .set_account(address, Default::default())
        .unwrap();
    assert!(!world.env.exists(&address));
}

#[test]
fn retained_payer_only_replaces_provably_missing_pages() {
    let mut world = World::local();
    let reporter = world.reporter_key();
    let outsider = world.env.funded(Keypair::new());
    let old = [87; 8];
    for (kind, previous, new, target) in [
        (
            page_kind::TOKEN_BOARD,
            board_at(0, &old),
            board_nonce(0),
            board(0),
        ),
        (
            page_kind::LEVEL_BOARD,
            levels_at(0, &old),
            levels_nonce(0),
            levels(0),
        ),
    ] {
        world
            .init_page_with(&reporter, kind, 0, old, previous)
            .unwrap();
        assert_err(
            world.make_page(&reporter, kind, 0, new, target, Some(previous)),
            KitError::AlreadyInitialized,
        );
        wipe(&mut world, previous);
        assert_err(
            world.make_page(&reporter, kind, 0, new, target, Some(board(4))),
            KitError::AlreadyInitialized,
        );
        assert_err(
            world.make_page(&reporter, kind, 0, old, previous, Some(previous)),
            KitError::AlreadyInitialized,
        );
        assert_err(
            world.make_page(&outsider, kind, 0, new, target, Some(previous)),
            Error::Unauthorized,
        );
        world
            .make_page(&reporter, kind, 0, new, target, Some(previous))
            .unwrap();
        // A second reporter racing the first cannot displace its result.
        let other = [88; 8];
        let stale = if kind == page_kind::TOKEN_BOARD {
            board_at(0, &other)
        } else {
            levels_at(0, &other)
        };
        assert_err(
            world.make_page(&reporter, kind, 0, other, stale, Some(previous)),
            KitError::AlreadyInitialized,
        );
    }
    assert_eq!(world.payer().boards[0], board_nonce(0));
    assert_eq!(world.payer().levels[0], levels_nonce(0));
    world.init_state(1).unwrap();
    world.set_token(0, 0, mint(1)).unwrap();
    wipe(&mut world, state(1));
    assert_err(
        world.make_page(
            &reporter,
            page_kind::INDEX_STATE,
            1,
            old,
            state_at(1, &old),
            Some(state(1)),
        ),
        KitError::AlreadyInitialized,
    );
}

#[test]
fn after_a_reset_an_index_resumes_at_the_level_it_had() {
    let (mut world, id) = moved();
    world.update_level(id, &[0]).unwrap();
    let last = world.level(id);
    assert_eq!((last.level, last.cap_level), (1_015_000_000, 1_035_000_000));

    // The rollup loses its accounts. The spec, on Solana, is untouched, and
    // the delegated payer is what Solana holds of it, which no commit ever
    // changed: no page nonces. (Not seen on a real rollup: whether a
    // restart keeps ephemeral accounts is unobserved.)
    for address in [board(0), state(id), level_page(id)] {
        wipe(&mut world, address);
    }
    let mut payer_bytes = world.env.data(&payer());
    payer_bytes[core::mem::offset_of!(Payer, boards)..].fill(0);
    world.env.set_data(payer(), payer_bytes);
    world.tick(600);
    world.init_board(0).unwrap();
    world.init_levels(0).unwrap();
    world.init_state(id).unwrap();
    // Prices have moved on while the rollup was down.
    let prices = [USD * 12 / 10, 2 * USD, 3 * USD, 4 * USD, 4 * USD];
    for (slot, price) in prices.iter().enumerate() {
        world
            .set_token(0, slot as u8, mint(slot as u8 + 1))
            .unwrap();
        world.price(0, &[(slot as u8, *price)]);
    }
    assert_err(world.update_level(id, &[0]), Error::EpochMismatch);

    let reporter = world.reporter_key();
    world
        .reseed_as(
            &reporter,
            id,
            (last.level, last.cap_level),
            0,
            &refs(&[0, 1, 2, 3, 4]),
            &[0],
        )
        .unwrap();
    let level = world.level(id);
    assert_eq!(
        (level.level, level.cap_level, level.ema_level),
        (1_015_000_000, 1_035_000_000, 1_015_000_000)
    );
    assert_eq!((level.epoch, level.seq, level.index_id), (1, 1, id));
    let state = world.state(id);
    assert_eq!(
        (state.epoch, state.base_level, state.base_cap_level),
        (1, 1_015_000_000, 1_035_000_000)
    );
    assert_eq!(state.c[0].base_price, prices[0]);

    // And goes on from there under the spec's weights.
    reprice(
        &mut world,
        100,
        &[
            (0, USD * 12 / 10),
            (1, USD * 22 / 10),
            (2, 3 * USD),
            (3, 4 * USD),
            (4, 4 * USD),
        ],
    );
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).level, 1_040_375_000);
}

#[test]
fn a_new_state_starts_at_the_base_or_at_the_levels_given() {
    let mut world = World::local();
    world.tokens(&[USD, 2 * USD, 3 * USD, 4 * USD, 5 * USD]);
    world.init_levels(0).unwrap();
    let reporter = world.reporter_key();
    let set: Vec<Weight> = FIVE
        .iter()
        .enumerate()
        .map(|(i, (sell, cap))| (mint(i as u8 + 1), *sell, *cap))
        .collect();
    let five = refs(&[0, 1, 2, 3, 4]);
    for (resume, expected) in [
        ((0, 0), (1_000_000_000, 1_000_000_000)),
        ((2_345_678_901, 0), (2_345_678_901, 1_000_000_000)),
        ((0, 777), (1_000_000_000, 777)),
    ] {
        let id = world.create_index(&IndexParams::default());
        world.set_weights(id, 1, 0, &set).unwrap();
        world.init_state(id).unwrap();
        world
            .reseed_as(&reporter, id, resume, 0, &five, &[0])
            .unwrap();
        let level = world.level(id);
        assert_eq!((level.level, level.cap_level), expected);
    }
    // Three states hold each slot.
    assert_eq!(world.token(0, 0).refs, 3);
}

#[test]
fn an_index_can_move_between_board_pages() {
    // Tokens 1 to 5 on pages 0 and 1, then the same index over tokens on
    // pages 2 and 3, and beyond the four pages an index may use.
    let mut world = World::local();
    for page in 0..5 {
        world.init_board(page).unwrap();
    }
    world.init_levels(0).unwrap();
    let place = |world: &mut World, page: u8, slot: u8, m: u8, price: u64| {
        world.set_token(page, slot, mint(m)).unwrap();
        world.price(page, &[(slot, price)]);
    };
    for (m, page, slot) in [(1, 0, 10), (2, 0, 20), (3, 1, 30), (4, 1, 40), (5, 1, 50)] {
        place(&mut world, page, slot, m, USD);
    }
    for (m, page, slot) in [(11, 2, 1), (12, 2, 2), (13, 3, 3), (14, 3, 4), (15, 3, 5)] {
        place(&mut world, page, slot, m, 2 * USD);
    }

    let id = world.create_index(&IndexParams::default());
    let first: Vec<Weight> = (1..=5).map(|m| (mint(m), 2_000, 2_000)).collect();
    world.set_weights(id, 1, 0, &first).unwrap();
    world.init_state(id).unwrap();
    let old_refs = [(0, 10), (0, 20), (1, 30), (1, 40), (1, 50)];
    // Both pages are needed.
    assert_err(world.reseed(id, &old_refs, &[0]), Error::MissingPage);
    world.reseed(id, &old_refs, &[0, 1]).unwrap();
    assert_err(world.update_level(id, &[0]), Error::MissingPage);
    world.update_level(id, &[1, 0]).unwrap();

    // One old token gains 10% before the move: 1,020.
    world.tick(100);
    world.price(0, &[(10, USD * 11 / 10), (20, USD)]);
    world.price(1, &[(30, USD), (40, USD), (50, USD)]);
    for (page, slots) in [(2u8, vec![1u8, 2]), (3, vec![3, 4, 5])] {
        let prices: Vec<(u8, u64)> = slots.iter().map(|slot| (*slot, 2 * USD)).collect();
        world.price(page, &prices);
    }

    let second: Vec<Weight> = (11..=15).map(|m| (mint(m), 2_000, 2_000)).collect();
    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &second)
        .unwrap();
    let new_refs = [(2, 1), (2, 2), (3, 3), (3, 4), (3, 5)];
    // The pages it leaves are needed once more, to value the old weights.
    assert_err(world.reseed(id, &new_refs, &[2, 3]), Error::MissingPage);
    assert_err(world.reseed(id, &new_refs, &[0, 1, 2]), Error::MissingPage);
    world.reseed(id, &new_refs, &[0, 1, 2, 3]).unwrap();
    assert_eq!(world.level(id).level, 1_020_000_000);
    assert_eq!((world.token(0, 10).refs, world.token(1, 30).refs), (0, 0));
    assert_eq!((world.token(2, 1).refs, world.token(3, 5).refs), (1, 1));
    // From now on only the new pages.
    world.update_level(id, &[2, 3]).unwrap();
    world
        .schedule_crank(id, crank_kind::UPDATE_LEVEL, 40, 0, 2, &[3, 2])
        .unwrap();

    // Constituents on five pages are one page too many for the crank.
    place(&mut world, 4, 0, 16, USD);
    place(&mut world, 0, 0, 21, USD);
    place(&mut world, 1, 0, 22, USD);
    let spread: Vec<Weight> = [11, 13, 16, 21, 22]
        .iter()
        .map(|m| (mint(*m), 2_000, 2_000))
        .collect();
    world
        .set_weights(id, 3, WEIGHTS_EMERGENCY, &spread)
        .unwrap();
    let spread_refs = [(2, 1), (3, 3), (4, 0), (0, 0), (1, 0)];
    assert_err(
        world.reseed(id, &spread_refs, &[0, 1, 2, 3, 4]),
        Error::BadParams,
    );
}
