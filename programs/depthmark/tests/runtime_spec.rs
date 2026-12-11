#![cfg(feature = "runtime-tests")]
//! The Solana side against the built `depthmark.so`: the registry, index
//! specs and their weights. Local mode, so nothing is delegated.

mod common;
use common::*;
use rollup_kit::pinocchio::error::ProgramError;

/// Five mints with weights that pass every check under a 25% cap.
fn good() -> Vec<Weight> {
    FIVE.iter()
        .enumerate()
        .map(|(i, (sell, cap))| (mint(i as u8 + 1), *sell, *cap))
        .collect()
}

fn outsider(world: &mut World) -> Keypair {
    world.env.funded(Keypair::new())
}

#[test]
fn init_registry_writes_the_roles_and_runs_once() {
    let mut world = World::new();
    world.init_registry(LOCAL).unwrap();
    let state = world.registry();
    assert_eq!(state.disc, *b"DMREGIST");
    assert_eq!(state.admin, world.admin().to_bytes());
    assert_eq!(state.guardian, world.guardian.pubkey().to_bytes());
    assert_eq!(
        state.reporters,
        [world.reporter.pubkey().to_bytes(), [0; 32]]
    );
    assert_eq!(
        (state.index_count, state.pause, state.max_per_creator),
        (0, 0, 3)
    );
    assert!(!state.rollup());
    assert_eq!(world.env.data(&registry()).len(), 256);
    assert_err(world.init_registry(LOCAL), KitError::AlreadyInitialized);
}

#[test]
fn init_registry_refuses_a_wrong_address_and_malformed_data() {
    let mut world = World::new();
    let mut data = vec![INIT_REGISTRY];
    data.extend_from_slice(&[0; 129]);
    let accounts = world.init_registry_accounts();
    let mut wrong = accounts.clone();
    wrong[1] = w(payer());
    let wrong = world.env.ix(data.clone(), wrong);
    assert_err(world.env.send_payer(wrong), KitError::InvalidAccount);
    let short = world.env.ix(data[..100].to_vec(), accounts.clone());
    assert_err(world.env.send_payer(short), KitError::InvalidInstruction);
    let mut long = data.clone();
    long.push(0);
    let long = world.env.ix(long, accounts.clone());
    assert_err(world.env.send_payer(long), KitError::InvalidInstruction);
    assert!(!world.env.exists(&registry()));
}

#[test]
fn only_the_upgrade_authority_inits_the_registry() {
    let mut world = World::new();
    let mut data = vec![INIT_REGISTRY];
    data.extend_from_slice(&[0; 129]);
    let send = |world: &mut World, accounts: Vec<AccountMeta>, signers: &[&Keypair]| {
        let ix = world.env.ix(data.clone(), accounts);
        world.env.send(ix, signers)
    };
    let admin = world.admin_key();
    let good = world.init_registry_accounts();

    // Not the program's ProgramData account: the program account itself
    // (the loader's, in the Program state), another program's ProgramData
    // (the right state at the wrong address), an account of this program.
    let other = Address::new_from_array([44; 32]);
    world.env.add_program(other, program_so!("depthmark"));
    for wrong in [
        ID,
        rollup_kit::account::program_data_address(&other),
        registry(),
    ] {
        let mut accounts = good.clone();
        accounts[3] = r(wrong);
        assert_err(
            send(&mut world, accounts, &[&admin]),
            KitError::InvalidAccount,
        );
    }
    // Missing altogether.
    assert_err(
        send(&mut world, good[..3].to_vec(), &[&admin]),
        ProgramError::NotEnoughAccountKeys,
    );
    // Someone else signing; the authority named but not signing.
    let squatter = outsider(&mut world);
    let mut accounts = good.clone();
    accounts[0] = ws(squatter.pubkey());
    assert_err(
        send(&mut world, accounts, &[&squatter]),
        KitError::Unauthorized,
    );
    let mut accounts = good.clone();
    accounts[0] = w(admin.pubkey());
    assert_err(
        send(&mut world, accounts, &[&squatter]),
        ProgramError::MissingRequiredSignature,
    );
    // Upgrades disabled: the loader clears the tag and leaves the old
    // authority's address behind it, so the tag decides.
    world.env.set_upgrade_authority(None);
    assert_err(
        send(&mut world, good.clone(), &[&admin]),
        KitError::Unauthorized,
    );
    assert!(!world.env.exists(&registry()), "nothing was created");

    // Handed to another key: only that key inits, and becomes the admin.
    world.env.set_upgrade_authority(Some(squatter.pubkey()));
    assert_err(
        send(&mut world, good.clone(), &[&admin]),
        KitError::Unauthorized,
    );
    let mut accounts = good;
    accounts[0] = ws(squatter.pubkey());
    send(&mut world, accounts, &[&squatter]).expect("InitRegistry by the upgrade authority");
    assert_eq!(world.registry().admin, squatter.pubkey().to_bytes());
}

