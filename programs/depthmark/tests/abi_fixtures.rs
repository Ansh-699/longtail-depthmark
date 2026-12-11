#![cfg(feature = "runtime-tests")]
//! Fixtures for the TypeScript client (`clients/depthmark`): error codes,
//! opcodes, constants, layouts with every field offset, PDAs, live account
//! bytes with the values Rust reads from them, and one of every instruction
//! taken from a LiteSVM run in rollup mode in which each of them succeeded.
//! `clients/depthmark/test` must reproduce them byte for byte.
//!
//! ```sh
//! GENERATE_FIXTURES=1 cargo test -p depthmark --features runtime-tests --test abi_fixtures
//! ```
//! rewrites `clients/depthmark/fixtures/depthmark.json`; without the
//! variable the test fails when the committed file is stale.

mod common;
use common::*;
use core::mem::offset_of;
use depthmark_reader::Error as ReadError;
use serde_json::{json, Map, Value};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn key(bytes: [u8; 32]) -> String {
    Address::new_from_array(bytes).to_string()
}

/// Every error of the program. No wildcard: a new variant does not compile
/// until it is named here and listed below.
fn error_name(error: Error) -> &'static str {
    match error {
        Error::InvalidInstruction => "InvalidInstruction",
        Error::Unauthorized => "Unauthorized",
        Error::Paused => "Paused",
        Error::RuleTooLong => "RuleTooLong",
        Error::BadParams => "BadParams",
        Error::WeightsSum => "WeightsSum",
        Error::WeightAboveCap => "WeightAboveCap",
        Error::TooFewConstituents => "TooFewConstituents",
        Error::RebalanceTooSoon => "RebalanceTooSoon",
        Error::EpochMismatch => "EpochMismatch",
        Error::MintMismatch => "MintMismatch",
        Error::StalePrice => "StalePrice",
        Error::PriceMoveTooLarge => "PriceMoveTooLarge",
        Error::ConfidenceTooWide => "ConfidenceTooWide",
        Error::RollTooSoon => "RollTooSoon",
        Error::IndexNotActive => "IndexNotActive",
        Error::NotRetired => "NotRetired",
        Error::SlotInUse => "SlotInUse",
        Error::MissingPage => "MissingPage",
    }
}

const ERRORS: [Error; 19] = [
    Error::InvalidInstruction,
    Error::Unauthorized,
    Error::Paused,
    Error::RuleTooLong,
    Error::BadParams,
    Error::WeightsSum,
    Error::WeightAboveCap,
    Error::TooFewConstituents,
    Error::RebalanceTooSoon,
    Error::EpochMismatch,
    Error::MintMismatch,
    Error::StalePrice,
    Error::PriceMoveTooLarge,
    Error::ConfidenceTooWide,
    Error::RollTooSoon,
    Error::IndexNotActive,
    Error::NotRetired,
    Error::SlotInUse,
    Error::MissingPage,
];

fn read_error_name(error: ReadError) -> &'static str {
    match error {
        ReadError::NotALevelBoard => "NotALevelBoard",
        ReadError::WrongPage => "WrongPage",
        ReadError::UnknownIndex => "UnknownIndex",
        ReadError::Halted => "Halted",
        ReadError::Stale => "Stale",
        ReadError::ConfidenceTooWide => "ConfidenceTooWide",
    }
}

const READ_ERRORS: [ReadError; 6] = [
    ReadError::NotALevelBoard,
    ReadError::WrongPage,
    ReadError::UnknownIndex,
    ReadError::Halted,
    ReadError::Stale,
    ReadError::ConfidenceTooWide,
];

fn instruction(name: &str, ix: &Instruction) -> Value {
    let accounts: Vec<Value> = ix
        .accounts
        .iter()
        .map(|m| json!([m.pubkey.to_string(), m.is_signer, m.is_writable]))
        .collect();
    json!({"name": name, "data": hex(&ix.data), "accounts": accounts})
}

