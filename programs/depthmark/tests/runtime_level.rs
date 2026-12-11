#![cfg(feature = "runtime-tests")]
//! Levels against the built `depthmark.so`: seeding, `UpdateLevel`, the
//! stale and halt rules, `Roll`, the moving average, scheduling and closing.
//! Local mode.

mod common;
use common::*;

/// Moves the clock and posts every price of page 0 again, so all are fresh.
fn reprice(world: &mut World, seconds: i64, prices: &[u64]) {
    world.tick(seconds);
    let posts: Vec<(u8, u64)> = prices
        .iter()
        .enumerate()
        .map(|(slot, price)| (slot as u8, *price))
        .collect();
    world.price(0, &posts);
}

const FIVE_PRICES: [u64; 5] = [USD, 2 * USD, 3 * USD, 4 * USD, 5 * USD];

/// Seven tokens, so an index with a minimum of five can lose some.
const SEVEN: [(u16, u16); 7] = [
    (2_500, 3_000),
    (2_000, 2_500),
    (1_500, 1_500),
    (1_500, 1_000),
    (1_000, 1_000),
    (1_000, 500),
    (500, 500),
];
const SEVEN_PRICES: [u64; 7] = [USD; 7];

fn seven() -> (World, u32) {
    let mut world = World::local();
    world.tokens(&SEVEN_PRICES);
    let id = world.index(&SEVEN);
    (world, id)
}

/// Lets 31 seconds pass and posts only `fresh` again: every other price of
/// the seven is then too old.
fn only_fresh(world: &mut World, fresh: &[u8]) {
    world.tick(31);
    let posts: Vec<(u8, u64)> = fresh.iter().map(|slot| (*slot, USD)).collect();
    world.price(0, &posts);
}

fn outsider(world: &mut World) -> Keypair {
    world.env.funded(Keypair::new())
}

#[test]
fn a_new_index_starts_at_one_thousand() {
    let (world, id) = World::five();
    let now = world.now();
    let state = world.state(id);
    assert_eq!((state.n, state.epoch, state.id), (5, 1, id));
    assert_eq!(
        (state.base_level, state.base_cap_level, state.base_time),
        (BASE_LEVEL, BASE_LEVEL, now)
    );
    assert_eq!(state.max_age_s, DEFAULT_MAX_AGE_S);
    for (i, (sell, cap)) in FIVE.iter().enumerate() {
        assert_eq!(
            state.c[i],
            StateConstituent {
                mint: mint(i as u8 + 1).to_bytes(),
                base_price: FIVE_PRICES[i],
                dw_sell: u32::from(*sell) * 100_000,
                dw_cap: u32::from(*cap) * 100_000,
                page: 0,
                slot: i as u8,
                _pad: [0; 6],
            }
        );
        assert_eq!(world.token(0, i as u8).refs, 1, "the state holds the slot");
    }
    assert!(state.c[5..]
        .iter()
        .all(|c| *c == StateConstituent::default()));
    assert_eq!(world.weight_sums(id), (1_000_000_000, 1_000_000_000));

    assert_eq!(
        world.level(id),
        LevelSlot {
            index_id: id,
            epoch: 1,
            level: 1_000_000_000,
            cap_level: 1_000_000_000,
            ema_level: 1_000_000_000,
            publish_time: now,
            updated_at: now,
            seq: 1,
            conf_bps: 0,
            stale_bps: 0,
            live: 5,
            n: 5,
            flags: 0,
            state_nonce: state_nonce(id),
            _pad: 0,
        }
    );
}