#[test]
fn unknown_instructions_are_refused() {
    let mut world = World::local();
    for data in [vec![], vec![17], vec![195], vec![255]] {
        let ix = world.env.ix(data, vec![w(registry())]);
        assert_err(world.env.send_payer(ix), Error::InvalidInstruction);
    }
}

#[test]
fn only_the_admin_sets_roles() {
    let mut world = World::local();
    let admin = world.admin_key();
    let mallory = outsider(&mut world);
    let next = outsider(&mut world);
    let (g, r0, r1) = (mint(40), mint(41), mint(42));
    assert_err(
        world.set_roles_as(&mallory, mallory.pubkey(), g, [r0, r1], 9),
        Error::Unauthorized,
    );
    // Not even the guardian or a reporter.
    for key in [world.guardian.insecure_clone(), world.reporter_key()] {
        assert_err(
            world.set_roles_as(&key, key.pubkey(), g, [r0, r1], 9),
            Error::Unauthorized,
        );
    }

    // The zero address keeps the admin.
    world.set_roles_as(&admin, SYSTEM, g, [r0, r1], 9).unwrap();
    let state = world.registry();
    assert_eq!(state.admin, admin.pubkey().to_bytes());
    assert_eq!(
        (state.guardian, state.reporters, state.max_per_creator),
        (g.to_bytes(), [r0.to_bytes(), r1.to_bytes()], 9)
    );

    // Handing the admin over takes effect at once.
    world
        .set_roles_as(&admin, next.pubkey(), g, [r0, r1], 9)
        .unwrap();
    assert_err(
        world.set_roles_as(&admin, admin.pubkey(), g, [r0, r1], 9),
        Error::Unauthorized,
    );
    world
        .set_roles_as(&next, next.pubkey(), g, [r1, r0], 1)
        .unwrap();
    assert_eq!(world.registry().max_per_creator, 1);
}

#[test]
fn the_guardian_can_pause_but_not_unpause() {
    let mut world = World::local();
    let admin = world.admin_key();
    let guardian = world.guardian.insecure_clone();
    let mallory = outsider(&mut world);
    assert_err(world.set_pause_as(&mallory, PAUSE_ALL), Error::Unauthorized);
    assert_err(
        world.set_pause_as(&world.reporter_key(), PAUSE_ALL),
        Error::Unauthorized,
    );
    assert_err(world.set_pause_as(&admin, 4), Error::BadParams);

    world.set_pause_as(&guardian, PAUSE_REPORTER).unwrap();
    assert_eq!(world.registry().pause, PAUSE_REPORTER);
    // Swapping one flag for another clears one: refused. So is clearing.
    assert_err(
        world.set_pause_as(&guardian, PAUSE_CREATE),
        Error::Unauthorized,
    );
    assert_err(world.set_pause_as(&guardian, 0), Error::Unauthorized);
    world.set_pause_as(&guardian, PAUSE_ALL).unwrap();
    assert_eq!(world.registry().pause, PAUSE_ALL);

    world.set_pause_as(&admin, PAUSE_CREATE).unwrap();
    assert_eq!(world.registry().pause, PAUSE_CREATE);
    world.set_pause_as(&admin, 0).unwrap();
    assert_eq!(world.registry().pause, 0);
}

#[test]
fn a_pause_stops_what_it_names() {
    let mut world = World::local();
    let admin = world.admin_key();
    let creator = world.creator.insecure_clone();
    let id = world.create_index(&IndexParams::default());

    world.set_pause_as(&admin, PAUSE_CREATE).unwrap();
    assert_err(
        world.create_index_as(&creator, &IndexParams::default()),
        Error::Paused,
    );
    // Reporters still work.
    world.set_weights(id, 1, 0, &good()).unwrap();

    world.set_pause_as(&admin, PAUSE_REPORTER).unwrap();
    assert_err(
        world.set_weights(id, 2, WEIGHTS_EMERGENCY, &good()),
        Error::Paused,
    );
    assert_err(world.init_board(0), Error::Paused);
    world
        .create_index_as(&creator, &IndexParams::default())
        .unwrap();

    world.set_pause_as(&admin, 0).unwrap();
    world.init_board(0).unwrap();
    assert_err(world.set_token(0, 200, mint(1)), Error::BadParams);
    world.set_pause_as(&admin, PAUSE_REPORTER).unwrap();
    assert_err(world.set_token(0, 0, mint(1)), Error::Paused);
    assert_err(world.post(0, &[(0, USD, 0, world.now())]), Error::Paused);
}

