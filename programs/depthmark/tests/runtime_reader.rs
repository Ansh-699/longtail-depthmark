#![cfg(feature = "runtime-tests")]
//! `depthmark-reader` as another program uses it. `programs/consumer` is
//! built for SBF and loaded next to Depthmark; it calls `read` on a level
//! page and the payer that keeps the page's nonce, and returns what it got,
//! or fails with the reader's error.

mod common;
use common::*;
use depthmark_reader::{Error as ReadError, Level};

const CONSUMER: Address = Address::new_from_array([0xC0; 32]);

fn with_consumer(mut world: World) -> World {
    world
        .env
        .add_program(CONSUMER, program_so!("level_consumer"));
    world
}

/// What the consumer was asked to read.
#[derive(Clone, Copy)]
struct Ask {
    page: Address,
    payer: Address,
    program: Address,
    index_id: u32,
    max_age_s: u32,
    max_conf_bps: u16,
}

impl Ask {
    fn of(id: u32) -> Self {
        Self {
            page: level_page(id),
            payer: payer(),
            program: ID,
            index_id: id,
            max_age_s: 30,
            max_conf_bps: 200,
        }
    }
}

fn ask(world: &mut World, ask: Ask) -> Result<Level, String> {
    let mut data = ask.program.to_bytes().to_vec();
    data.extend_from_slice(&ask.index_id.to_le_bytes());
    data.extend_from_slice(&ask.max_age_s.to_le_bytes());
    data.extend_from_slice(&ask.max_conf_bps.to_le_bytes());
    let meta = world.env.send_payer(Instruction {
        program_id: CONSUMER,
        accounts: vec![r(ask.page), r(ask.payer)],
        data,
    })?;
    let out = meta.return_data.data;
    assert_eq!(out.len(), 26, "the consumer returns a level");
    Ok(Level {
        level: u64::from_le_bytes(out[0..8].try_into().unwrap()),
        ema: u64::from_le_bytes(out[8..16].try_into().unwrap()),
        conf_bps: u16::from_le_bytes(out[16..18].try_into().unwrap()),
        publish_time: i64::from_le_bytes(out[18..26].try_into().unwrap()),
    })
}

#[track_caller]
fn refused(result: Result<Level, String>, error: ReadError) {
    match result {
        Ok(level) => panic!("expected {error:?}, got {level:?}"),
        Err(text) => {
            let expected = format!("Custom({})", error as u32);
            let failure = text.split(" | ").next().unwrap_or_default();
            assert!(
                failure.contains(&expected),
                "expected {error:?}, got {text}"
            );
        }
    }
}

/// The five-token index after a 10% gain of its first token, updated.
fn live() -> (World, u32) {
    let (world, id) = World::five();
    let mut world = with_consumer(world);
    world.tick(100);
    world.price(
        0,
        &[
            (0, USD * 11 / 10),
            (1, 2 * USD),
            (2, 3 * USD),
            (3, 4 * USD),
            (4, 5 * USD),
        ],
    );
    world.update_level(id, &[0]).unwrap();
    (world, id)
}

#[test]
fn a_consumer_reads_the_level_the_board_holds() {
    let (mut world, id) = live();
    let published = world.level(id);
    let level = ask(&mut world, Ask::of(id)).unwrap();
    assert_eq!(
        level,
        Level {
            level: 1_025_000_000,
            ema: 1_006_250_000,
            conf_bps: 0,
            publish_time: world.now(),
        }
    );
    assert_eq!(
        (level.level, level.ema, level.publish_time),
        (published.level, published.ema_level, published.publish_time)
    );
}