#[test]
fn the_level_follows_prices_by_weight() {
    let (mut world, id) = World::five();
    // The 25% (40% by cap) token gains 10%.
    reprice(
        &mut world,
        100,
        &[USD * 11 / 10, 2 * USD, 3 * USD, 4 * USD, 5 * USD],
    );
    // Nothing moves until someone asks.
    assert_eq!(world.level(id).level, 1_000_000_000);
    world.update_level(id, &[0]).unwrap();
    let level = world.level(id);
    assert_eq!(
        (level.level, level.cap_level),
        (1_025_000_000, 1_040_000_000)
    );
    assert_eq!(
        (level.seq, level.publish_time, level.updated_at),
        (2, world.now(), world.now())
    );

    // The 10% (5% by cap) token loses 10%.
    reprice(
        &mut world,
        100,
        &[USD * 11 / 10, 2 * USD, 3 * USD, 4 * USD, USD * 9 / 2],
    );
    world.update_level(id, &[0]).unwrap();
    let level = world.level(id);
    assert_eq!(
        (level.level, level.cap_level, level.seq),
        (1_015_000_000, 1_035_000_000, 3)
    );
    // The state is not touched by an update.
    let state = world.state(id);
    assert_eq!((state.base_level, state.c[0].base_price), (BASE_LEVEL, USD));
}

#[test]
fn anyone_updates_a_level() {
    let (mut world, id) = World::five();
    reprice(
        &mut world,
        100,
        &[USD * 105 / 100, 2 * USD, 3 * USD, 4 * USD, 5 * USD],
    );
    let stranger = outsider(&mut world);
    let ix = world.update_level_ix(id, &[0]);
    world.env.send(ix, &[&stranger]).unwrap();
    assert_eq!(world.level(id).level, 1_012_500_000);
}

#[test]
fn the_average_closes_part_of_the_gap_each_update() {
    let (mut world, id) = World::five();
    let moved = [USD * 11 / 10, 2 * USD, 3 * USD, 4 * USD, 5 * USD];
    // 100 seconds at the new level: 100 / (300 + 100) of the 25 points.
    reprice(&mut world, 100, &moved);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).ema_level, 1_006_250_000);
    // 300 more: half of what is left.
    reprice(&mut world, 300, &moved);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).ema_level, 1_015_625_000);
    // Two updates in the same second leave the average where it is.
    world.update_level(id, &[0]).unwrap();
    let level = world.level(id);
    assert_eq!(
        (level.ema_level, level.level, level.seq),
        (1_015_625_000, 1_025_000_000, 4)
    );
    // And it follows the level down as well.
    reprice(&mut world, 100, &FIVE_PRICES);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(
        world.level(id).ema_level,
        1_015_625_000 - 15_625_000 * 100 / 400
    );
}

#[test]
fn confidence_is_the_weighted_confidence_of_the_prices() {
    let (mut world, id) = seven();
    world.tick(1);
    let now = world.now();
    // 100 bps on the 25% token, 200 bps on the 5% token.
    world
        .post(0, &[(0, USD, 100, now), (6, USD, 200, now)])
        .unwrap();
    world.update_level(id, &[0]).unwrap();
    let level = world.level(id);
    assert_eq!((level.conf_bps, level.flags, level.live), (35, 0, 7));
    // The oldest price in the level is one second older than the newest.
    assert_eq!(level.publish_time, now - 1);
}