#[test]
fn create_index_stores_the_rule_as_sent() {
    let mut world = World::local();
    let params = IndexParams::default();
    let admin = world.admin();
    let before = world.env.lamports(&admin);
    let id = world.create_index(&params);
    assert_eq!(id, 1);

    let spec = world.spec(1);
    assert_eq!(spec.disc, *b"DMINDEXS");
    assert_eq!(
        (spec.status, spec.n, spec.min_n, spec.top_n),
        (status::DRAFT, 0, 5, 20)
    );
    assert_eq!(
        (spec.cap_bps, spec.impact_bps, spec.id, spec.epoch),
        (2_500, 200, 1, 0)
    );
    assert_eq!(
        (spec.created_at, spec.rebalanced_at, spec.flags),
        (world.now(), 0, 0)
    );
    assert_eq!(spec.creator, world.creator.pubkey().to_bytes());
    assert_eq!(spec.payer, admin.to_bytes(), "the relay paid");
    assert_eq!(&spec.name[..9], b"AI agents");
    assert!(spec.name[9..].iter().all(|b| *b == 0));
    let len = usize::from(spec.rule_len);
    assert_eq!(&spec.rule[..len], params.rule.as_slice());
    assert!(spec.rule[len..].iter().all(|b| *b == 0));
    assert!(spec.constituents.iter().all(|c| c.mint == [0; 32]));

    assert_eq!(world.env.data(&crate::spec(1)).len(), 1_560);
    let rent = world.env.lamports(&crate::spec(1));
    // The relay paid the rent and one fee for two signatures.
    assert_eq!(before - world.env.lamports(&admin), rent + 10_000);
    assert_eq!(world.registry().index_count, 1);

    // Ids are handed out in order, whoever creates.
    let other = outsider(&mut world);
    world.create_index_as(&other, &params).unwrap();
    assert_eq!(world.spec(2).id, 2);
    assert_eq!(world.spec(2).creator, other.pubkey().to_bytes());
    assert_eq!(world.registry().index_count, 2);
}

#[test]
fn create_index_checks_every_parameter() {
    let mut world = World::local();
    let creator = world.creator.insecure_clone();
    let base = IndexParams::default();
    let with = |change: &dyn Fn(&mut IndexParams)| {
        let mut params = base.clone();
        change(&mut params);
        params
    };
    let cases: Vec<(IndexParams, Error)> = vec![
        (with(&|p| p.min_n = 4), Error::TooFewConstituents),
        (with(&|p| p.min_n = 0), Error::TooFewConstituents),
        (with(&|p| p.min_n = 21), Error::BadParams),
        (with(&|p| p.top_n = 26), Error::BadParams),
        (with(&|p| p.cap_bps = 10_001), Error::BadParams),
        // Five constituents at 19.99% reach only 99.95%.
        (with(&|p| p.cap_bps = 1_999), Error::BadParams),
        (with(&|p| p.impact_bps = 49), Error::BadParams),
        (with(&|p| p.impact_bps = 501), Error::BadParams),
        (with(&|p| p.rule = vec![]), Error::BadParams),
        (with(&|p| p.name = ""), Error::BadParams),
        (with(&|p| p.rule = vec![b'x'; 511]), Error::RuleTooLong),
    ];
    for (params, error) in cases {
        assert_err(world.create_index_as(&creator, &params), error);
    }
    assert_eq!(world.registry().index_count, 0);
    assert!(!world.env.exists(&spec(1)));

    // The edges are inside.
    for params in [
        with(&|p| p.cap_bps = 2_000),
        with(&|p| {
            p.min_n = 25;
            p.top_n = 25;
            p.cap_bps = 400;
        }),
        with(&|p| p.impact_bps = 50),
        with(&|p| p.impact_bps = 500),
        with(&|p| p.rule = vec![b'x'; 510]),
        with(&|p| p.name = "a name of exactly thirty-two byt"),
    ] {
        world.create_index_as(&creator, &params).unwrap();
    }
    assert_eq!(world.registry().index_count, 6);
    assert_eq!(world.spec(5).rule_len, 510);
    assert_eq!(&world.spec(6).name, b"a name of exactly thirty-two byt");
}

