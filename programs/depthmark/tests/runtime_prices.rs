#![cfg(feature = "runtime-tests")]
//! The token board against the built `depthmark.so`: creating the
//! rollup-only accounts, naming tokens and posting prices. Local mode, so
//! the accounts are ordinary program accounts.

mod common;
use common::*;
use rollup_kit::reference::{check_post, Slot};

/// What a refused post leaves in a slot's flags.
fn rejected(error: Error) -> u16 {
    TOKEN_REJECTED | ((error as u16 & 0xFF) << 8)
}

/// A world with board page 0 and `mint(1)`, `mint(2)` in slots 0 and 1.
fn setup() -> World {
    let mut world = World::local();
    world.init_board(0).unwrap();
    world.set_token(0, 0, mint(1)).unwrap();
    world.set_token(0, 1, mint(2)).unwrap();
    world
}

fn outsider(world: &mut World) -> Keypair {
    world.env.funded(Keypair::new())
}

#[test]
fn init_page_creates_each_kind_once() {
    let mut world = World::local();
    world.init_board(3).unwrap();
    let page = world.env.get::<TokenBoard>(&board(3));
    assert_eq!((page.disc, page.version, page.page), (*b"DMTOKENS", 1, 3));
    assert_eq!(world.env.data(&board(3)).len(), 9_616);
    assert!(page.slots.iter().all(|slot| *slot == TokenSlot::default()));

    world.init_levels(13).unwrap();
    let page = world.env.get::<LevelBoard>(&levels(13));
    assert_eq!((page.disc, page.page), (*b"DMLEVELS", 13));
    assert_eq!(world.env.data(&levels(13)).len(), 9_232);

    // An index on level page 13.
    let id = 13 * SLOTS_PER_PAGE + 5;
    world.init_state(id).unwrap();
    let state = world.state(id);
    assert_eq!(
        (state.disc, state.id, state.n, state.epoch, state.cranks),
        (*b"DMSTATE_", id, 0, 0, [[0; 8]; 2])
    );
    assert_eq!(world.env.data(&state_address(id)).len(), 1_464);

    for address in [board(3), levels(13), state_address(id)] {
        assert_eq!(world.env.owner(&address), Some(ID));
    }
    // Each nonce is in the account's parent: the payer keeps the pages',
    // the index's level slot its state's, and names the index.
    let payer = world.payer();
    assert_eq!(payer.boards[3], board_nonce(3));
    assert_eq!(payer.levels[13], levels_nonce(13));
    let others = (0..BOARD_PAGES)
        .filter(|p| *p != 3)
        .map(|p| payer.boards[p]);
    assert!(others
        .chain(payer.levels[..13].iter().copied())
        .all(|n| n == [0; 8]));
    let slot = world.level(id);
    assert_eq!(
        (slot.index_id, slot.state_nonce, slot.seq),
        (id, state_nonce(id), 0)
    );

    // Once: at the same nonce, and at any other.
    assert_err(world.init_board(3), KitError::AlreadyInitialized);
    assert_err(world.init_levels(13), KitError::AlreadyInitialized);
    assert_err(world.init_state(id), KitError::AlreadyInitialized);
    let reporter = world.reporter_key();
    let fresh = [9; 8];
    for (kind, index, target) in [
        (page_kind::TOKEN_BOARD, 3, board_at(3, &fresh)),
        (page_kind::LEVEL_BOARD, 13, levels_at(13, &fresh)),
        (page_kind::INDEX_STATE, id, state_at(id, &fresh)),
    ] {
        assert_err(
            world.init_page_with(&reporter, kind, index, fresh, target),
            KitError::AlreadyInitialized,
        );
        assert!(!world.env.exists(&target));
    }
}

fn state_address(id: u32) -> Address {
    common::state(id)
}