fn layout(disc: &[u8], size: usize, fields: &[(&str, usize)]) -> Value {
    let fields: Map<String, Value> = fields
        .iter()
        .map(|(name, offset)| (name.to_string(), json!(offset)))
        .collect();
    json!({"disc": String::from_utf8_lossy(disc), "size": size, "fields": fields})
}

fn layouts() -> Value {
    use rollup_kit::account::Layout;
    json!({
        "Registry": layout(&Registry::DISC, size_of::<Registry>(), &[
            ("bump", offset_of!(Registry, bump)),
            ("pause", offset_of!(Registry, pause)),
            ("max_per_creator", offset_of!(Registry, max_per_creator)),
            ("index_count", offset_of!(Registry, index_count)),
            ("admin", offset_of!(Registry, admin)),
            ("guardian", offset_of!(Registry, guardian)),
            ("reporters", offset_of!(Registry, reporters)),
            ("validator", offset_of!(Registry, validator)),
        ]),
        "IndexSpec": layout(&IndexSpec::DISC, size_of::<IndexSpec>(), &[
            ("bump", offset_of!(IndexSpec, bump)),
            ("status", offset_of!(IndexSpec, status)),
            ("n", offset_of!(IndexSpec, n)),
            ("min_n", offset_of!(IndexSpec, min_n)),
            ("top_n", offset_of!(IndexSpec, top_n)),
            ("cap_bps", offset_of!(IndexSpec, cap_bps)),
            ("id", offset_of!(IndexSpec, id)),
            ("epoch", offset_of!(IndexSpec, epoch)),
            ("created_at", offset_of!(IndexSpec, created_at)),
            ("rebalanced_at", offset_of!(IndexSpec, rebalanced_at)),
            ("impact_bps", offset_of!(IndexSpec, impact_bps)),
            ("rule_len", offset_of!(IndexSpec, rule_len)),
            ("flags", offset_of!(IndexSpec, flags)),
            ("creator", offset_of!(IndexSpec, creator)),
            ("payer", offset_of!(IndexSpec, payer)),
            ("name", offset_of!(IndexSpec, name)),
            ("rule", offset_of!(IndexSpec, rule)),
            ("constituents", offset_of!(IndexSpec, constituents)),
        ]),
        "Constituent": layout(b"", size_of::<Constituent>(), &[
            ("mint", offset_of!(Constituent, mint)),
            ("w_sell_bps", offset_of!(Constituent, w_sell_bps)),
            ("w_cap_bps", offset_of!(Constituent, w_cap_bps)),
        ]),
        "Payer": layout(&Payer::DISC, size_of::<Payer>(), &[
            ("bump", offset_of!(Payer, bump)),
            ("boards", offset_of!(Payer, boards)),
            ("levels", offset_of!(Payer, levels)),
        ]),
        "TokenBoard": layout(&TokenBoard::DISC, size_of::<TokenBoard>(), &[
            ("bump", offset_of!(TokenBoard, bump)),
            ("page", offset_of!(TokenBoard, page)),
            ("slots", offset_of!(TokenBoard, slots)),
        ]),
        "TokenSlot": layout(b"", size_of::<TokenSlot>(), &[
            ("mint", offset_of!(TokenSlot, mint)),
            ("price", offset_of!(TokenSlot, price)),
            ("publish_time", offset_of!(TokenSlot, publish_time)),
            ("seq", offset_of!(TokenSlot, seq)),
            ("conf_bps", offset_of!(TokenSlot, conf_bps)),
            ("flags", offset_of!(TokenSlot, flags)),
            ("refs", offset_of!(TokenSlot, refs)),
        ]),
        "IndexState": layout(&IndexState::DISC, size_of::<IndexState>(), &[
            ("bump", offset_of!(IndexState, bump)),
            ("n", offset_of!(IndexState, n)),
            ("epoch", offset_of!(IndexState, epoch)),
            ("base_level", offset_of!(IndexState, base_level)),
            ("base_cap_level", offset_of!(IndexState, base_cap_level)),
            ("base_time", offset_of!(IndexState, base_time)),
            ("id", offset_of!(IndexState, id)),
            ("max_age_s", offset_of!(IndexState, max_age_s)),
            ("cranks", offset_of!(IndexState, cranks)),
            ("c", offset_of!(IndexState, c)),
        ]),
        "StateConstituent": layout(b"", size_of::<StateConstituent>(), &[
            ("mint", offset_of!(StateConstituent, mint)),
            ("base_price", offset_of!(StateConstituent, base_price)),
            ("dw_sell", offset_of!(StateConstituent, dw_sell)),
            ("dw_cap", offset_of!(StateConstituent, dw_cap)),
            ("page", offset_of!(StateConstituent, page)),
            ("slot", offset_of!(StateConstituent, slot)),
        ]),
        "LevelBoard": layout(&LevelBoard::DISC, size_of::<LevelBoard>(), &[
            ("bump", offset_of!(LevelBoard, bump)),
            ("page", offset_of!(LevelBoard, page)),
            ("slots", offset_of!(LevelBoard, slots)),
        ]),
        "LevelSlot": layout(b"", size_of::<LevelSlot>(), &[
            ("index_id", offset_of!(LevelSlot, index_id)),
            ("epoch", offset_of!(LevelSlot, epoch)),
            ("level", offset_of!(LevelSlot, level)),
            ("cap_level", offset_of!(LevelSlot, cap_level)),
            ("ema_level", offset_of!(LevelSlot, ema_level)),
            ("publish_time", offset_of!(LevelSlot, publish_time)),
            ("updated_at", offset_of!(LevelSlot, updated_at)),
            ("seq", offset_of!(LevelSlot, seq)),
            ("conf_bps", offset_of!(LevelSlot, conf_bps)),
            ("stale_bps", offset_of!(LevelSlot, stale_bps)),
            ("live", offset_of!(LevelSlot, live)),
            ("n", offset_of!(LevelSlot, n)),
            ("flags", offset_of!(LevelSlot, flags)),
            ("state_nonce", offset_of!(LevelSlot, state_nonce)),
        ]),
    })
}