#[test]
fn stale_weight_degrades_then_halts() {
    let (mut world, id) = seven();
    let read = |world: &World| {
        let level = world.level(id);
        (level.flags, level.stale_bps, level.live, level.conf_bps)
    };

    // 5% stale: published as usual, with the stale share as uncertainty.
    only_fresh(&mut world, &[0, 1, 2, 3, 4, 5]);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(read(&world), (0, 500, 6, 500));
    assert_eq!(world.level(id).publish_time, world.now());

    // Exactly 10% is not yet degraded; 15% is.
    only_fresh(&mut world, &[0, 1, 2, 3, 5, 6]);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(read(&world), (0, 1_000, 6, 1_000));
    only_fresh(&mut world, &[0, 1, 2, 3, 5]);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(read(&world), (FLAG_DEGRADED, 1_500, 5, 1_500));

    // Exactly 30% is degraded but still published.
    only_fresh(&mut world, &[0, 1, 4, 5, 6]);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(read(&world), (FLAG_DEGRADED, 3_000, 5, 3_000));
    let published = world.level(id);
    assert_eq!(published.updated_at, world.now());

    // 35% with five still live: halted by weight alone.
    only_fresh(&mut world, &[1, 2, 3, 5, 6]);
    world.update_level(id, &[0]).unwrap();
    let halted = world.level(id);
    assert_eq!(
        (halted.flags, halted.stale_bps, halted.live),
        (FLAG_DEGRADED | FLAG_HALTED, 3_500, 5)
    );
    // A halted level keeps everything it last published.
    assert_eq!(
        (
            halted.level,
            halted.cap_level,
            halted.ema_level,
            halted.conf_bps
        ),
        (
            published.level,
            published.cap_level,
            published.ema_level,
            published.conf_bps
        )
    );
    assert_eq!(
        (halted.publish_time, halted.updated_at, halted.seq),
        (published.publish_time, published.updated_at, published.seq)
    );

    // 25% stale but only four live, under the minimum of five: halted too.
    only_fresh(&mut world, &[0, 1, 2, 3]);
    world.update_level(id, &[0]).unwrap();
    let halted = world.level(id);
    assert_eq!(
        (halted.flags, halted.stale_bps, halted.live, halted.seq),
        (FLAG_DEGRADED | FLAG_HALTED, 2_500, 4, published.seq)
    );

    // Everything fresh again: the level resumes.
    only_fresh(&mut world, &[0, 1, 2, 3, 4, 5, 6]);
    world.update_level(id, &[0]).unwrap();
    let level = world.level(id);
    assert_eq!(read(&world), (0, 0, 7, 0));
    assert_eq!(
        (level.seq, level.publish_time, level.updated_at),
        (published.seq + 1, world.now(), world.now())
    );
}

#[test]
fn a_stale_price_keeps_contributing_its_last_value() {
    let (mut world, id) = seven();
    // The 5% token stops posting; the 25% token gains 10% meanwhile.
    world.tick(100);
    let mut prices: Vec<(u8, u64)> = (0..6).map(|slot| (slot, USD)).collect();
    prices[0].1 = USD * 11 / 10;
    world.price(0, &prices);
    world.update_level(id, &[0]).unwrap();
    let level = world.level(id);
    assert_eq!(
        (level.level, level.stale_bps, level.live),
        (1_025_000_000, 500, 6)
    );
}

#[test]
fn a_retired_token_counts_as_stale_at_its_last_price() {
    let (mut world, id) = seven();
    world.retire_token(0, 6).unwrap();
    world.update_level(id, &[0]).unwrap();
    let level = world.level(id);
    assert_eq!(
        (level.level, level.stale_bps, level.live, level.conf_bps),
        (1_000_000_000, 500, 6, 500)
    );
    // The state still holds the slot, so it cannot go to another token.
    assert_err(world.set_token(0, 6, mint(99)), Error::SlotInUse);
}

#[test]
fn update_level_refuses_an_index_that_is_not_live() {
    let mut world = World::local();
    world.tokens(&FIVE_PRICES);
    world.init_levels(0).unwrap();
    let weights: Vec<Weight> = FIVE
        .iter()
        .enumerate()
        .map(|(i, (sell, cap))| (mint(i as u8 + 1), *sell, *cap))
        .collect();
    let refs: Vec<(u8, u8)> = (0..5).map(|slot| (0, slot)).collect();

    // A draft has no weights.
    let id = world.create_index(&IndexParams::default());
    world.init_state(id).unwrap();
    assert_err(world.update_level(id, &[0]), Error::IndexNotActive);
    // Weights set, state not seeded yet.
    world.set_weights(id, 1, 0, &weights).unwrap();
    assert_err(world.update_level(id, &[0]), Error::EpochMismatch);
    assert_err(world.roll(id, &[0]), Error::EpochMismatch);
    world.reseed(id, &refs, &[0]).unwrap();
    world.update_level(id, &[0]).unwrap();

    // New weights on Solana that the rollup has not loaded: the old state
    // must not go on publishing under the new epoch.
    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights)
        .unwrap();
    assert_err(world.update_level(id, &[0]), Error::EpochMismatch);
    assert_err(world.roll(id, &[0]), Error::EpochMismatch);
    world.reseed(id, &refs, &[0]).unwrap();
    world.update_level(id, &[0]).unwrap();

    // Suspended, then retired.
    world
        .set_weights(id, 3, WEIGHTS_EMERGENCY, &weights[..4])
        .unwrap();
    assert_err(world.update_level(id, &[0]), Error::IndexNotActive);
    assert_err(world.roll(id, &[0]), Error::IndexNotActive);
    let creator = world.creator.insecure_clone();
    world.retire_as(&creator, id).unwrap();
    assert_err(world.update_level(id, &[0]), Error::IndexNotActive);
    assert_eq!(world.level(id).seq, 4, "nothing was published since");
}