#[test]
fn init_page_refuses_bad_kinds_numbers_addresses_and_signers() {
    let mut world = World::local();
    let reporter = world.reporter_key();
    // A kind that does not exist, and numbers past each kind's range.
    for (kind, index, target) in [
        (3, 0, board(0)),
        (page_kind::TOKEN_BOARD, BOARD_PAGES as u32, board(0)),
        (page_kind::LEVEL_BOARD, LEVEL_PAGES as u32, levels(0)),
        (page_kind::INDEX_STATE, 0, state_address(0)),
        (page_kind::INDEX_STATE, MAX_INDEX_ID + 1, state_address(1)),
    ] {
        assert_err(
            world.init_page_as(&reporter, kind, index, target),
            Error::BadParams,
        );
    }
    // The address of another page, of another kind, or of another nonce.
    assert_err(
        world.init_page_as(&reporter, page_kind::TOKEN_BOARD, 1, board(2)),
        KitError::InvalidAccount,
    );
    assert_err(
        world.init_page_as(&reporter, page_kind::LEVEL_BOARD, 1, board(1)),
        KitError::InvalidAccount,
    );
    assert_err(
        world.init_page_with(&reporter, page_kind::TOKEN_BOARD, 0, [9; 8], board(0)),
        KitError::InvalidAccount,
    );
    // An all-zero nonce, which a parent keeps for "not made", and trailing
    // data.
    let mut data = vec![INIT_PAGE, page_kind::TOKEN_BOARD];
    data.extend_from_slice(&0u32.to_le_bytes());
    let accounts = vec![
        ws(reporter.pubkey()),
        r(registry()),
        w(payer()),
        w(board(0)),
        r(SYSTEM),
        w(MAGIC_VAULT),
        r(MAGIC_PROGRAM),
    ];
    let zero = [data.clone(), vec![0; 8]].concat();
    assert_err(
        world
            .env
            .send(world.env.ix(zero, accounts.clone()), &[&reporter]),
        KitError::InvalidValue,
    );
    data.extend_from_slice(&board_nonce(0));
    let long = world
        .env
        .ix([data.clone(), vec![0]].concat(), accounts.clone());
    assert_err(
        world.env.send(long, &[&reporter]),
        KitError::InvalidInstruction,
    );
    // Something else where the payer belongs.
    let mut wrong = accounts.clone();
    wrong[2] = w(registry());
    let wrong = world.env.ix(data.clone(), wrong);
    assert_err(
        world.env.send(wrong, &[&reporter]),
        KitError::InvalidAccount,
    );
    // A state without its index's level page, or with another page.
    let state_data = [
        vec![INIT_PAGE, page_kind::INDEX_STATE],
        1u32.to_le_bytes().to_vec(),
        state_nonce(1).to_vec(),
    ]
    .concat();
    let mut state_accounts = accounts.clone();
    state_accounts[3] = w(state_address(1));
    assert_err(
        world.env.send(
            world.env.ix(state_data.clone(), state_accounts.clone()),
            &[&reporter],
        ),
        rollup_kit::pinocchio::error::ProgramError::NotEnoughAccountKeys,
    );
    world.init_levels(0).unwrap();
    world.init_levels(1).unwrap();
    state_accounts.push(w(levels(1)));
    assert_err(
        world
            .env
            .send(world.env.ix(state_data, state_accounts), &[&reporter]),
        KitError::InvalidAccount,
    );

    for key in [
        outsider(&mut world),
        world.admin_key(),
        world.creator.insecure_clone(),
    ] {
        assert_err(
            world.init_page_as(&key, page_kind::TOKEN_BOARD, 0, board(0)),
            Error::Unauthorized,
        );
    }
    assert!(!world.env.exists(&board(0)));
    assert!(!world.env.exists(&state_address(1)));
    // The highest page of each kind is inside.
    world.init_board(BOARD_PAGES as u8 - 1).unwrap();
    world.init_levels(LEVEL_PAGES as u16 - 1).unwrap();
    world.init_state(MAX_INDEX_ID).unwrap();
}