#[test]
fn create_index_needs_both_signatures_and_the_next_address() {
    let mut world = World::local();
    let admin = world.admin_key();
    let creator = world.creator.insecure_clone();
    let params = IndexParams::default();

    // Publishing under someone else's name: the creator did not sign.
    let mut forged = world.create_index_ix(&admin.pubkey(), &creator.pubkey(), 1, &params);
    forged.accounts[1] = r(creator.pubkey());
    assert_err(
        world.env.send(forged, &[&admin]),
        ProgramError::MissingRequiredSignature,
    );
    // Any id but the next one.
    for id in [0, 2, 7] {
        let ix = world.create_index_ix(&admin.pubkey(), &creator.pubkey(), id, &params);
        assert_err(
            world.env.send(ix, &[&admin, &creator]),
            KitError::InvalidAccount,
        );
    }
    // Trailing or missing rule bytes.
    let good = world.create_index_ix(&admin.pubkey(), &creator.pubkey(), 1, &params);
    let mut long = good.clone();
    long.data.push(b'}');
    assert_err(
        world.env.send(long, &[&admin, &creator]),
        KitError::InvalidInstruction,
    );
    let mut short = good.clone();
    short.data.pop();
    assert_err(
        world.env.send(short, &[&admin, &creator]),
        KitError::InvalidInstruction,
    );
    world.env.send(good, &[&admin, &creator]).unwrap();
}

#[test]
fn index_ids_stop_where_the_level_pages_do() {
    // The payer keeps nonces for 64 level pages, and a page holds 128
    // levels.
    let mut world = World::local();
    let creator = world.creator.insecure_clone();
    let mut bytes = world.env.data(&registry());
    bytes[12..16].copy_from_slice(&(MAX_INDEX_ID - 1).to_le_bytes());
    world.env.set_data(registry(), bytes);
    assert_eq!(world.next_id(), MAX_INDEX_ID);
    world
        .create_index_as(&creator, &IndexParams::default())
        .unwrap();
    assert_eq!(world.spec(MAX_INDEX_ID).id, 8_191);
    assert_eq!(page_of(MAX_INDEX_ID), 63);
    assert_err(
        world.create_index_as(&creator, &IndexParams::default()),
        Error::BadParams,
    );
    assert_eq!(world.registry().index_count, MAX_INDEX_ID);
}

/// OPEN, not fixed (round 5 review). Since the level pages' nonces moved
/// into the payer, index ids stop at 8,191 (8,388,607 before), each is
/// handed out once, and `CreateIndex` is anyone's. A stranger who creates
/// an index, retires it and closes it in the same transaction has the rent
/// back before the transaction ends, and eight ids fit one transaction:
/// 1,024 transactions, 5,120,000 lamports of fees, use up every id for
/// good, and nobody can publish an index again until the program is
/// upgraded.
#[test]
fn a_stranger_can_use_up_every_index_id_for_fees_alone() {
    let mut world = World::local();
    let stranger = Keypair::new();
    let rent = world
        .env
        .svm
        .minimum_balance_for_rent_exemption(size_of::<IndexSpec>());
    const PER_TX: u32 = 8;
    let transactions = u64::from(MAX_INDEX_ID.div_ceil(PER_TX));
    world
        .env
        .svm
        .airdrop(&stranger.pubkey(), rent + transactions * 5_000)
        .unwrap();
    let me = stranger.pubkey();
    let params = IndexParams {
        rule: b"x".to_vec(),
        ..IndexParams::default()
    };
    let ids: Vec<u32> = (1..=MAX_INDEX_ID).collect();
    for batch in ids.chunks(PER_TX as usize) {
        let mut instructions = vec![];
        for &id in batch {
            instructions.push(world.create_index_ix(&me, &me, id, &params));
            instructions.push(
                world
                    .env
                    .ix(vec![RETIRE_INDEX], vec![rs(me), r(registry()), w(spec(id))]),
            );
            instructions.push(world.env.ix(
                vec![CLOSE_INDEX],
                vec![rs(me), r(registry()), w(spec(id)), w(me)],
            ));
        }
        // Inside a packet, as the test above measures one.
        let message = solana_message::Message::new(&instructions, Some(&me));
        let tx = solana_transaction::Transaction::new(
            &[&stranger],
            message,
            world.env.svm.latest_blockhash(),
        );
        assert!(1 + 64 + tx.message_data().len() <= 1_232);
        world.env.send_all(&instructions, &[&stranger]).unwrap();
    }
    // A fee a transaction; the rent came back every time.
    assert_eq!(world.env.lamports(&me), rent);
    assert_eq!(world.registry().index_count, MAX_INDEX_ID);
    assert!(!world.env.exists(&spec(MAX_INDEX_ID)));
    // Nobody can publish now: not the relay, not anyone directly.
    let creator = world.creator.insecure_clone();
    assert_err(
        world.create_index_as(&creator, &IndexParams::default()),
        Error::BadParams,
    );
}