#[test]
fn update_level_refuses_wrong_accounts() {
    let (mut world, id) = World::five();
    let other = world.index(&FIVE);
    assert_eq!((id, other), (1, 2));
    world.init_board(1).unwrap();
    world.init_levels(1).unwrap();
    let send = |world: &mut World, accounts: Vec<AccountMeta>| {
        world
            .env
            .send_payer(world.env.ix(vec![UPDATE_LEVEL], accounts))
    };
    let good = vec![
        r(spec(id)),
        r(state(id)),
        w(level_page(id)),
        r(payer()),
        r(board(0)),
    ];

    let with = |index: usize, meta: AccountMeta| {
        let mut accounts = good.clone();
        accounts[index] = meta;
        accounts
    };
    // The state or the spec of another index.
    assert_err(
        send(&mut world, with(1, r(state(other)))),
        KitError::InvalidAccount,
    );
    assert_err(
        send(&mut world, with(0, r(spec(other)))),
        KitError::InvalidAccount,
    );
    // Something that is not a spec, a state or a level page at all.
    assert_err(
        send(&mut world, with(0, r(registry()))),
        KitError::InvalidAccount,
    );
    assert_err(
        send(&mut world, with(1, r(board(0)))),
        KitError::InvalidAccount,
    );
    assert_err(
        send(&mut world, with(2, w(board(0)))),
        KitError::InvalidAccount,
    );
    // A level page, but not the one this index lives in; or read-only.
    assert_err(
        send(&mut world, with(2, w(levels(1)))),
        KitError::InvalidAccount,
    );
    assert_err(
        send(&mut world, with(2, r(level_page(id)))),
        KitError::InvalidAccount,
    );
    // Something else where the payer belongs: the pages' nonces are its.
    assert_err(
        send(&mut world, with(3, r(registry()))),
        KitError::InvalidAccount,
    );
    // The index's board page missing, replaced by another, or given twice.
    assert_err(send(&mut world, good[..4].to_vec()), Error::MissingPage);
    assert_err(send(&mut world, with(4, r(board(1)))), Error::MissingPage);
    let mut twice = good.clone();
    twice.push(r(board(0)));
    assert_err(send(&mut world, twice), Error::BadParams);
    assert_err(
        send(&mut world, with(4, r(level_page(id)))),
        KitError::InvalidAccount,
    );
    // More board pages than an instruction takes.
    let mut many = good.clone();
    for page in 1..=8 {
        if page > 1 {
            world.init_board(page).unwrap();
        }
        many.push(r(board(page)));
    }
    assert_err(send(&mut world, many), Error::BadParams);
    assert_err(
        send(&mut world, good[..2].to_vec()),
        rollup_kit::pinocchio::error::ProgramError::NotEnoughAccountKeys,
    );

    assert_eq!(world.level(id).seq, 1);
    // An extra page the index does not use is harmless.
    let mut extra = good.clone();
    extra.push(r(board(1)));
    send(&mut world, extra).unwrap();
    assert_eq!(world.level(id).seq, 2);
}

#[test]
fn a_slot_that_no_longer_holds_the_mint_stops_the_level() {
    // The program never lets a held slot change its token. If the page is
    // lost and rebuilt differently (a rollup reset), the level must stop
    // rather than follow another token's price.
    let (mut world, id) = World::five();
    let mut page = world.env.data(&board(0));
    let slot_offset = 16 + 64 * 2;
    page[slot_offset..slot_offset + 32].copy_from_slice(mint(77).as_ref());
    world.env.set_data(board(0), page);
    assert_err(world.update_level(id, &[0]), Error::MintMismatch);
    world.tick(ROLL_INTERVAL);
    assert_err(world.roll(id, &[0]), Error::MintMismatch);
    assert_eq!(world.level(id).seq, 1);
}

