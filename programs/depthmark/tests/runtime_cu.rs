#![cfg(feature = "runtime-tests")]
//! Compute units of the largest index the program allows: 25 constituents
//! spread over 4 board pages. A crank runs `UpdateLevel` and `Roll` with
//! the default limit of 200,000 units an instruction, so both must fit
//! with room to spare.
//!
//! ```sh
//! cargo test -p depthmark --features runtime-tests --test runtime_cu -- --nocapture
//! ```

mod common;
use common::*;

/// Where token `i` (0-based) lives: 7, 6, 6 and 6 to a page.
fn place(i: u8, first_page: u8) -> (u8, u8) {
    match i {
        0..=6 => (first_page, i),
        7..=12 => (first_page + 1, i - 7),
        13..=18 => (first_page + 2, i - 13),
        _ => (first_page + 3, i - 19),
    }
}

/// Posts every token of the four pages from `first_page` at `price`.
fn price_all(world: &mut World, first_page: u8, price: u64) {
    for page in first_page..first_page + 4 {
        let count = if page == first_page { 7 } else { 6 };
        let prices: Vec<(u8, u64)> = (0..count).map(|slot| (slot, price)).collect();
        world.price(page, &prices);
    }
}

#[test]
fn the_largest_index_fits_a_crank() {
    let mut world = World::local();
    let init_board = world.init_board(0).unwrap();
    for page in 1..8 {
        world.init_board(page).unwrap();
    }
    let init_levels = world.init_levels(0).unwrap();
    // Mints 1 to 25 on pages 0 to 3, mints 101 to 125 on pages 4 to 7.
    for i in 0..25u8 {
        for (first_page, base) in [(0u8, 1u8), (4, 101)] {
            let (page, slot) = place(i, first_page);
            world.set_token(page, slot, mint(base + i)).unwrap();
        }
    }
    price_all(&mut world, 0, USD);
    price_all(&mut world, 4, USD);

    let id = world.create_index(&IndexParams {
        min_n: 25,
        top_n: 25,
        cap_bps: 400,
        ..IndexParams::default()
    });
    let weights =
        |base: u8| -> Vec<Weight> { (0..25).map(|i| (mint(base + i), 400, 400)).collect() };
    let refs =
        |first_page: u8| -> Vec<(u8, u8)> { (0..25).map(|i| place(i, first_page)).collect() };
    let set_weights = world.set_weights(id, 1, 0, &weights(1)).unwrap();
    let init_state = world.init_state(id).unwrap();
    let seed = world.reseed(id, &refs(0), &[0, 1, 2, 3]).unwrap();

    world.tick(100);
    price_all(&mut world, 0, USD * 11 / 10);
    let update = world.update_level(id, &[0, 1, 2, 3]).unwrap();
    assert_eq!(world.level(id).level, 1_100_000_000);

    world.tick(ROLL_INTERVAL);
    price_all(&mut world, 0, USD * 12 / 10);
    let roll = world.roll(id, &[0, 1, 2, 3]).unwrap();
    assert_eq!(world.level(id).level, 1_200_000_000);
    assert_eq!(world.weight_sums(id), (1_000_000_000, 1_000_000_000));

    // The heaviest instruction: 25 old constituents valued on four pages
    // and 25 new ones loaded from four others.
    price_all(&mut world, 4, USD);
    world
        .set_weights(id, 2, WEIGHTS_EMERGENCY, &weights(101))
        .unwrap();
    let rebalance = world
        .reseed(id, &refs(4), &[0, 1, 2, 3, 4, 5, 6, 7])
        .unwrap();
    assert_eq!(world.level(id).level, 1_200_000_000);
    assert_eq!((world.token(0, 0).refs, world.token(4, 0).refs), (0, 1));

    let schedule = world
        .schedule_crank(id, crank_kind::UPDATE_LEVEL, 600, 0, 1, &[4, 5, 6, 7])
        .unwrap();

    println!("compute units, 25 constituents on 4 pages (local mode):");
    let rows = [
        ("InitPage (token page)", &init_board),
        ("InitPage (level page)", &init_levels),
        ("InitPage (state)", &init_state),
        ("ScheduleCrank (checks only)", &schedule),
        ("SetWeights", &set_weights),
        ("Reseed (new state)", &seed),
        ("UpdateLevel", &update),
        ("Roll", &roll),
        ("Reseed (rebalance, 8 pages)", &rebalance),
    ];
    for (name, meta) in rows {
        println!("  {name:<28} {:>7}", meta.compute_units_consumed);
    }
    // A crank sets no limit of its own.
    assert!(update.compute_units_consumed < 100_000);
    assert!(roll.compute_units_consumed < 150_000);
    // Sent by the service, which can raise the limit; still under the default.
    assert!(rebalance.compute_units_consumed < 200_000);
    assert!(set_weights.compute_units_consumed < 50_000);
}
