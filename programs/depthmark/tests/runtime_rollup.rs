#![cfg(feature = "runtime-tests")]
//! Rollup mode in LiteSVM: the payer is delegated on create, the pages and
//! states are ephemeral accounts, `ScheduleCrank` creates a Hydra crank,
//! and nothing is ever committed.
//!
//! LiteSVM has neither a rollup nor the Magic or Hydra programs, so:
//!
//! * Delegation runs against the REAL delegation program when its binary
//!   is found (`DLP_SO`, or `target/deploy/dlp.so` here or in rollup-kit),
//!   and those tests print a notice and pass when it is not. The same
//!   checks run against the kit's mock, always.
//! * Ephemeral accounts go to the kit's mock Magic program and the crank to
//!   a recorder at Hydra's address. Both only record what they were sent;
//!   each recorded call is compared with the official crates' own bytes.
//!
//! None of this shows what a real rollup does with these calls.

mod common;
use common::*;
use rollup_kit::pinocchio::error::ProgramError;

#[derive(Clone, Copy, PartialEq)]
enum Dlp {
    Real,
    Mock,
}

/// What the payer takes into the rollup in these tests.
const PAYER_LAMPORTS: u64 = 50_000_000;

/// The program with a delegation program, the mock Magic program and a
/// recorder at Hydra's address; nothing initialised. `None` when the real
/// binary is asked for and missing.
fn world(dlp: Dlp) -> Option<World> {
    let mut world = World::new();
    match dlp {
        Dlp::Real => {
            if !world.env.load_delegation_program() {
                eprintln!(
                    "skipped: no delegation program binary (set DLP_SO, see rollup-kit README)"
                );
                return None;
            }
        }
        Dlp::Mock => world.env.load_mock_delegation_program(),
    }
    world.env.load_mock_magic_program();
    world.env.load_recorder(HYDRA);
    Some(world)
}

/// Initialised in rollup mode with the payer shown as the rollup shows it.
fn in_rollup() -> World {
    let mut world = world(Dlp::Mock).unwrap();
    world.init_registry(VALIDATOR).unwrap();
    world.init_payer(PAYER_LAMPORTS).unwrap();
    world.env.enter_rollup(&[payer()]);
    world
}

fn seen(call: &MagicCall) -> Vec<(Address, bool, bool)> {
    call.accounts
        .iter()
        .map(|a| (a.address, a.is_signer, a.is_writable))
        .collect()
}

fn creation_delegates(dlp: Dlp) {
    let Some(mut world) = world(dlp) else { return };
    world.init_registry(VALIDATOR).unwrap();
    assert!(world.registry().rollup());
    let admin = world.admin();
    let before = world.env.lamports(&admin);
    world
        .init_payer(PAYER_LAMPORTS)
        .expect("InitPayer in rollup mode");
    assert!(world.env.is_delegated(&payer()), "the payer is delegated");
    assert_eq!(
        world.env.owner(&registry()),
        Some(ID),
        "the registry stays on Solana"
    );
    let buffer = pda(&[b"buffer", payer().as_ref()]);
    assert!(
        !world.env.exists(&buffer),
        "the buffer's lamports went back"
    );
    // Delegation keeps the account's bytes and what it was funded with. It
    // holds no page nonce yet.
    let state = world.env.get::<Payer>(&payer());
    assert_eq!((state.disc, state.version), (*b"DMPAYER_", 1));
    assert!(state
        .boards
        .iter()
        .chain(&state.levels)
        .all(|n| *n == [0; 8]));
    let rent = world
        .env
        .svm
        .minimum_balance_for_rent_exemption(size_of::<Payer>());
    assert_eq!(world.env.lamports(&payer()), rent + PAYER_LAMPORTS);
    // The admin paid that, a fee and the delegation records, nothing more.
    let spent = before - world.env.lamports(&admin);
    assert!(
        (rent + PAYER_LAMPORTS..rent + PAYER_LAMPORTS + 10_000_000).contains(&spent),
        "spent {spent}"
    );
    assert_err(
        world.init_payer(PAYER_LAMPORTS),
        KitError::AlreadyInitialized,
    );
}