#[test]
fn set_token_fills_retires_and_reuses_a_slot() {
    let mut world = setup();
    assert_eq!(world.token(0, 0).mint, mint(1).to_bytes());
    assert_eq!(world.token(0, 1).mint, mint(2).to_bytes());
    assert_eq!(world.token(0, 2), TokenSlot::default());

    // A slot that holds a live token is not overwritten, not even with itself.
    assert_err(world.set_token(0, 0, mint(9)), Error::SlotInUse);
    assert_err(world.set_token(0, 0, mint(1)), Error::SlotInUse);
    assert_err(world.set_token(0, 150, mint(9)), Error::BadParams);
    assert_err(world.retire_token(0, 2), Error::BadParams);
    assert_err(world.retire_token(0, 150), Error::BadParams);

    world.price(0, &[(0, 3 * USD)]);
    world.retire_token(0, 0).unwrap();
    let retired = world.token(0, 0);
    assert_eq!(
        (retired.mint, retired.price, retired.flags, retired.seq),
        (mint(1).to_bytes(), 3 * USD, TOKEN_RETIRED, 1),
        "a retired slot keeps its mint and last price"
    );
    // Retiring twice changes nothing.
    world.retire_token(0, 0).unwrap();
    assert_eq!(world.token(0, 0), retired);

    // Nothing holds the slot, so it can take another token and starts clean.
    world.set_token(0, 0, mint(9)).unwrap();
    assert_eq!(
        world.token(0, 0),
        TokenSlot {
            mint: mint(9).to_bytes(),
            ..TokenSlot::default()
        }
    );
    world.price(0, &[(0, 7 * USD)]);
}

#[test]
fn only_a_reporter_names_tokens_and_posts() {
    let mut world = setup();
    let now = world.now();
    for key in [
        outsider(&mut world),
        world.admin_key(),
        world.guardian.insecure_clone(),
    ] {
        assert_err(world.set_token_as(&key, 0, 5, mint(5)), Error::Unauthorized);
        assert_err(
            world.post_as(&key, 0, &[(0, USD, 0, now)]),
            Error::Unauthorized,
        );
    }
    // Naming the reporter without its signature.
    let admin = world.admin_key();
    let mut unsigned = world.post_ix(&world.reporter.pubkey(), 0, &[(0, USD, 0, now)]);
    unsigned.accounts[0] = r(world.reporter.pubkey());
    assert_err(world.env.send(unsigned, &[&admin]), Error::Unauthorized);
    assert_eq!(world.token(0, 0).seq, 0);
    assert_eq!(world.token(0, 5), TokenSlot::default());
}

#[test]
fn posts_land_with_their_time_confidence_and_sequence() {
    let mut world = setup();
    let now = world.now();
    world
        .post(0, &[(0, 2 * USD, 150, now), (1, 5, 200, now - 7)])
        .unwrap();
    assert_eq!(
        world.token(0, 0),
        TokenSlot {
            mint: mint(1).to_bytes(),
            price: 2 * USD,
            publish_time: now,
            seq: 1,
            conf_bps: 150,
            ..TokenSlot::default()
        }
    );
    let small = world.token(0, 1);
    assert_eq!(
        (small.price, small.publish_time, small.conf_bps, small.seq),
        (5, now - 7, 200, 1)
    );
    // Two seconds ahead of the clock is the limit.
    world.post(0, &[(0, 2 * USD, 0, now + 2)]).unwrap();
    assert_eq!(world.token(0, 0).seq, 2);
}

#[test]
fn a_refused_post_is_flagged_and_the_rest_of_the_batch_lands() {
    let mut world = setup();
    world.set_token(0, 2, mint(3)).unwrap();
    world.set_token(0, 3, mint(4)).unwrap();
    world.price(0, &[(0, USD), (1, USD), (2, USD), (3, USD)]);
    let first = world.now();
    world.retire_token(0, 3).unwrap();
    world.tick(1);
    let now = world.now();

    // One second allows 0.6%.
    world
        .post(
            0,
            &[
                (0, USD * 1_0061 / 1_0000, 0, now), // too far
                (1, USD * 1_006 / 1_000, 0, now),   // exactly the cap
                (2, USD, 201, now),                 // confidence over 2%
                (3, USD, 0, now),                   // retired
                (4, USD, 0, now),                   // no token in the slot
            ],
        )
        .unwrap();
    let slot = |world: &World, i: u8| {
        let token = world.token(0, i);
        (token.price, token.publish_time, token.seq, token.flags)
    };
    assert_eq!(
        slot(&world, 0),
        (USD, first, 1, rejected(Error::PriceMoveTooLarge))
    );
    assert_eq!(slot(&world, 1), (USD * 1_006 / 1_000, now, 2, 0));
    assert_eq!(
        slot(&world, 2),
        (USD, first, 1, rejected(Error::ConfidenceTooWide))
    );
    assert_eq!(
        slot(&world, 3),
        (USD, first, 1, TOKEN_RETIRED | rejected(Error::MintMismatch))
    );
    assert_eq!(slot(&world, 4), (0, 0, 0, rejected(Error::MintMismatch)));

    // Time and value rules, each flagged with its own reason.
    for (post, reason) in [
        ((0, USD, 0, first), Error::StalePrice), // not after the last post
        ((0, USD, 0, first - 5), Error::StalePrice), // before it
        ((0, USD, 0, now + 3), Error::StalePrice), // from the future
        ((0, 0, 0, now), Error::BadParams),      // no price
        ((0, u64::MAX, 0, now), Error::BadParams), // beyond the price range
        ((0, USD * 994 / 1_000 - 1, 0, now), Error::PriceMoveTooLarge), // down too
    ] {
        world.post(0, &[post]).unwrap();
        assert_eq!(slot(&world, 0), (USD, first, 1, rejected(reason)));
    }
    // A good post clears the flag.
    world.post(0, &[(0, USD * 994 / 1_000, 0, now)]).unwrap();
    assert_eq!(slot(&world, 0), (USD * 994 / 1_000, now, 2, 0));
}