fn token_json(slot: &TokenSlot) -> Value {
    json!({
        "mint": key(slot.mint),
        "price": slot.price.to_string(),
        "publishTime": slot.publish_time.to_string(),
        "seq": slot.seq.to_string(),
        "confBps": slot.conf_bps,
        "flags": slot.flags,
        "refs": slot.refs,
    })
}

fn level_json(slot: &LevelSlot) -> Value {
    json!({
        "indexId": slot.index_id,
        "epoch": slot.epoch,
        "level": slot.level.to_string(),
        "capLevel": slot.cap_level.to_string(),
        "emaLevel": slot.ema_level.to_string(),
        "publishTime": slot.publish_time.to_string(),
        "updatedAt": slot.updated_at.to_string(),
        "seq": slot.seq.to_string(),
        "confBps": slot.conf_bps,
        "staleBps": slot.stale_bps,
        "live": slot.live,
        "n": slot.n,
        "flags": slot.flags,
        "stateNonce": hex(&slot.state_nonce),
    })
}

/// A nonce as the client decodes it: hex, or null for "not made".
fn nonce_json(nonce: &Nonce) -> Value {
    if *nonce == [0; 8] {
        Value::Null
    } else {
        json!(hex(nonce))
    }
}

fn build() -> Value {
    const PAYER_LAMPORTS: u64 = 50_000_000;
    let mut world = World::new();
    world.env.load_mock_delegation_program();
    world.env.load_mock_magic_program();
    world.env.load_recorder(HYDRA);
    let mut instructions = vec![];
    // The instruction the last call sent.
    macro_rules! record {
        ($name:expr, $call:expr) => {{
            $call.expect($name);
            instructions.push(instruction($name, world.env.sent.last().unwrap()));
        }};
    }
    let admin = world.admin_key();
    let guardian = world.guardian.insecure_clone();
    let creator = world.creator.insecure_clone();
    let reporter = world.reporter_key();
    let second_reporter = Address::new_from_array([9; 32]);

    // ---- Solana ----
    record!("initRegistry", world.init_registry(VALIDATOR));
    record!(
        "setRoles",
        world.set_roles_as(
            &admin,
            SYSTEM,
            guardian.pubkey(),
            [reporter.pubkey(), second_reporter],
            5
        )
    );
    record!("setPause", world.set_pause_as(&guardian, PAUSE_CREATE));
    world.set_pause_as(&admin, 0).unwrap();
    record!("initPayer", world.init_payer(PAYER_LAMPORTS));
    let params = IndexParams::default();
    let id = world.next_id();
    record!("createIndex", world.create_index_as(&creator, &params));
    let weights: Vec<Weight> = FIVE
        .iter()
        .enumerate()
        .map(|(i, (sell, cap))| (mint(i as u8 + 1), *sell, *cap))
        .collect();
    record!("setWeights", world.set_weights(id, 1, 0, &weights));
    let registry_bytes = world.env.data(&registry());
    let spec_bytes = world.env.data(&spec(id));

    // ---- the rollup ----
    world.env.enter_rollup(&[payer()]);
    record!("initPageBoard", world.init_board(0));
    world.init_board(1).unwrap();
    record!("initPageLevels", world.init_levels(0));
    record!("initPageState", world.init_state(id));
    // Three tokens on page 0, two on page 1.
    let places = [(0u8, 0u8), (0, 1), (0, 2), (1, 0), (1, 1)];
    for (i, (page, slot)) in places.iter().enumerate() {
        let call = world.set_token(*page, *slot, mint(i as u8 + 1));
        if i == 0 {
            record!("setToken", call);
        } else {
            call.unwrap();
        }
    }
    let now = world.now();
    let first: Vec<Post> = vec![
        (0, USD, 12, now),
        (1, 2 * USD, 0, now),
        (2, 3 * USD, 150, now),
    ];
    record!("postPrices", world.post(0, &first));
    world
        .post(1, &[(0, 4 * USD, 0, now), (1, 5 * USD, 30, now)])
        .unwrap();
    record!(
        "reseed",
        world.reseed_as(&reporter, id, (0, 0), 45, &places, &[0, 1])
    );
    // Prices move, a level is published.
    world.tick(10);
    let now = world.now();
    world
        .post(
            0,
            &[
                (0, USD + USD / 100, 20, now),
                (1, 2 * USD, 0, now),
                (2, 3 * USD, 0, now),
            ],
        )
        .unwrap();
    world
        .post(1, &[(0, 4 * USD, 0, now), (1, 5 * USD - USD / 50, 40, now)])
        .unwrap();
    record!("updateLevel", world.update_level(id, &[0, 1]));
    record!(
        "scheduleCrank",
        world.schedule_crank(id, crank_kind::UPDATE_LEVEL, 40, 0, 7, &[0, 1])
    );
    record!(
        "cancelCrank",
        world.cancel_crank(crank_kind::UPDATE_LEVEL, id, 7)
    );
    // A day on, the base rolls.
    world.tick(DAY);
    let now = world.now();
    world
        .post(
            0,
            &[
                (0, USD + USD / 50, 5, now),
                (1, 2 * USD + USD / 10, 0, now),
                (2, 3 * USD, 0, now),
            ],
        )
        .unwrap();
    world
        .post(1, &[(0, 4 * USD - USD / 5, 0, now), (1, 5 * USD, 9, now)])
        .unwrap();
    record!("roll", world.roll(id, &[0, 1]));
    world.tick(7);
    let now = world.now();
    world.post(0, &[(0, USD + USD / 25, 5, now)]).unwrap();
    world.update_level(id, &[0, 1]).unwrap();
    let board_bytes = world.env.data(&board(0));
    let state_bytes = world.env.data(&state(id));
    let levels_bytes = world.env.data(&level_page(id));
    let payer_bytes = world.env.data(&payer());
    let payer_state = world.payer();
    let registry_state = world.registry();
    let spec_state = world.spec(id);
    let board_state: TokenBoard = world.env.get(&board(0));
    let index_state = world.state(id);
    let level = world.level(id);

    // ---- the end of an index ----
    record!("retireIndex", world.retire_as(&creator, id));
    record!("closeState", world.close_state_as(&reporter, id, &[0, 1]));
    record!(
        "closeIndex",
        world.close_index_as(&creator, id, admin.pubkey())
    );

    let errors: Map<String, Value> = ERRORS
        .iter()
        .map(|e| (error_name(*e).to_string(), json!(*e as u32)))
        .collect();
    let read_errors: Map<String, Value> = READ_ERRORS
        .iter()
        .map(|e| (read_error_name(*e).to_string(), json!(*e as u32)))
        .collect();
    let dlp = |tag: &[u8], account: &Address| {
        Address::find_program_address(&[tag, account.as_ref()], &DELEGATION_PROGRAM)
            .0
            .to_string()
    };
    let used = usize::from(spec_state.n);
    let held = usize::from(index_state.n);

    json!({
        "programId": ID.to_string(),
        "errors": errors,
        "readErrors": read_errors,
        "opcodes": {
            "initRegistry": INIT_REGISTRY, "setRoles": SET_ROLES, "setPause": SET_PAUSE,
            "initPayer": INIT_PAYER, "createIndex": CREATE_INDEX, "setWeights": SET_WEIGHTS,
            "retireIndex": RETIRE_INDEX, "closeIndex": CLOSE_INDEX, "initPage": INIT_PAGE,
            "setToken": SET_TOKEN, "postPrices": POST_PRICES, "reseed": RESEED,
            "updateLevel": UPDATE_LEVEL, "roll": ROLL, "scheduleCrank": SCHEDULE_CRANK,
            "closeState": CLOSE_STATE, "cancelCrank": CANCEL_CRANK,
        },
        "constants": {
            "maxConstituents": MAX_CONSTITUENTS, "minConstituents": MIN_CONSTITUENTS,
            "maxRuleLen": MAX_RULE_LEN, "tokensPerPage": TOKENS_PER_PAGE,
            "slotsPerPage": SLOTS_PER_PAGE, "maxPages": MAX_PAGES, "maxPosts": MAX_POSTS,
            "maxIndexId": MAX_INDEX_ID, "boardPages": BOARD_PAGES, "levelPages": LEVEL_PAGES,
            "bps": BPS, "weightOne": WEIGHT_ONE,
            "levelScale": LEVEL_SCALE.to_string(), "baseLevel": BASE_LEVEL.to_string(),
            "priceScale": USD.to_string(),
            "pauseCreate": PAUSE_CREATE, "pauseReporter": PAUSE_REPORTER,
            "statusDraft": status::DRAFT, "statusActive": status::ACTIVE,
            "statusSuspended": status::SUSPENDED, "statusRetired": status::RETIRED,
            "weightsEmergency": WEIGHTS_EMERGENCY,
            "tokenRetired": TOKEN_RETIRED, "tokenRejected": TOKEN_REJECTED,
            "flagDegraded": FLAG_DEGRADED, "flagHalted": FLAG_HALTED,
            "pageTokenBoard": page_kind::TOKEN_BOARD, "pageLevelBoard": page_kind::LEVEL_BOARD,
            "pageIndexState": page_kind::INDEX_STATE,
            "crankUpdateLevel": crank_kind::UPDATE_LEVEL, "crankRoll": crank_kind::ROLL,
            "defaultMaxAgeS": DEFAULT_MAX_AGE_S, "rollIntervalS": ROLL_INTERVAL,
            "rebalanceIntervalS": REBALANCE_INTERVAL, "emaSeconds": EMA_SECONDS,
            "maxConfidenceBps": PRICE_CAPS.max_confidence_bps,
        },
        "layouts": layouts(),
        "inputs": {
            "admin": admin.pubkey().to_string(),
            "guardian": guardian.pubkey().to_string(),
            "creator": creator.pubkey().to_string(),
            "reporter": reporter.pubkey().to_string(),
            "secondReporter": second_reporter.to_string(),
            "validator": key(VALIDATOR),
            "maxPerCreator": 5,
            "payerLamports": PAYER_LAMPORTS.to_string(),
            "indexId": id,
            "index": {
                "minN": params.min_n, "topN": params.top_n, "capBps": params.cap_bps,
                "impactBps": params.impact_bps, "name": params.name,
                "rule": String::from_utf8(params.rule.clone()).unwrap(),
            },
            "weights": weights.iter().map(|(m, sell, cap)| json!([m.to_string(), sell, cap])).collect::<Vec<_>>(),
            "setToken": {"page": 0, "slot": 0, "mint": mint(1).to_string()},
            "posts": first.iter().map(|(slot, price, conf, time)| json!([slot, price.to_string(), conf, time.to_string()])).collect::<Vec<_>>(),
            "reseed": {"maxAgeS": 45, "refs": places.iter().map(|(p, s)| json!([p, s])).collect::<Vec<_>>(), "pages": [0, 1]},
            "crank": {"kind": crank_kind::UPDATE_LEVEL, "intervalSlots": "40", "remaining": "0", "nonce": hex(&crank_nonce(7))},
            "nonces": {
                "board0": hex(&board_nonce(0)), "board1": hex(&board_nonce(1)),
                "board31": hex(&board_nonce(31)), "levels0": hex(&levels_nonce(0)),
                "levels62": hex(&levels_nonce(62)), "levels63": hex(&levels_nonce(63)),
                "state": hex(&state_nonce(id)),
            },
        },
        "pdas": {
            "registry": registry().to_string(),
            "payer": payer().to_string(),
            "spec": spec(id).to_string(),
            "board0": board(0).to_string(),
            "board1": board(1).to_string(),
            "board31": board(31).to_string(),
            "state": state(id).to_string(),
            "levels0": levels(0).to_string(),
            "levels63": levels(63).to_string(),
            "levelPageOf8000": level_page(8_000).to_string(),
            "crank": World::crank_address(crank_kind::UPDATE_LEVEL, id, 7).to_string(),
            "crankSeed": hex(&crank_seed(crank_kind::UPDATE_LEVEL, id, &crank_nonce(7))),
            "delegationBuffer": pda(&[b"buffer", payer().as_ref()]).to_string(),
            "delegationRecord": dlp(b"delegation", &payer()),
            "delegationMetadata": dlp(b"delegation-metadata", &payer()),
            "hydraProgram": HYDRA.to_string(),
            "magicVault": MAGIC_VAULT.to_string(),
            "magicProgram": MAGIC_PROGRAM.to_string(),
        },
        "samples": {
            "registry": {"hex": hex(&registry_bytes), "values": {
                "pause": registry_state.pause,
                "maxPerCreator": registry_state.max_per_creator,
                "indexCount": registry_state.index_count,
                "admin": key(registry_state.admin),
                "guardian": key(registry_state.guardian),
                "reporters": [key(registry_state.reporters[0]), key(registry_state.reporters[1])],
                "validator": key(registry_state.validator),
            }},
            "spec": {"hex": hex(&spec_bytes), "values": {
                "status": spec_state.status, "n": spec_state.n, "minN": spec_state.min_n,
                "topN": spec_state.top_n, "capBps": spec_state.cap_bps, "id": spec_state.id,
                "epoch": spec_state.epoch,
                "createdAt": spec_state.created_at.to_string(),
                "rebalancedAt": spec_state.rebalanced_at.to_string(),
                "impactBps": spec_state.impact_bps, "flags": spec_state.flags,
                "creator": key(spec_state.creator), "payer": key(spec_state.payer),
                "name": params.name,
                "rule": String::from_utf8(params.rule.clone()).unwrap(),
                "constituents": spec_state.constituents[..used].iter().map(|c| json!({
                    "mint": key(c.mint), "wSellBps": c.w_sell_bps, "wCapBps": c.w_cap_bps,
                })).collect::<Vec<_>>(),
            }},
            "board": {"hex": hex(&board_bytes), "values": {
                "page": board_state.page,
                "slots": board_state.slots[..4].iter().map(token_json).collect::<Vec<_>>(),
            }},
            "payer": {"hex": hex(&payer_bytes), "values": {
                "boards": payer_state.boards.iter().map(nonce_json).collect::<Vec<_>>(),
                "levels": payer_state.levels.iter().map(nonce_json).collect::<Vec<_>>(),
            }},
            "state": {"hex": hex(&state_bytes), "values": {
                "n": index_state.n, "epoch": index_state.epoch, "id": index_state.id,
                "cranks": index_state.cranks.iter().map(nonce_json).collect::<Vec<_>>(),
                "baseLevel": index_state.base_level.to_string(),
                "baseCapLevel": index_state.base_cap_level.to_string(),
                "baseTime": index_state.base_time.to_string(),
                "maxAgeS": index_state.max_age_s,
                "constituents": index_state.c[..held].iter().map(|c| json!({
                    "mint": key(c.mint), "basePrice": c.base_price.to_string(),
                    "dwSell": c.dw_sell, "dwCap": c.dw_cap, "page": c.page, "slot": c.slot,
                })).collect::<Vec<_>>(),
            }},
            "levels": {"hex": hex(&levels_bytes), "values": {
                "page": 0, "indexId": id, "slot": slot_of(id), "level": level_json(&level),
            }},
        },
        "instructions": instructions,
    })
}