#[test]
fn a_roll_moves_the_base_without_moving_the_level() {
    let (mut world, id) = World::five();
    let seeded = world.now();
    let moved = [USD * 11 / 10, 2 * USD, 3 * USD, 4 * USD, 5 * USD];

    // One second short of a day.
    reprice(&mut world, ROLL_INTERVAL - 1, &moved);
    assert_err(world.roll(id, &[0]), Error::RollTooSoon);
    world.update_level(id, &[0]).unwrap();
    let before = world.level(id);
    assert_eq!(
        (before.level, before.cap_level),
        (1_025_000_000, 1_040_000_000)
    );

    world.tick(1);
    world.price(
        0,
        &[
            (0, moved[0]),
            (1, moved[1]),
            (2, moved[2]),
            (3, moved[3]),
            (4, moved[4]),
        ],
    );
    // Anyone may roll.
    let stranger = outsider(&mut world);
    let ix = world.roll_ix(id, &[0]);
    world.env.send(ix, &[&stranger]).unwrap();

    let state = world.state(id);
    assert_eq!(
        (state.base_level, state.base_cap_level, state.base_time),
        (1_025_000_000, 1_040_000_000, seeded + ROLL_INTERVAL)
    );
    assert_eq!((state.epoch, state.n), (1, 5));
    // What buy-and-hold made of 25/25/20/20/10 and 40/30/15/10/5 after the
    // first token gained 10%, in billionths. Rounding left 2 and 1 over,
    // which went to the largest weight.
    let sell: Vec<u32> = state.c[..5].iter().map(|c| c.dw_sell).collect();
    let cap: Vec<u32> = state.c[..5].iter().map(|c| c.dw_cap).collect();
    assert_eq!(
        sell,
        [
            268_292_684,
            243_902_439,
            195_121_951,
            195_121_951,
            97_560_975
        ]
    );
    assert_eq!(
        cap,
        [
            423_076_924,
            288_461_538,
            144_230_769,
            96_153_846,
            48_076_923
        ]
    );
    assert_eq!(world.weight_sums(id), (1_000_000_000, 1_000_000_000));
    for (i, price) in moved.iter().enumerate() {
        assert_eq!(state.c[i].base_price, *price);
        assert_eq!((state.c[i].page, state.c[i].slot), (0, i as u8));
    }

    let after = world.level(id);
    assert_eq!(
        (after.level, after.cap_level),
        (before.level, before.cap_level),
        "a roll does not move the level"
    );
    assert_eq!(after.seq, before.seq + 1);
    assert_err(world.roll(id, &[0]), Error::RollTooSoon);

    // The drifted weights keep buy-and-hold: the second token, a quarter of
    // the index at the start, gains 10%. Exactly 1,050 but for one atom of
    // rounding.
    reprice(
        &mut world,
        100,
        &[moved[0], USD * 22 / 10, 3 * USD, 4 * USD, 5 * USD],
    );
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).level, 1_049_999_999);
}

#[test]
fn a_roll_needs_every_price_fresh() {
    let (mut world, id) = seven();
    world.tick(ROLL_INTERVAL);
    // Six of seven: the index would still publish, but must not rebase on
    // a price nobody vouches for.
    let prices: Vec<(u8, u64)> = (0..6).map(|slot| (slot, USD)).collect();
    world.price(0, &prices);
    assert_err(world.roll(id, &[0]), Error::StalePrice);
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).live, 6);
    world.price(0, &[(6, USD)]);
    world.roll(id, &[0]).unwrap();
    assert_eq!(world.state(id).base_time, world.now());
}