#[test]
fn set_weights_activates_an_index() {
    let mut world = World::local();
    let id = world.create_index(&IndexParams::default());
    world.tick(100);
    world.set_weights(id, 1, 0, &good()).unwrap();
    let spec = world.spec(id);
    assert_eq!(
        (spec.status, spec.n, spec.epoch, spec.flags),
        (status::ACTIVE, 5, 1, 0)
    );
    assert_eq!(spec.rebalanced_at, world.now());
    let stored: Vec<Weight> = world
        .constituents(id)
        .iter()
        .map(|c| (Address::new_from_array(c.mint), c.w_sell_bps, c.w_cap_bps))
        .collect();
    assert_eq!(stored, good());
    assert!(spec.constituents[5..].iter().all(|c| c.mint == [0; 32]));
}

#[test]
fn set_weights_refuses_a_bad_set_and_changes_nothing() {
    let mut world = World::local();
    let id = world.create_index(&IndexParams::default());
    let good = good();
    let with = |change: &dyn Fn(&mut Vec<Weight>)| {
        let mut set = good.clone();
        change(&mut set);
        set
    };
    let cases: Vec<(Vec<Weight>, Error)> = vec![
        // Not sorted, repeated, or the zero address.
        (with(&|s| s.swap(1, 2)), Error::BadParams),
        (with(&|s| s[2].0 = s[1].0), Error::BadParams),
        (with(&|s| s[0].0 = SYSTEM), Error::BadParams),
        // A constituent with no sellable weight does not belong.
        (
            with(&|s| {
                s[4].1 = 0;
                s[2].1 = 2_500;
                s[3].1 = 2_500;
            }),
            Error::BadParams,
        ),
        // One basis point above the cap, with the sum kept.
        (
            with(&|s| {
                s[0].1 = 2_501;
                s[4].1 = 999;
            }),
            Error::WeightAboveCap,
        ),
        (with(&|s| s[4].1 = 999), Error::WeightsSum),
        (with(&|s| s[4].1 = 1_001), Error::WeightsSum),
        (with(&|s| s[4].2 = 499), Error::WeightsSum),
        (with(&|s| s[4].2 = 501), Error::WeightsSum),
    ];
    for (set, error) in cases {
        assert_err(world.set_weights(id, 1, 0, &set), error);
    }
    // More constituents than the index allows.
    let many: Vec<Weight> = (1..=21).map(|i| (mint(i), 476, 476)).collect();
    assert_err(world.set_weights(id, 1, 0, &many), Error::BadParams);
    // An unknown flag, and an epoch that is not the next one.
    assert_err(world.set_weights(id, 1, 2, &good), Error::BadParams);
    for epoch in [0, 2, u32::MAX] {
        assert_err(world.set_weights(id, epoch, 0, &good), Error::EpochMismatch);
    }
    // Data that is shorter or longer than it says.
    let reporter = world.reporter_key();
    let ix = world.set_weights_ix(&reporter.pubkey(), id, 1, 0, &good);
    let mut short = ix.clone();
    short.data.truncate(ix.data.len() - 1);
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

    let spec = world.spec(id);
    assert_eq!(
        (spec.status, spec.n, spec.epoch, spec.rebalanced_at),
        (status::DRAFT, 0, 0, 0)
    );
    assert!(spec.constituents.iter().all(|c| c.mint == [0; 32]));
    world.env.send(ix, &[&reporter]).unwrap();
}

#[test]
fn only_a_reporter_sets_weights() {
    let mut world = World::local();
    let id = world.create_index(&IndexParams::default());
    let good = good();
    let mallory = outsider(&mut world);
    for key in [
        mallory,
        world.admin_key(),
        world.guardian.insecure_clone(),
        world.creator.insecure_clone(),
    ] {
        assert_err(
            world.set_weights_as(&key, id, 1, 0, &good),
            Error::Unauthorized,
        );
    }
    // Naming the reporter without its signature.
    let admin = world.admin_key();
    let mut unsigned = world.set_weights_ix(&world.reporter.pubkey(), id, 1, 0, &good);
    unsigned.accounts[0] = r(world.reporter.pubkey());
    assert_err(world.env.send(unsigned, &[&admin]), Error::Unauthorized);
    // The second reporter slot is empty: the zero address is nobody.
    assert_eq!(world.registry().reporters[1], [0; 32]);

    // Some other account in the registry's place.
    let reporter = world.reporter_key();
    let mut wrong = world.set_weights_ix(&reporter.pubkey(), id, 1, 0, &good);
    wrong.accounts[1] = r(spec(id));
    assert_err(
        world.env.send(wrong, &[&reporter]),
        KitError::InvalidAccount,
    );

    // A second reporter, once the admin names one.
    let second = outsider(&mut world);
    let guardian = world.guardian.pubkey();
    world
        .set_roles_as(
            &admin,
            SYSTEM,
            guardian,
            [reporter.pubkey(), second.pubkey()],
            3,
        )
        .unwrap();
    world.set_weights_as(&second, id, 1, 0, &good).unwrap();
}