#[test]
fn the_payer_is_delegated_against_the_real_delegation_program() {
    creation_delegates(Dlp::Real);
}

#[test]
fn the_payer_is_delegated_against_the_mock_delegation_program() {
    creation_delegates(Dlp::Mock);
}

fn delegation_refusals(dlp: Dlp) {
    let Some(mut world) = world(dlp) else { return };
    world.init_registry(VALIDATOR).unwrap();
    let admin = world.admin_key();
    let mut data = vec![INIT_PAYER];
    data.extend_from_slice(&PAYER_LAMPORTS.to_le_bytes());
    let head = [ws(admin.pubkey()), r(registry()), w(payer()), r(SYSTEM)];
    let tail = world.env.delegation_tail(&payer());
    let send = |world: &mut World, tail: Vec<AccountMeta>| {
        let accounts = head.iter().cloned().chain(tail).collect();
        world
            .env
            .send(world.env.ix(data.clone(), accounts), &[&admin])
    };
    // No tail, or a short one.
    assert_err(send(&mut world, vec![]), ProgramError::NotEnoughAccountKeys);
    assert_err(
        send(&mut world, tail[..4].to_vec()),
        ProgramError::NotEnoughAccountKeys,
    );
    // Some other account as the buffer, the delegation program or this program.
    for (index, wrong) in [(0, w(registry())), (3, r(SYSTEM)), (4, r(SYSTEM))] {
        let mut bad = tail.clone();
        bad[index] = wrong;
        assert_err(send(&mut world, bad), KitError::MagicBlockInvalidAccount);
    }
    assert!(!world.env.exists(&payer()), "nothing was left behind");
    // Only the admin creates the payer.
    let reporter = world.reporter_key();
    assert_err(
        world.init_payer_as(&reporter, PAYER_LAMPORTS),
        Error::Unauthorized,
    );
    send(&mut world, tail).expect("InitPayer with the right tail");
    assert!(world.env.is_delegated(&payer()));
}

#[test]
fn a_wrong_delegation_tail_is_refused_real() {
    delegation_refusals(Dlp::Real);
}

#[test]
fn a_wrong_delegation_tail_is_refused_mock() {
    delegation_refusals(Dlp::Mock);
}

#[test]
fn solana_cannot_use_the_delegated_payer() {
    let mut world = world(Dlp::Mock).unwrap();
    world.init_registry(VALIDATOR).unwrap();
    world.init_payer(PAYER_LAMPORTS).unwrap();
    // Still Solana's view: the delegation program holds the payer.
    assert_err(world.init_board(0), KitError::InvalidAccount);
    assert!(world.env.owner(&board(0)) != Some(ID));
}

#[test]
fn the_delegation_program_can_hand_the_payer_back() {
    let mut world = world(Dlp::Mock).unwrap();
    world.init_registry(VALIDATOR).unwrap();
    world.init_payer(PAYER_LAMPORTS).unwrap();
    let bytes = world.env.data(&payer());
    // Seeds of some other account do not open this one.
    for seeds in [vec![REGISTRY_SEED], vec![PAYER_SEED, b"x".as_slice()]] {
        assert_err(
            world.env.mock_undelegate(&payer(), &seeds),
            KitError::MagicBlockInvalidAccount,
        );
    }
    assert!(world.env.is_delegated(&payer()));
    world
        .env
        .mock_undelegate(&payer(), &[PAYER_SEED])
        .expect("the undelegate callback");
    assert_eq!(world.env.owner(&payer()), Some(ID));
    assert_eq!(world.env.data(&payer()), bytes);
}