#[test]
fn schedule_crank_checks_everything_in_local_mode() {
    let (mut world, id) = World::five();
    world.init_board(1).unwrap();
    let reporter = world.reporter_key();
    world
        .schedule_crank(id, crank_kind::UPDATE_LEVEL, 40, 0, 1, &[0])
        .unwrap();
    world
        .schedule_crank(id, crank_kind::ROLL, 1_728_000, 30, 2, &[0])
        .unwrap();
    // The state keeps each kind's nonce, the tail of its crank's seed.
    assert_eq!(world.state(id).cranks, [crank_nonce(1), crank_nonce(2)]);
    // A nonce of zeros is refused: zeros mean "none scheduled".
    let mut zero = world.schedule_crank_ix(&reporter.pubkey(), id, 0, 40, 0, 1, &[0]);
    zero.data[18..26].fill(0);
    assert_err(world.env.send(zero, &[&reporter]), KitError::InvalidValue);
    // The state must be writable now: it keeps the nonce.
    let mut read_only = world.schedule_crank_ix(&reporter.pubkey(), id, 0, 40, 0, 3, &[0]);
    read_only.accounts[3] = r(state(id));
    assert_err(
        world.env.send(read_only, &[&reporter]),
        KitError::InvalidAccount,
    );
    assert_eq!(world.state(id).cranks, [crank_nonce(1), crank_nonce(2)]);

    assert_err(
        world.schedule_crank(id, 2, 40, 0, 1, &[0]),
        Error::BadParams,
    );
    assert_err(
        world.schedule_crank(id, crank_kind::UPDATE_LEVEL, 0, 0, 1, &[0]),
        Error::BadParams,
    );
    // Exactly the pages the index draws from: none missing, none extra.
    assert_err(
        world.schedule_crank(id, crank_kind::UPDATE_LEVEL, 40, 0, 1, &[]),
        Error::MissingPage,
    );
    assert_err(
        world.schedule_crank(id, crank_kind::UPDATE_LEVEL, 40, 0, 1, &[1]),
        Error::MissingPage,
    );
    assert_err(
        world.schedule_crank(id, crank_kind::UPDATE_LEVEL, 40, 0, 1, &[0, 1]),
        Error::BadParams,
    );
    for key in [outsider(&mut world), world.admin_key()] {
        let ix = world.schedule_crank_ix(&key.pubkey(), id, 0, 40, 0, 1, &[0]);
        assert_err(world.env.send(ix, &[&key]), Error::Unauthorized);
    }
    // Trailing data.
    let mut long = world.schedule_crank_ix(&reporter.pubkey(), id, 0, 40, 0, 1, &[0]);
    long.data.push(0);
    assert_err(
        world.env.send(long, &[&reporter]),
        KitError::InvalidInstruction,
    );
    // Not for an index that is not live.
    let draft = world.create_index(&IndexParams::default());
    world.init_state(draft).unwrap();
    assert_err(
        world.schedule_crank(draft, crank_kind::UPDATE_LEVEL, 40, 0, 1, &[]),
        Error::IndexNotActive,
    );
}

#[test]
fn cancel_crank_checks_everything_in_local_mode() {
    let (mut world, id) = World::five();
    let reporter = world.reporter_key();
    world.cancel_crank(crank_kind::UPDATE_LEVEL, id, 1).unwrap();
    let crank = World::crank_address(crank_kind::UPDATE_LEVEL, id, 1);
    for key in [outsider(&mut world), world.admin_key()] {
        let ix = world.cancel_crank_ix(&key.pubkey(), crank);
        assert_err(world.env.send(ix, &[&key]), Error::Unauthorized);
    }
    // Not the payer. The vault and the Magic and Hydra programs are checked
    // by the kit's `crank::cancel`, which only rollup mode calls
    // (runtime_rollup).
    let mut not_payer = world.cancel_crank_ix(&reporter.pubkey(), crank);
    not_payer.accounts[2] = w(registry());
    assert_err(
        world.env.send(not_payer, &[&reporter]),
        KitError::InvalidAccount,
    );
}