#[test]
fn an_unset_role_is_nobody() {
    // An unset reporter or guardian is the zero address. Nobody can sign
    // for it, and the program does not rely on that: with signature checks
    // switched off, a transaction "signed" by the zero address is still
    // refused.
    use solana_message::Message;
    use solana_transaction::Transaction;

    let mut world = World::local();
    let id = world.create_index(&IndexParams::default());
    let admin = world.admin_key();
    let reporter = world.reporter.pubkey();
    // No guardian, and the second reporter slot stays empty.
    world
        .set_roles_as(&admin, SYSTEM, SYSTEM, [reporter, SYSTEM], 3)
        .unwrap();
    assert_eq!(world.registry().guardian, [0; 32]);
    assert_eq!(world.registry().reporters[1], [0; 32]);

    let svm = std::mem::take(&mut world.env.svm);
    world.env.svm = svm.with_sigverify(false);
    let unsigned = |world: &mut World, ix: Instruction| {
        let message = Message::new(&[ix], Some(&admin.pubkey()));
        let mut tx = Transaction::new_unsigned(message);
        tx.message.recent_blockhash = world.env.svm.latest_blockhash();
        world
            .env
            .svm
            .send_transaction(tx)
            .map_err(|failure| format!("{:?} | ", failure.err))
    };
    // With signature checks off the real reporter's name is enough...
    let as_reporter = world.set_weights_ix(&reporter, id, 1, 0, &good());
    unsigned(&mut world, as_reporter).expect("signature checks are off");
    assert_eq!(world.spec(id).epoch, 1);
    // ...and the zero address's is not.
    let as_nobody = world.set_weights_ix(&SYSTEM, id, 2, WEIGHTS_EMERGENCY, &good());
    assert_err(unsigned(&mut world, as_nobody), Error::Unauthorized);
    let pause = world
        .env
        .ix(vec![SET_PAUSE, PAUSE_ALL], vec![rs(SYSTEM), w(registry())]);
    assert_err(unsigned(&mut world, pause), Error::Unauthorized);
    assert_eq!((world.spec(id).epoch, world.registry().pause), (1, 0));
}

#[test]
fn scheduled_weights_are_six_days_apart() {
    let mut world = World::local();
    let id = world.create_index(&IndexParams::default());
    let good = good();
    world.set_weights(id, 1, 0, &good).unwrap();
    let first = world.now();

    world.tick(REBALANCE_INTERVAL - 1);
    assert_err(world.set_weights(id, 2, 0, &good), Error::RebalanceTooSoon);
    // An emergency lifts the wait and is recorded.
    world.set_weights(id, 2, WEIGHTS_EMERGENCY, &good).unwrap();
    let spec = world.spec(id);
    assert_eq!(
        (spec.epoch, spec.flags, spec.rebalanced_at),
        (2, SPEC_EMERGENCY, first + REBALANCE_INTERVAL - 1)
    );

    // The wait counts from the last weights, emergency or not.
    world.tick(REBALANCE_INTERVAL - 1);
    assert_err(world.set_weights(id, 3, 0, &good), Error::RebalanceTooSoon);
    world.tick(1);
    world.set_weights(id, 3, 0, &good).unwrap();
    let spec = world.spec(id);
    assert_eq!((spec.epoch, spec.flags), (3, 0));
}