#[test]
fn only_a_level_page_of_the_depthmark_program_is_read() {
    let (mut world, id) = live();
    let good = Ask::of(id);
    // Other accounts of the program.
    for page in [board(0), registry(), spec(id), state(id)] {
        refused(
            ask(&mut world, Ask { page, ..good }),
            ReadError::NotALevelBoard,
        );
    }
    // The same bytes under another program, or under the right program at
    // an address that is not the page's.
    let bytes = world.env.data(&level_page(id));
    let foreign = Address::new_from_array([0xF0; 32]);
    world.env.install(foreign, bytes.clone(), CONSUMER);
    refused(
        ask(
            &mut world,
            Ask {
                page: foreign,
                ..good
            },
        ),
        ReadError::NotALevelBoard,
    );
    let misplaced = Address::new_from_array([0xF1; 32]);
    world.env.install(misplaced, bytes.clone(), ID);
    refused(
        ask(
            &mut world,
            Ask {
                page: misplaced,
                ..good
            },
        ),
        ReadError::NotALevelBoard,
    );
    // The page's bytes at the PDA of a nonce the payer does not keep, with
    // that PDA's own bump: a page only the payer's nonce names is read.
    let other = [9; 8];
    let (stray, bump) = Address::find_program_address(
        &[LEVELS_SEED, &(page_of(id) as u16).to_le_bytes(), &other],
        &ID,
    );
    let mut stray_bytes = bytes.clone();
    stray_bytes[9] = bump;
    world.env.install(stray, stray_bytes, ID);
    refused(
        ask(
            &mut world,
            Ask {
                page: stray,
                ..good
            },
        ),
        ReadError::NotALevelBoard,
    );
    // Something else where the payer belongs, or the payer's bytes where
    // they are not the payer.
    for payer in [registry(), level_page(id)] {
        refused(
            ask(&mut world, Ask { payer, ..good }),
            ReadError::NotALevelBoard,
        );
    }
    let fake_payer = Address::new_from_array([0xF2; 32]);
    world.env.install(fake_payer, world.env.data(&payer()), ID);
    refused(
        ask(
            &mut world,
            Ask {
                payer: fake_payer,
                ..good
            },
        ),
        ReadError::NotALevelBoard,
    );
    // A consumer configured with the wrong program id reads nothing.
    refused(
        ask(
            &mut world,
            Ask {
                program: CONSUMER,
                ..good
            },
        ),
        ReadError::NotALevelBoard,
    );
    // An account that does not exist.
    refused(
        ask(
            &mut world,
            Ask {
                page: levels(9),
                ..good
            },
        ),
        ReadError::NotALevelBoard,
    );
    ask(&mut world, good).unwrap();
}

#[test]
fn a_page_the_program_no_longer_owns_is_not_read() {
    // The page's own address and bytes, in another program's hands (on
    // Solana a delegated account is owned by the delegation program).
    let (mut world, id) = live();
    ask(&mut world, Ask::of(id)).unwrap();
    world.env.set_owner(level_page(id), DELEGATION_PROGRAM);
    refused(ask(&mut world, Ask::of(id)), ReadError::NotALevelBoard);
    world.env.set_owner(level_page(id), ID);
    ask(&mut world, Ask::of(id)).unwrap();
    // Nor through a payer another program holds: Solana's copy of the
    // delegated payer belongs to the delegation program.
    world.env.set_owner(payer(), DELEGATION_PROGRAM);
    refused(ask(&mut world, Ask::of(id)), ReadError::NotALevelBoard);
    world.env.set_owner(payer(), ID);
    ask(&mut world, Ask::of(id)).unwrap();
}

#[test]
fn a_slot_that_holds_another_index_is_not_this_index() {
    // The program never writes one index into another's slot; a reader
    // still takes the level only from a slot that names the index asked.
    let (mut world, id) = live();
    let offset = core::mem::offset_of!(LevelBoard, slots)
        + slot_of(id) * size_of::<LevelSlot>()
        + core::mem::offset_of!(LevelSlot, index_id);
    let mut bytes = world.env.data(&level_page(id));
    assert_eq!(bytes[offset..offset + 4], id.to_le_bytes());
    bytes[offset..offset + 4].copy_from_slice(&(id + SLOTS_PER_PAGE).to_le_bytes());
    world.env.set_data(level_page(id), bytes);
    assert_ne!(world.level(id).seq, 0);
    refused(ask(&mut world, Ask::of(id)), ReadError::UnknownIndex);
}