#[test]
fn pages_and_states_are_ephemeral_accounts_sponsored_by_the_payer() {
    let mut world = in_rollup();
    let reporter = world.reporter_key();
    let cases = [
        (page_kind::TOKEN_BOARD, 2, board(2), size_of::<TokenBoard>()),
        (
            page_kind::LEVEL_BOARD,
            0,
            levels(0),
            size_of::<LevelBoard>(),
        ),
        // Index 9 lives on level page 0.
        (page_kind::INDEX_STATE, 9, state(9), size_of::<IndexState>()),
    ];
    for (kind, index, target, len) in cases {
        let lamports = world.env.lamports(&reporter.pubkey());
        let meta = world
            .init_page_as(&reporter, kind, index, target)
            .expect("InitPage in rollup mode");
        let calls = magic_calls(&meta);
        assert_eq!(calls.len(), 1);
        assert_eq!(
            calls[0].instruction(),
            MagicBlockInstruction::CreateEphemeralAccount {
                data_len: len as u32
            }
        );
        // The payer and the new account both sign; the vault takes the rent.
        assert_eq!(
            seen(&calls[0]),
            [
                (payer(), true, true),
                (target, true, true),
                (MAGIC_VAULT, false, true)
            ]
        );
        assert_eq!(calls[0].accounts[0].owner, ID);
        assert_eq!(world.env.owner(&target), Some(ID));
        assert_eq!(world.env.data(&target).len(), len);
        // The reporter paid the transaction fee and no rent.
        assert_eq!(world.env.lamports(&reporter.pubkey()), lamports - 5_000);
        // The parent keeps the nonce, so there is no second one.
        assert_err(
            world.init_page_as(&reporter, kind, index, target),
            KitError::AlreadyInitialized,
        );
    }
    assert_eq!(world.env.get::<TokenBoard>(&board(2)).page, 2);
    assert_eq!(world.env.get::<LevelBoard>(&levels(0)).page, 0);
    assert_eq!(world.state(9).id, 9);
    let payer_state = world.payer();
    assert_eq!(
        (payer_state.boards[2], payer_state.levels[0]),
        (board_nonce(2), levels_nonce(0))
    );
    assert_eq!(world.level(9).state_nonce, state_nonce(9));
}

#[test]
fn ephemeral_calls_need_the_real_vault_and_the_magic_program() {
    let mut world = in_rollup();
    let reporter = world.reporter_key();
    world.env.stage_ephemeral(board(0), size_of::<TokenBoard>());
    let mut data = vec![INIT_PAGE, page_kind::TOKEN_BOARD];
    data.extend_from_slice(&0u32.to_le_bytes());
    data.extend_from_slice(&board_nonce(0));
    let create = |world: &mut World, vault: AccountMeta, magic: AccountMeta| {
        let accounts = vec![
            ws(reporter.pubkey()),
            r(registry()),
            w(payer()),
            w(board(0)),
            r(SYSTEM),
            vault,
            magic,
        ];
        world
            .env
            .send(world.env.ix(data.clone(), accounts), &[&reporter])
    };
    assert_err(
        create(&mut world, w(registry()), r(MAGIC_PROGRAM)),
        KitError::MagicBlockInvalidAccount,
    );
    assert_err(
        create(&mut world, w(MAGIC_VAULT), r(SYSTEM)),
        KitError::MagicBlockInvalidAccount,
    );
    create(&mut world, w(MAGIC_VAULT), r(MAGIC_PROGRAM)).expect("InitPage");
}

/// An active five-token index in rollup mode: spec on Solana, everything
/// else in the rollup. Returns every transaction's metadata so far.
fn index_in_rollup() -> (World, u32, Vec<TransactionMetadata>) {
    let mut world = in_rollup();
    let reporter = world.reporter_key();
    let mut metas = vec![];
    let id = world.create_index(&IndexParams::default());
    let weights: Vec<Weight> = FIVE
        .iter()
        .enumerate()
        .map(|(i, (sell, cap))| (mint(i as u8 + 1), *sell, *cap))
        .collect();
    metas.push(world.set_weights(id, 1, 0, &weights).unwrap());
    metas.push(world.init_board(0).unwrap());
    metas.push(world.init_board(1).unwrap());
    metas.push(world.init_levels(0).unwrap());
    metas.push(world.init_state(id).unwrap());
    // Three tokens on page 0, two on page 1.
    let places = [(0u8, 0u8), (0, 1), (0, 2), (1, 0), (1, 1)];
    for (i, (page, slot)) in places.iter().enumerate() {
        metas.push(world.set_token(*page, *slot, mint(i as u8 + 1)).unwrap());
        let post = (*slot, (i as u64 + 1) * USD, 0, world.now());
        metas.push(world.post(*page, &[post]).unwrap());
    }
    metas.push(
        world
            .reseed_as(&reporter, id, (0, 0), 0, &places, &[0, 1])
            .unwrap(),
    );
    (world, id, metas)
}