#[test]
fn too_few_constituents_suspend_the_index_and_keep_its_weights() {
    let mut world = World::local();
    let id = world.create_index(&IndexParams::default());
    let good = good();
    world.set_weights(id, 1, 0, &good).unwrap();
    let before = world.spec(id);

    // Four left: under the minimum of five. Mid-week this is an emergency.
    let four = &good[..4];
    assert_err(world.set_weights(id, 2, 0, four), Error::RebalanceTooSoon);
    world.set_weights(id, 2, WEIGHTS_EMERGENCY, four).unwrap();
    let spec = world.spec(id);
    assert_eq!(spec.status, status::SUSPENDED);
    assert_eq!(
        (spec.epoch, spec.n, spec.rebalanced_at, spec.flags),
        (1, 5, before.rebalanced_at, 0),
        "nothing but the status changed"
    );
    assert_eq!(world.constituents(id).len(), 5);
    // Suspending again is harmless; so is suspending with no entries.
    world.set_weights(id, 2, WEIGHTS_EMERGENCY, &[]).unwrap();
    assert_eq!(world.spec(id).status, status::SUSPENDED);
    // The data must still hold what it says it holds.
    let reporter = world.reporter_key();
    let mut short = world.set_weights_ix(&reporter.pubkey(), id, 2, WEIGHTS_EMERGENCY, four);
    short.data.pop();
    assert_err(
        world.env.send(short, &[&reporter]),
        KitError::InvalidInstruction,
    );

    // A full set brings it back at the next epoch.
    world.tick(REBALANCE_INTERVAL);
    world.set_weights(id, 2, 0, &good).unwrap();
    let spec = world.spec(id);
    assert_eq!((spec.status, spec.epoch), (status::ACTIVE, 2));
}

#[test]
fn a_draft_with_too_few_constituents_is_suspended_too() {
    let mut world = World::local();
    let id = world.create_index(&IndexParams::default());
    world.set_weights(id, 1, 0, &good()[..3]).unwrap();
    let spec = world.spec(id);
    assert_eq!((spec.status, spec.epoch, spec.n), (status::SUSPENDED, 0, 0));
    world.set_weights(id, 1, 0, &good()).unwrap();
    assert_eq!(world.spec(id).status, status::ACTIVE);
}

#[test]
fn the_creator_or_the_admin_retires_and_closes() {
    let mut world = World::local();
    let admin = world.admin_key();
    let creator = world.creator.insecure_clone();
    let mallory = outsider(&mut world);
    let id = world.create_index(&IndexParams::default());
    world.set_weights(id, 1, 0, &good()).unwrap();

    for key in [mallory.insecure_clone(), world.reporter_key()] {
        assert_err(world.retire_as(&key, id), Error::Unauthorized);
        assert_err(
            world.close_index_as(&key, id, key.pubkey()),
            Error::Unauthorized,
        );
    }
    // Not while it is live.
    assert_err(
        world.close_index_as(&creator, id, admin.pubkey()),
        Error::NotRetired,
    );
    world.retire_as(&creator, id).unwrap();
    assert_eq!(world.spec(id).status, status::RETIRED);
    assert_err(world.retire_as(&creator, id), Error::IndexNotActive);
    world.tick(REBALANCE_INTERVAL);
    assert_err(world.set_weights(id, 2, 0, &good()), Error::IndexNotActive);

    // The rent goes back to whoever paid it, and to nobody else.
    assert_err(
        world.close_index_as(&creator, id, creator.pubkey()),
        KitError::InvalidAccount,
    );
    let rent = world.env.lamports(&spec(id));
    let before = world.env.lamports(&admin.pubkey());
    world.close_index_as(&creator, id, admin.pubkey()).unwrap();
    assert!(!world.env.exists(&spec(id)));
    assert_eq!(world.env.lamports(&admin.pubkey()), before + rent);

    // The admin can do both for any index; ids are not reused.
    let id = world.create_index(&IndexParams::default());
    assert_eq!(id, 2);
    world.retire_as(&admin, id).unwrap();
    world.close_index_as(&admin, id, admin.pubkey()).unwrap();
    assert_eq!(world.next_id(), 3);
}

#[test]
fn a_role_named_without_its_signature_is_nobody() {
    let mut world = World::local();
    let admin = world.admin();
    let guardian = world.guardian.pubkey();
    let creator = world.creator.pubkey();
    let mallory = outsider(&mut world);
    let id = world.create_index(&IndexParams::default());
    world.set_weights(id, 1, 0, &good()).unwrap();
    let before = world.env.data(&registry());

    // Mallory pays and signs; the role's address is only named.
    let mut roles = vec![SET_ROLES];
    for key in [mallory.pubkey(), guardian, mallory.pubkey(), SYSTEM] {
        roles.extend_from_slice(key.as_ref());
    }
    roles.push(3);
    let set_roles = world.env.ix(roles, vec![r(admin), w(registry())]);
    assert_err(world.env.send(set_roles, &[&mallory]), Error::Unauthorized);
    for role in [admin, guardian] {
        let pause = world
            .env
            .ix(vec![SET_PAUSE, PAUSE_ALL], vec![r(role), w(registry())]);
        assert_err(world.env.send(pause, &[&mallory]), Error::Unauthorized);
    }
    assert_eq!(world.env.data(&registry()), before);

    for role in [creator, admin] {
        let retire = world.env.ix(
            vec![RETIRE_INDEX],
            vec![r(role), r(registry()), w(spec(id))],
        );
        assert_err(world.env.send(retire, &[&mallory]), Error::Unauthorized);
    }
    assert_eq!(world.spec(id).status, status::ACTIVE);
    let creator_key = world.creator.insecure_clone();
    world.retire_as(&creator_key, id).unwrap();
    for role in [creator, admin] {
        let close = world.env.ix(
            vec![CLOSE_INDEX],
            vec![r(role), r(registry()), w(spec(id)), w(admin)],
        );
        assert_err(world.env.send(close, &[&mallory]), Error::Unauthorized);
    }
    assert!(world.env.exists(&spec(id)));
}