#[test]
fn an_index_is_read_from_its_own_page_and_slot() {
    let (mut world, id) = live();
    // Jump the registry's counter so the next index lands on page 1.
    let mut registry_bytes = world.env.data(&registry());
    registry_bytes[12..16].copy_from_slice(&129u32.to_le_bytes());
    world.env.set_data(registry(), registry_bytes);
    world.tick(1);
    world.price(
        0,
        &[
            (0, USD * 11 / 10),
            (1, 2 * USD),
            (2, 3 * USD),
            (3, 4 * USD),
            (4, 5 * USD),
        ],
    );
    let far = world.index(&FIVE);
    assert_eq!((far, page_of(far), slot_of(far)), (130, 1, 2));
    assert_eq!(level_page(far), levels(1));
    world.tick(100);
    world.price(
        0,
        &[
            (0, USD * 11 / 10),
            (1, USD * 22 / 10),
            (2, 3 * USD),
            (3, 4 * USD),
            (4, 5 * USD),
        ],
    );
    world.update_level(far, &[0]).unwrap();
    world.update_level(id, &[0]).unwrap();

    assert_eq!(ask(&mut world, Ask::of(far)).unwrap().level, 1_025_000_000);
    assert_eq!(ask(&mut world, Ask::of(id)).unwrap().level, 1_050_000_000);
    // The other index's page is a level page, but not this index's.
    refused(
        ask(
            &mut world,
            Ask {
                page: levels(0),
                ..Ask::of(far)
            },
        ),
        ReadError::WrongPage,
    );
    refused(
        ask(
            &mut world,
            Ask {
                page: levels(1),
                ..Ask::of(id)
            },
        ),
        ReadError::WrongPage,
    );
    // Slots nobody published: the neighbours, and index 0.
    for unknown in [0, 2, 127, 129, 131] {
        refused(ask(&mut world, Ask::of(unknown)), ReadError::UnknownIndex);
    }
}

#[test]
fn an_old_or_uncertain_level_is_refused() {
    let (mut world, id) = live();
    let good = Ask::of(id);
    // Thirty seconds after the oldest price is the limit asked for.
    world.tick(30);
    ask(&mut world, good).unwrap();
    world.tick(1);
    refused(ask(&mut world, good), ReadError::Stale);
    // A consumer may ask for less, or accept more.
    ask(
        &mut world,
        Ask {
            max_age_s: 31,
            ..good
        },
    )
    .unwrap();
    refused(
        ask(
            &mut world,
            Ask {
                max_age_s: 0,
                ..good
            },
        ),
        ReadError::Stale,
    );
    // Updating without new prices does not make the level younger: its
    // publish time is the oldest price in it.
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).flags, FLAG_HALTED | FLAG_DEGRADED);
    refused(ask(&mut world, good), ReadError::Halted);

    // Fresh prices with 150 bps of uncertainty on every token.
    world.tick(1);
    let now = world.now();
    let prices = [USD * 11 / 10, 2 * USD, 3 * USD, 4 * USD, 5 * USD];
    let posts: Vec<Post> = prices
        .iter()
        .enumerate()
        .map(|(slot, price)| (slot as u8, *price, 150, now))
        .collect();
    world.post(0, &posts).unwrap();
    world.update_level(id, &[0]).unwrap();
    assert_eq!(world.level(id).conf_bps, 150);
    assert_eq!(ask(&mut world, good).unwrap().conf_bps, 150);
    refused(
        ask(
            &mut world,
            Ask {
                max_conf_bps: 149,
                ..good
            },
        ),
        ReadError::ConfidenceTooWide,
    );
    ask(
        &mut world,
        Ask {
            max_conf_bps: 150,
            ..good
        },
    )
    .unwrap();
}

#[test]
fn a_halted_level_is_refused_even_while_its_last_price_is_young() {
    // Seven tokens; two holding 35% of the weight stop posting. The level
    // halts and keeps its last publish time, which is still inside the
    // consumer's age limit: the halt flag alone must refuse it.
    let mut world = with_consumer(World::local());
    world.tokens(&[USD; 7]);
    let id = world.index(&[
        (2_500, 3_000),
        (2_000, 2_500),
        (1_500, 1_500),
        (1_500, 1_000),
        (1_000, 1_000),
        (1_000, 500),
        (500, 500),
    ]);
    let generous = Ask {
        max_age_s: 3_600,
        max_conf_bps: 10_000,
        ..Ask::of(id)
    };
    ask(&mut world, generous).unwrap();
    world.tick(31);
    let fresh: Vec<(u8, u64)> = [1u8, 2, 3, 5, 6].iter().map(|slot| (*slot, USD)).collect();
    world.price(0, &fresh);
    world.update_level(id, &[0]).unwrap();
    assert_ne!(world.level(id).flags & FLAG_HALTED, 0);
    refused(ask(&mut world, generous), ReadError::Halted);
}

#[test]
fn a_closed_index_has_no_level() {
    let (mut world, id) = live();
    ask(&mut world, Ask::of(id)).unwrap();
    let (admin, reporter) = (world.admin_key(), world.reporter_key());
    world.retire_as(&admin, id).unwrap();
    // Retired: the last level ages out on its own.
    ask(&mut world, Ask::of(id)).unwrap();
    world.close_state_as(&reporter, id, &[0]).unwrap();
    refused(ask(&mut world, Ask::of(id)), ReadError::UnknownIndex);
}