#[test]
fn an_index_lives_in_the_rollup_and_nothing_is_committed() {
    let (mut world, id, mut metas) = index_in_rollup();
    assert_eq!(world.level(id).level, 1_000_000_000);

    world.tick(100);
    let now = world.now();
    metas.push(
        world
            .post(
                0,
                &[
                    (0, USD * 11 / 10, 0, now),
                    (1, 2 * USD, 0, now),
                    (2, 3 * USD, 0, now),
                ],
            )
            .unwrap(),
    );
    metas.push(
        world
            .post(1, &[(0, 4 * USD, 0, now), (1, 5 * USD, 0, now)])
            .unwrap(),
    );
    metas.push(world.update_level(id, &[0, 1]).unwrap());
    assert_eq!(world.level(id).level, 1_025_000_000);

    world.tick(ROLL_INTERVAL);
    let now = world.now();
    metas.push(
        world
            .post(
                0,
                &[
                    (0, USD * 11 / 10, 0, now),
                    (1, 2 * USD, 0, now),
                    (2, 3 * USD, 0, now),
                ],
            )
            .unwrap(),
    );
    metas.push(
        world
            .post(1, &[(0, 4 * USD, 0, now), (1, 5 * USD, 0, now)])
            .unwrap(),
    );
    metas.push(world.roll(id, &[0, 1]).unwrap());
    assert_eq!(world.state(id).base_level, 1_025_000_000);
    metas.push(
        world
            .schedule_crank(id, crank_kind::UPDATE_LEVEL, 40, 0, 1, &[0, 1])
            .unwrap(),
    );
    let (admin, reporter) = (world.admin_key(), world.reporter_key());
    metas.push(world.retire_as(&admin, id).unwrap());
    metas.push(world.close_state_as(&reporter, id, &[0, 1]).unwrap());

    // What Depthmark decided stays on Solana, under the program, and was
    // never handed to the delegation program.
    for address in [registry(), spec(id)] {
        assert_eq!(world.env.owner(&address), Some(ID));
    }
    // Every call to the Magic program created or closed a rollup-only
    // account. None scheduled a commit: prices, weights in use and levels
    // cannot reach Solana.
    let mut created = 0;
    let mut closed = 0;
    for call in metas.iter().flat_map(magic_calls) {
        match call.instruction() {
            MagicBlockInstruction::CreateEphemeralAccount { .. } => created += 1,
            MagicBlockInstruction::CloseEphemeralAccount => closed += 1,
            other => panic!("unexpected call to the Magic program: {other:?}"),
        }
    }
    assert_eq!((created, closed), (4, 1));
}

/// The instruction a crank was created to send, as a transaction would
/// carry it.
fn scheduled(program: Address, metas: &[(Address, bool)], data: &[u8]) -> Instruction {
    Instruction {
        program_id: program,
        accounts: metas
            .iter()
            .map(|(address, writable)| AccountMeta {
                pubkey: *address,
                is_signer: false,
                is_writable: *writable,
            })
            .collect(),
        data: data.to_vec(),
    }
}

/// Hydra's `Create` data as its documented wire layout has it.
fn hydra_create(
    seed: [u8; 32],
    authority: Address,
    start_slot: u64,
    interval_slots: u64,
    remaining: u64,
    instruction: &Instruction,
) -> Vec<u8> {
    let mut out = vec![0u8]; // Create
    out.extend_from_slice(&seed);
    out.extend_from_slice(authority.as_ref());
    for value in [start_slot, interval_slots, remaining, 0] {
        out.extend_from_slice(&value.to_le_bytes()); // start, interval, remaining, tip
    }
    out.extend_from_slice(&0u32.to_le_bytes()); // compute limit: the default
    out.push(instruction.accounts.len() as u8);
    out.extend_from_slice(&(instruction.data.len() as u16).to_le_bytes());
    out.extend_from_slice(instruction.program_id.as_ref());
    for meta in &instruction.accounts {
        out.push(if meta.is_writable { 2 } else { 0 });
        out.extend_from_slice(meta.pubkey.as_ref());
    }
    out.extend_from_slice(&instruction.data);
    out
}