#[test]
fn init_payer_needs_the_admin_and_the_payers_own_address() {
    let mut world = World::new();
    world.init_registry(LOCAL).unwrap();
    let admin = world.admin_key();
    let mallory = outsider(&mut world);
    let data = || {
        let mut data = vec![INIT_PAYER];
        data.extend_from_slice(&1_000_000u64.to_le_bytes());
        data
    };

    assert_err(world.init_payer_as(&mallory, 0), Error::Unauthorized);
    // The admin named, Mallory signing.
    let unsigned = world.env.ix(
        data(),
        vec![w(admin.pubkey()), r(registry()), w(payer()), r(SYSTEM)],
    );
    assert_err(world.env.send(unsigned, &[&mallory]), Error::Unauthorized);
    // Some other address in the payer's place: even one that signs, which
    // the System program would happily create.
    let other = Keypair::new_from_array([77; 32]);
    let wrong = world.env.ix(
        data(),
        vec![
            ws(admin.pubkey()),
            r(registry()),
            ws(other.pubkey()),
            r(SYSTEM),
        ],
    );
    assert_err(
        world.env.send(wrong, &[&admin, &other]),
        KitError::InvalidAccount,
    );
    assert!(!world.env.exists(&other.pubkey()));
    assert!(!world.env.exists(&payer()));

    // The real thing, funded with what was asked.
    world.init_payer(1_000_000).unwrap();
    let rent = world.env.lamports(&payer()) - 1_000_000;
    assert!(rent > 0);
    assert_eq!(world.env.get::<Payer>(&payer()).disc, *b"DMPAYER_");
    // Once.
    assert!(world.init_payer(1).is_err());
    assert_eq!(world.env.lamports(&payer()), rent + 1_000_000);
}

/// `ComputeBudget111111111111111111111111111111`.
const COMPUTE_BUDGET: Address = Address::new_from_array([
    3, 6, 70, 111, 229, 33, 23, 50, 255, 236, 173, 186, 114, 195, 155, 231, 188, 140, 229, 187,
    197, 247, 18, 107, 44, 67, 155, 58, 64, 0, 0, 0,
]);

#[test]
fn the_largest_weight_set_fits_one_packet_with_a_priority_fee() {
    use solana_message::Message;
    use solana_transaction::Transaction;

    assert_eq!(
        COMPUTE_BUDGET.to_string(),
        "ComputeBudget111111111111111111111111111111"
    );
    let mut world = World::local();
    let reporter = world.reporter_key();
    let id = world.create_index(&IndexParams {
        min_n: 25,
        top_n: 25,
        cap_bps: 400,
        ..IndexParams::default()
    });
    let weights: Vec<Weight> = (1..=25).map(|i| (mint(i), 400, 400)).collect();
    assert_eq!(weights.len(), MAX_CONSTITUENTS);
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
        world.set_weights_ix(&reporter.pubkey(), id, 1, 0, &weights),
    ];
    let message = Message::new(&instructions, Some(&reporter.pubkey()));
    let tx = Transaction::new(&[&reporter], message, world.env.svm.latest_blockhash());
    // The wire form: a count byte, the signatures, then the message.
    let size = 1 + 64 * tx.signatures.len() + tx.message_data().len();
    // A version 0 transaction is two bytes longer than this legacy one:
    // the version byte and an empty list of lookup tables.
    assert!(size + 2 <= 1_232, "{size} bytes do not fit a packet");
    // One more constituent (36 bytes) would fill a legacy packet to the
    // last byte and not fit a version 0 one: that is where 25 comes from.
    assert_eq!(size, 1_196);
    assert!(size + 36 + 2 > 1_232);

    world.env.send_all(&instructions, &[&reporter]).unwrap();
    let spec = world.spec(id);
    assert_eq!((spec.status, spec.n), (status::ACTIVE, 25));
    assert_eq!(
        world.constituents(id)[24],
        Constituent {
            mint: mint(25).to_bytes(),
            w_sell_bps: 400,
            w_cap_bps: 400
        }
    );
}