#[test]
fn the_move_cap_grows_with_the_time_since_the_last_post() {
    let mut world = setup();
    world.price(0, &[(0, 1_000_000), (1, 1_000_000)]);
    // 0.5% plus 0.1% a second: 2.5% after 20 seconds.
    world.tick(20);
    let now = world.now();
    world
        .post(0, &[(0, 1_025_001, 0, now), (1, 1_025_000, 0, now)])
        .unwrap();
    assert_eq!(world.token(0, 0).flags, rejected(Error::PriceMoveTooLarge));
    assert_eq!(world.token(0, 1).price, 1_025_000);
    // Never more than 10%, however long the silence.
    world.tick(DAY);
    let now = world.now();
    world
        .post(0, &[(0, 1_100_001, 0, now), (1, 1_127_501, 0, now)])
        .unwrap();
    assert_eq!(world.token(0, 0).price, 1_000_000);
    assert_eq!(world.token(0, 1).price, 1_025_000);
    world
        .post(0, &[(0, 1_100_000, 0, now), (1, 1_127_500, 0, now)])
        .unwrap();
    assert_eq!(world.token(0, 0).price, 1_100_000);
    assert_eq!(world.token(0, 1).price, 1_127_500);
    // The first price of a slot is not capped: there is nothing to move from.
    world.set_token(0, 2, mint(3)).unwrap();
    world.price(0, &[(2, 900 * USD)]);
}

#[test]
fn a_malformed_batch_is_refused_whole() {
    let mut world = setup();
    let reporter = world.reporter_key();
    let now = world.now();
    assert_err(world.post(0, &[]), Error::BadParams);
    let many: Vec<Post> = (0..41).map(|i| (i, USD, 0, now)).collect();
    assert_err(world.post(0, &many), Error::BadParams);
    // A slot past the end of the page.
    assert_err(
        world.post(0, &[(0, USD, 0, now), (150, USD, 0, now)]),
        Error::BadParams,
    );
    // Fewer bytes than the count says, and more.
    let ix = world.post_ix(&reporter.pubkey(), 0, &[(0, USD, 0, now), (1, USD, 0, now)]);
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
    // A level page is not a token page.
    world.init_levels(0).unwrap();
    let mut wrong = ix.clone();
    wrong.accounts[3] = w(levels(0));
    assert_err(
        world.env.send(wrong, &[&reporter]),
        KitError::InvalidAccount,
    );
    // A read-only page.
    let mut read_only = ix.clone();
    read_only.accounts[3] = r(board(0));
    assert_err(
        world.env.send(read_only, &[&reporter]),
        KitError::InvalidAccount,
    );
    // Something else where the payer, which keeps the page's nonce, belongs.
    let mut no_payer = ix.clone();
    no_payer.accounts[2] = r(registry());
    assert_err(
        world.env.send(no_payer, &[&reporter]),
        KitError::InvalidAccount,
    );
    assert_eq!((world.token(0, 0).seq, world.token(0, 1).seq), (0, 0));
    world.env.send(ix, &[&reporter]).unwrap();
    assert_eq!((world.token(0, 0).seq, world.token(0, 1).seq), (1, 1));
}