#[test]
fn schedule_crank_creates_a_hydra_crank_for_the_instruction_a_client_sends() {
    let (mut world, id, _) = index_in_rollup();
    // A rollup that has run a while: a crank due from slot 0 would run
    // once a slot until it caught up with this one.
    const SLOT: u64 = 5_000_000;
    world.env.svm.warp_to_slot(SLOT);
    for (kind, interval, remaining, nonce) in [
        (crank_kind::UPDATE_LEVEL, 40u64, 0u64, 7u32),
        (crank_kind::ROLL, 1_728_000, 30, 8),
    ] {
        let meta = world
            .schedule_crank(id, kind, interval, remaining, nonce, &[0, 1])
            .expect("ScheduleCrank in rollup mode");
        let calls = recorded_calls(&meta, &HYDRA);
        assert_eq!(calls.len(), 1);
        assert!(magic_calls(&meta).is_empty());

        // The crank runs exactly what anyone would send by hand.
        let expected = if kind == crank_kind::ROLL {
            world.roll_ix(id, &[0, 1])
        } else {
            world.update_level_ix(id, &[0, 1])
        };
        let seed = crank_seed(kind, id, &crank_nonce(nonce));
        assert_eq!(
            calls[0].data,
            hydra_create(
                seed,
                payer(),
                SLOT + interval,
                interval,
                remaining,
                &expected
            )
        );
        // The same bytes as the official crate writes for these arguments.
        let metas: Vec<crank::SchedMeta> = expected
            .accounts
            .iter()
            .map(|meta| crank::SchedMeta {
                pubkey: meta.pubkey.to_bytes(),
                is_writable: meta.is_writable,
            })
            .collect();
        let args = crank::CreateArgs {
            seed,
            // The payer may cancel it (CancelCrank); a wallet cannot.
            authority: payer().to_bytes(),
            // The first run one interval from now.
            start_slot: SLOT + interval,
            interval_slots: interval,
            remaining,
            priority_tip: 0,
            cu_limit: 0,
            scheduled: &[crank::ScheduledIx {
                program_id: ID.to_bytes(),
                metas: &metas,
                data: &expected.data,
            }],
        };
        let mut official = [0u8; 512];
        let written = args.write_to(&mut official);
        assert_eq!(calls[0].data, official[..written]);

        // The payer sponsors the crank and signs; the crank is its PDA
        // under Hydra for this seed.
        let crank_address = World::crank_address(kind, id, nonce);
        assert_eq!(
            crank_address,
            Address::find_program_address(&[b"crank", payer().as_ref(), &seed], &HYDRA).0
        );
        assert_eq!(
            seen(&calls[0]),
            [
                (payer(), true, true),
                (crank_address, false, true),
                (MAGIC_VAULT, false, true),
                (MAGIC_PROGRAM, false, false),
            ]
        );
    }

    // The instruction a crank was given runs as it is, signed by nobody
    // but the fee payer.
    world.tick(1);
    let template = world.update_level_ix(id, &[0, 1]);
    let pairs: Vec<(Address, bool)> = template
        .accounts
        .iter()
        .map(|meta| (meta.pubkey, meta.is_writable))
        .collect();
    let before = world.level(id).seq;
    world
        .env
        .send_payer(scheduled(ID, &pairs, &[UPDATE_LEVEL]))
        .expect("the scheduled UpdateLevel");
    assert_eq!(world.level(id).seq, before + 1);
}