#[test]
fn close_state_needs_a_retired_index_and_lets_go_of_its_slots() {
    let (mut world, id) = World::five();
    let reporter = world.reporter_key();
    let creator = world.creator.insecure_clone();
    let admin = world.admin_key();
    assert_err(world.close_state_as(&reporter, id, &[0]), Error::NotRetired);
    world.retire_as(&creator, id).unwrap();

    assert_err(
        world.close_state_as(&creator, id, &[0]),
        Error::Unauthorized,
    );
    assert_err(world.close_state_as(&admin, id, &[0]), Error::Unauthorized);
    // The pages must come along, writable, so the slots can be let go.
    assert_err(world.close_state_as(&reporter, id, &[]), Error::MissingPage);
    assert_eq!(world.token(0, 0).refs, 1);

    let rent = world.env.lamports(&state(id));
    let before = world.env.lamports(&reporter.pubkey());
    world.close_state_as(&reporter, id, &[0]).unwrap();
    assert!(!world.env.exists(&state(id)));
    assert_eq!(
        world.env.lamports(&reporter.pubkey()),
        before + rent - 5_000
    );
    assert_eq!(
        world.level(id),
        LevelSlot::default(),
        "no level is left to read"
    );
    for slot in 0..5 {
        assert_eq!(world.token(0, slot).refs, 0);
    }
    // The slots are free again once retired.
    world.retire_token(0, 0).unwrap();
    world.set_token(0, 0, mint(50)).unwrap();
}

#[test]
fn close_state_works_after_the_spec_is_gone() {
    let (mut world, id) = World::five();
    let other = world.index(&FIVE);
    let reporter = world.reporter_key();
    let admin = world.admin_key();
    world.retire_as(&admin, id).unwrap();
    world.close_index_as(&admin, id, admin.pubkey()).unwrap();
    assert!(!world.env.exists(&spec(id)));

    // The live spec of another index does not stand in for the closed one.
    let accounts = |spec_address: Address| {
        vec![
            ws(reporter.pubkey()),
            r(registry()),
            r(spec_address),
            w(state(id)),
            w(level_page(id)),
            w(payer()),
            w(MAGIC_VAULT),
            r(MAGIC_PROGRAM),
            w(board(0)),
        ]
    };
    for wrong in [spec(other), registry(), reporter.pubkey()] {
        let ix = world.env.ix(vec![CLOSE_STATE], accounts(wrong));
        assert_err(world.env.send(ix, &[&reporter]), KitError::InvalidAccount);
    }
    world.close_state_as(&reporter, id, &[0]).unwrap();
    assert!(!world.env.exists(&state(id)));
    // The other index is untouched and still holds its slots.
    assert_eq!(world.token(0, 0).refs, 1);
    world.update_level(other, &[0]).unwrap();
    assert_eq!(world.level(other).seq, 2);
}

/// Every instruction finds a page through the nonce the payer keeps for it
/// and a state through the nonce its level slot keeps. The same bytes at
/// the PDA of any other nonce, with that PDA's own bump (what a page or a
/// state made at another nonce would look like), are refused everywhere.
#[test]
fn an_account_at_a_nonce_its_parent_does_not_keep_is_refused() {
    let (mut world, id) = World::five();
    let other = [9; 8];
    // A copy of `address` at the PDA of `seeds` and the other nonce.
    let stray = |world: &mut World, address: Address, seeds: &[&[u8]]| {
        let seeds: Vec<&[u8]> = seeds.iter().copied().chain([&other[..]]).collect();
        let (at, bump) = Address::find_program_address(&seeds, &ID);
        let mut bytes = world.env.data(&address);
        bytes[9] = bump;
        world.env.install(at, bytes, ID);
        at
    };
    let page = stray(&mut world, board(0), &[BOARD_SEED, &[0]]);
    let levels_page = stray(
        &mut world,
        level_page(id),
        &[LEVELS_SEED, &(page_of(id) as u16).to_le_bytes()],
    );
    let state_copy = stray(&mut world, state(id), &[STATE_SEED, &id.to_le_bytes()]);

    world.tick(1);
    let reporter = world.reporter_key();
    let mut post = world.post_ix(&reporter.pubkey(), 0, &[(0, USD, 0, world.now())]);
    post.accounts[3] = w(page);
    assert_err(world.env.send(post, &[&reporter]), KitError::InvalidAccount);
    let good = world.update_level_ix(id, &[0]);
    for (index, wrong) in [(1, r(state_copy)), (2, w(levels_page)), (4, r(page))] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send_payer(bad), KitError::InvalidAccount);
    }
    world
        .env
        .send_payer(good)
        .expect("the accounts the parents name");
}