/// `ComputeBudget111111111111111111111111111111`.
const COMPUTE_BUDGET: Address = Address::new_from_array([
    3, 6, 70, 111, 229, 33, 23, 50, 255, 236, 173, 186, 114, 195, 155, 231, 188, 140, 229, 187,
    197, 247, 18, 107, 44, 67, 155, 58, 64, 0, 0, 0,
]);

#[test]
fn the_largest_batch_fits_one_packet_and_lands() {
    use solana_message::Message;
    use solana_transaction::Transaction;

    let mut world = World::local();
    world.init_board(0).unwrap();
    for slot in 0..MAX_POSTS as u8 {
        world.set_token(0, slot, mint(slot + 1)).unwrap();
    }
    let reporter = world.reporter_key();
    let now = world.now();
    let posts: Vec<Post> = (0..MAX_POSTS as u8)
        .map(|slot| (slot, USD + u64::from(slot), 10, now))
        .collect();
    let budget = |data: Vec<u8>| Instruction {
        program_id: COMPUTE_BUDGET,
        accounts: vec![],
        data,
    };
    let mut limit = vec![2];
    limit.extend_from_slice(&200_000u32.to_le_bytes());
    let mut price = vec![3];
    price.extend_from_slice(&50_000u64.to_le_bytes());
    let instructions = [
        budget(limit),
        budget(price),
        world.post_ix(&reporter.pubkey(), 0, &posts),
    ];
    let message = Message::new(&instructions, Some(&reporter.pubkey()));
    let tx = Transaction::new(&[&reporter], message, world.env.svm.latest_blockhash());
    let size = 1 + 64 * tx.signatures.len() + tx.message_data().len();
    assert!(size + 2 <= 1_232, "{size} bytes do not fit a packet");

    let meta = world.env.send_all(&instructions, &[&reporter]).unwrap();
    for slot in 0..MAX_POSTS as u8 {
        assert_eq!(world.token(0, slot).price, USD + u64::from(slot));
    }
    println!(
        "PostPrices, 40 posts: {size} bytes, {} compute units",
        meta.compute_units_consumed
    );
    assert!(meta.compute_units_consumed < 60_000);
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
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

#[test]
fn the_program_accepts_exactly_what_the_kits_check_accepts() {
    // The service decides what to post with `rollup_kit::reference`, the
    // same function the program runs. 400 seeded posts: the slot changes
    // if and only if that function says yes.
    let mut world = setup();
    let mut rng = Rng(11);
    let (mut accepted, mut refused) = (0, 0);
    for round in 0..400 {
        world.tick(rng.below(4) as i64);
        let now = world.now();
        let before = world.token(0, 0);
        let price = match rng.below(10) {
            0 => 0,
            1 => rng.next(),
            // Around the last price, within about 1.5%.
            _ => before.price.max(1_000_000) * (9_850 + rng.below(301)) / 10_000,
        };
        let conf_bps = rng.below(260) as u16;
        let publish_time = now + rng.below(8) as i64 - 4;
        world
            .post(0, &[(0, price, conf_bps, publish_time)])
            .unwrap();

        let previous = Slot {
            value: before.price as i64,
            confidence: 0,
            publish_time: before.publish_time,
            sequence: before.seq,
        };
        let expected = i64::try_from(price).is_ok()
            && u64::from(conf_bps) <= PRICE_CAPS.max_confidence_bps
            && check_post(&previous, price as i64, 0, publish_time, now, &PRICE_CAPS).is_ok();
        let after = world.token(0, 0);
        if expected {
            accepted += 1;
            assert_eq!(
                (
                    after.price,
                    after.conf_bps,
                    after.publish_time,
                    after.seq,
                    after.flags
                ),
                (price, conf_bps, publish_time, before.seq + 1, 0),
                "round {round}"
            );
        } else {
            refused += 1;
            assert_eq!(
                (after.price, after.conf_bps, after.publish_time, after.seq),
                (
                    before.price,
                    before.conf_bps,
                    before.publish_time,
                    before.seq
                ),
                "round {round}"
            );
            assert_ne!(after.flags & TOKEN_REJECTED, 0, "round {round}");
        }
    }
    assert!(
        accepted > 60 && refused > 60,
        "{accepted} accepted, {refused} refused"
    );
}