#[test]
fn schedule_crank_refuses_wrong_rollup_accounts() {
    let (mut world, id, _) = index_in_rollup();
    let reporter = world.reporter_key();
    let good = world.schedule_crank_ix(&reporter.pubkey(), id, 0, 40, 0, 1, &[0, 1]);
    let other_crank = World::crank_address(0, id, 2);
    for (index, wrong) in [
        (5, w(registry())),    // not the payer
        (6, w(other_crank)),   // the crank of another nonce
        (7, w(registry())),    // not the vault
        (8, r(SYSTEM)),        // not the Magic program
        (9, r(MAGIC_PROGRAM)), // not Hydra
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        let error = if index == 5 {
            KitError::InvalidAccount
        } else {
            KitError::MagicBlockInvalidAccount
        };
        assert_err(world.env.send(bad, &[&reporter]), error);
    }
    // The pages must be the index's own, as in local mode.
    let missing = world.schedule_crank_ix(&reporter.pubkey(), id, 0, 40, 0, 1, &[0]);
    assert_err(world.env.send(missing, &[&reporter]), Error::MissingPage);
    // A first run past the last slot there is.
    world.env.svm.warp_to_slot(1);
    let never = world.schedule_crank_ix(&reporter.pubkey(), id, 0, u64::MAX, 0, 1, &[0, 1]);
    assert_err(
        world.env.send(never, &[&reporter]),
        KitError::ArithmeticOverflow,
    );
    let meta = world.env.send(good, &[&reporter]).unwrap();
    assert_eq!(recorded_calls(&meta, &HYDRA).len(), 1);
}

#[test]
fn cancel_crank_has_hydra_cancel_with_the_payer_as_authority() {
    let (mut world, id, _) = index_in_rollup();
    let reporter = world.reporter_key();
    world
        .schedule_crank(id, crank_kind::UPDATE_LEVEL, 40, 0, 1, &[0, 1])
        .unwrap();
    let crank_address = World::crank_address(crank_kind::UPDATE_LEVEL, id, 1);
    let good = world.cancel_crank_ix(&reporter.pubkey(), crank_address);

    // Only a reporter.
    let stranger = world.env.funded(Keypair::new());
    for key in [stranger, world.admin_key()] {
        let ix = world.cancel_crank_ix(&key.pubkey(), crank_address);
        assert_err(world.env.send(ix, &[&key]), Error::Unauthorized);
    }
    for (index, wrong, error) in [
        (2, w(registry()), KitError::InvalidAccount), // not the payer
        (4, w(registry()), KitError::MagicBlockInvalidAccount), // not the vault
        (5, r(SYSTEM), KitError::MagicBlockInvalidAccount), // not the Magic program
        (6, r(MAGIC_PROGRAM), KitError::MagicBlockInvalidAccount), // not Hydra
    ] {
        let mut bad = good.clone();
        bad.accounts[index] = wrong;
        assert_err(world.env.send(bad, &[&reporter]), error);
    }

    // Hydra's Cancel (discriminator 2), signed by the payer as the crank's
    // authority, which takes the rent back.
    let meta = world.env.send(good, &[&reporter]).expect("CancelCrank");
    let calls = recorded_calls(&meta, &HYDRA);
    assert_eq!(calls.len(), 1);
    assert!(magic_calls(&meta).is_empty());
    assert_eq!(calls[0].data, [2]);
    assert_eq!(
        seen(&calls[0]),
        [
            (payer(), true, true),
            (crank_address, false, true),
            (payer(), true, true),
            (MAGIC_VAULT, false, true),
            (MAGIC_PROGRAM, false, false),
        ]
    );
}

#[test]
fn close_state_closes_the_ephemeral_account() {
    let (mut world, id, _) = index_in_rollup();
    let (admin, reporter) = (world.admin_key(), world.reporter_key());
    world.retire_as(&admin, id).unwrap();
    let meta = world.close_state_as(&reporter, id, &[0, 1]).unwrap();
    let calls = magic_calls(&meta);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].instruction(),
        MagicBlockInstruction::CloseEphemeralAccount
    );
    // The payer signs and takes the refund.
    assert_eq!(
        seen(&calls[0]),
        [
            (payer(), true, true),
            (state(id), false, true),
            (MAGIC_VAULT, false, true)
        ]
    );
    assert_eq!(world.level(id), LevelSlot::default());
    assert_eq!((world.token(0, 0).refs, world.token(1, 1).refs), (0, 0));

    // The wrong vault or Magic program is refused.
    let (mut world, id, _) = index_in_rollup();
    world.retire_as(&admin, id).unwrap();
    let good = vec![
        ws(reporter.pubkey()),
        r(registry()),
        r(spec(id)),
        w(state(id)),
        w(level_page(id)),
        w(payer()),
        w(MAGIC_VAULT),
        r(MAGIC_PROGRAM),
        w(board(0)),
        w(board(1)),
    ];
    for (index, wrong) in [(6, w(registry())), (7, r(SYSTEM))] {
        let mut bad = good.clone();
        bad[index] = wrong;
        let ix = world.env.ix(vec![CLOSE_STATE], bad);
        assert_err(
            world.env.send(ix, &[&reporter]),
            KitError::MagicBlockInvalidAccount,
        );
    }
}