#[test]
fn client_fixtures_are_current() {
    let fixture = build();
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../clients/depthmark/fixtures/depthmark.json");
    if std::env::var("GENERATE_FIXTURES").is_ok() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
        std::fs::write(&path, text).unwrap();
        return;
    }
    let committed = std::fs::read_to_string(&path).expect("run with GENERATE_FIXTURES=1 first");
    // Compared as values: key order in the file is not part of the ABI.
    let committed: Value = serde_json::from_str(&committed).expect("the fixture is JSON");
    assert!(
        committed == fixture,
        "clients/depthmark/fixtures/depthmark.json is stale: rerun with GENERATE_FIXTURES=1"
    );
}

/// The scenario above is not a formality: a level really was published and
/// rolled, so the samples the client decodes hold every field in use.
#[test]
fn the_recorded_run_reaches_every_instruction() {
    let fixture = build();
    let names: Vec<&str> = fixture["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "initRegistry",
            "setRoles",
            "setPause",
            "initPayer",
            "createIndex",
            "setWeights",
            "initPageBoard",
            "initPageLevels",
            "initPageState",
            "setToken",
            "postPrices",
            "reseed",
            "updateLevel",
            "scheduleCrank",
            "cancelCrank",
            "roll",
            "retireIndex",
            "closeState",
            "closeIndex",
        ]
    );
    // One recorded instruction per opcode, 17 in all (InitPage three times).
    let mut opcodes: Vec<u8> = fixture["instructions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| u8::from_str_radix(&i["data"].as_str().unwrap()[..2], 16).unwrap())
        .collect();
    opcodes.sort();
    opcodes.dedup();
    assert_eq!(opcodes, (0u8..17).collect::<Vec<_>>());
    let level = &fixture["samples"]["levels"]["values"]["level"];
    assert!(level["seq"].as_str().unwrap().parse::<u64>().unwrap() >= 3);
    assert_ne!(level["level"], level["emaLevel"]);
    assert_ne!(level["level"], level["capLevel"]);
}