/// Every account the rollup creates for Depthmark, and both cranks, ends
/// with a nonce the reporter picks for the transaction that makes it, and
/// that transaction writes it into the account's parent (rollup-kit's
/// "Addresses nobody can block"). Until acfb2a0 each sat at an address
/// anyone could work out: `["board", page]`, `["levels", page]`,
/// `["state", id]`, and the cranks at the spec's epoch as their nonce, and
/// a stranger's lamports there blocked them for as long as they stayed.
/// Funding those addresses now blocks nothing. A stranger who funded the
/// address of the very nonce sent is refused with `AddressTaken` before
/// anything is made, and the next nonce works.
#[test]
fn a_stranger_cannot_block_the_rollup_accounts_or_the_cranks() {
    let mut world = in_rollup();
    let id = world.create_index(&IndexParams::default());
    let weights: Vec<Weight> = FIVE
        .iter()
        .enumerate()
        .map(|(i, (sell, cap))| (mint(i as u8 + 1), *sell, *cap))
        .collect();
    world.set_weights(id, 1, 0, &weights).unwrap();
    // The addresses anyone could work out before.
    for target in [
        pda(&[BOARD_SEED, &[0]]),
        pda(&[LEVELS_SEED, &0u16.to_le_bytes()]),
        pda(&[STATE_SEED, &id.to_le_bytes()]),
    ] {
        world.env.squat(target);
    }
    let reporter = world.reporter_key();
    let guessed = [0x66; 8];
    let cases = [
        (page_kind::TOKEN_BOARD, 0, board_at(0, &guessed)),
        (page_kind::LEVEL_BOARD, 0, levels_at(0, &guessed)),
        (page_kind::INDEX_STATE, id, state_at(id, &guessed)),
    ];
    for (kind, index, at_guess) in cases {
        world.env.squat(at_guess);
        assert_err(
            world.init_page_with(&reporter, kind, index, guessed, at_guess),
            KitError::AddressTaken,
        );
        assert_eq!(world.env.owner(&at_guess), Some(SYSTEM), "nothing made");
        // Another nonce.
        match kind {
            page_kind::TOKEN_BOARD => world.init_board(0),
            page_kind::LEVEL_BOARD => world.init_levels(0),
            _ => world.init_state(id),
        }
        .expect("made at a fresh nonce");
    }
    assert_eq!(
        (world.payer().boards[0], world.payer().levels[0]),
        (board_nonce(0), levels_nonce(0))
    );
    assert_eq!(world.level(id).state_nonce, state_nonce(id));

    // The cranks of an index live in the rollup.
    let (mut world, id, _) = index_in_rollup();
    let epoch = world.spec(id).epoch;
    for kind in [crank_kind::UPDATE_LEVEL, crank_kind::ROLL] {
        // The old seed, with the epoch where the nonce now goes.
        let mut old_seed = [0u8; 32];
        old_seed[..9].copy_from_slice(b"depthmark");
        old_seed[9] = kind;
        old_seed[10..14].copy_from_slice(&id.to_le_bytes());
        old_seed[14..18].copy_from_slice(&epoch.to_le_bytes());
        world.env.squat(crank::crank_address(&payer(), &old_seed));
        world.env.squat(World::crank_address(kind, id, 99));
        assert_err(
            world.schedule_crank(id, kind, 600, 0, 99, &[0, 1]),
            KitError::AddressTaken,
        );
        assert_eq!(world.state(id).cranks[usize::from(kind)], [0; 8]);
        world
            .schedule_crank(id, kind, 600, 0, 1, &[0, 1])
            .expect("scheduled at a fresh nonce");
        assert_eq!(world.state(id).cranks[usize::from(kind)], crank_nonce(1));
    }
}
