//! Depthmark's test helpers on top of `rollup_kit_test::Env`: PDAs, one
//! method per instruction, and a few shortcuts that build a priced index.
//! A method appends the rollup accounts when the world was initialised
//! with a validator.
#![allow(dead_code, unused_imports)]

pub use depthmark::{
    board::{MAX_POSTS, PRICE_CAPS},
    level::{
        crank_seed, DEFAULT_MAX_AGE_S, EMA_SECONDS, MAX_MAX_AGE_S, MIN_MAX_AGE_S, ROLL_INTERVAL,
    },
    opcode::*,
    spec::{REBALANCE_INTERVAL, WEIGHTS_EMERGENCY},
    state::*,
    Error, ID,
};
pub use rollup_kit::{per::crank, Error as KitError};
pub use rollup_kit_test::*;

pub const LOCAL: [u8; 32] = [0; 32];
pub const VALIDATOR: [u8; 32] = [7; 32];
pub const DAY: i64 = 24 * 3_600;
/// Hydra's program in the rollup.
pub const HYDRA: Address = crank::HYDRA_EPHEMERAL_PROGRAM_ID;
/// One dollar, in the board's price unit (1e-12 dollars).
pub const USD: u64 = 1_000_000_000_000;

pub type Sent = Result<TransactionMetadata, String>;

pub fn pda(seeds: &[&[u8]]) -> Address {
    Address::find_program_address(seeds, &ID).0
}
pub fn registry() -> Address {
    pda(&[REGISTRY_SEED])
}
pub fn payer() -> Address {
    pda(&[PAYER_SEED])
}
pub fn spec(id: u32) -> Address {
    pda(&[INDEX_SEED, &id.to_le_bytes()])
}
/// The nonces the tests make the rollup-only accounts and cranks at: fixed,
/// so the client fixtures do not change from run to run. A client picks
/// each at random (`newNonce`). Never all zeros.
pub fn board_nonce(page: u8) -> Nonce {
    [0xB0, page, 0, 0, 0, 0, 0, 1]
}
pub fn levels_nonce(page: u16) -> Nonce {
    let p = page.to_le_bytes();
    [0x1E, p[0], p[1], 0, 0, 0, 0, 1]
}
pub fn state_nonce(id: u32) -> Nonce {
    let i = id.to_le_bytes();
    [0x57, i[0], i[1], i[2], i[3], 0, 0, 1]
}
/// The tests number their cranks; this is the nonce of crank number `n`.
pub fn crank_nonce(n: u32) -> Nonce {
    let b = n.to_le_bytes();
    [0xC4, b[0], b[1], b[2], b[3], 0, 0, 1]
}

pub fn board_at(page: u8, nonce: &Nonce) -> Address {
    pda(&[BOARD_SEED, &[page], nonce])
}
pub fn levels_at(page: u16, nonce: &Nonce) -> Address {
    pda(&[LEVELS_SEED, &page.to_le_bytes(), nonce])
}
pub fn state_at(id: u32, nonce: &Nonce) -> Address {
    pda(&[STATE_SEED, &id.to_le_bytes(), nonce])
}
/// Token board page `page` as the tests make it.
pub fn board(page: u8) -> Address {
    board_at(page, &board_nonce(page))
}
pub fn state(id: u32) -> Address {
    state_at(id, &state_nonce(id))
}
pub fn levels(page: u16) -> Address {
    levels_at(page, &levels_nonce(page))
}
/// The level page index `id` lives in.
pub fn level_page(id: u32) -> Address {
    levels(page_of(id) as u16)
}
/// A token mint for tests: `mint(1) < mint(2) < ...`, as `SetWeights` wants.
pub fn mint(i: u8) -> Address {
    Address::new_from_array([i; 32])
}

/// What `CreateIndex` takes.
#[derive(Clone, Debug)]
pub struct IndexParams {
    pub min_n: u8,
    pub top_n: u8,
    pub cap_bps: u16,
    pub impact_bps: u16,
    pub name: &'static str,
    pub rule: Vec<u8>,
}

impl Default for IndexParams {
    fn default() -> Self {
        Self {
            min_n: 5,
            top_n: 20,
            cap_bps: 2_500,
            impact_bps: 200,
            name: "AI agents",
            rule: br#"{"v":1,"universe":{"categories":["artificial-intelligence"]},"filter":{"sellable_min":5000,"pool_age_h_min":72},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}"#.to_vec(),
        }
    }
}

/// One price post: `(slot, price, conf_bps, publish_time)`.
pub type Post = (u8, u64, u16, i64);
/// One weight: `(mint, sellable bps, cap bps)`.
pub type Weight = (Address, u16, u16);

pub struct World {
    pub env: Env,
    pub reporter: Keypair,
    pub guardian: Keypair,
    pub creator: Keypair,
    pub validator: [u8; 32],
}

impl World {
    /// The program loaded, nothing initialised. The admin is `env.payer`,
    /// the program's upgrade authority.
    pub fn new() -> Self {
        let mut env = Env::new(ID, program_so!("depthmark"));
        let admin = env.payer.pubkey();
        env.set_upgrade_authority(Some(admin));
        let reporter = env.funded(Keypair::new_from_array([3; 32]));
        let guardian = env.funded(Keypair::new_from_array([4; 32]));
        let creator = env.funded(Keypair::new_from_array([5; 32]));
        Self {
            env,
            reporter,
            guardian,
            creator,
            validator: LOCAL,
        }
    }

    /// Initialised in local mode, with a payer.
    pub fn local() -> Self {
        let mut world = Self::new();
        world.init_registry(LOCAL).expect("InitRegistry");
        world.init_payer(0).expect("InitPayer");
        world
    }

    pub fn rollup(&self) -> bool {
        self.validator != LOCAL
    }
    pub fn admin(&self) -> Address {
        self.env.payer.pubkey()
    }
    pub fn admin_key(&self) -> Keypair {
        self.env.payer.insecure_clone()
    }
    pub fn reporter_key(&self) -> Keypair {
        self.reporter.insecure_clone()
    }
    pub fn now(&self) -> i64 {
        self.env.now
    }
    /// Moves the clock forward.
    pub fn tick(&mut self, seconds: i64) {
        self.env.set_time(self.env.now + seconds);
    }

    // ---- registry ----

    pub fn init_registry(&mut self, validator: [u8; 32]) -> Sent {
        self.validator = validator;
        let mut data = vec![INIT_REGISTRY];
        data.extend_from_slice(&validator);
        data.extend_from_slice(self.guardian.pubkey().as_ref());
        data.extend_from_slice(self.reporter.pubkey().as_ref());
        data.extend_from_slice(&[0; 32]);
        data.push(3);
        self.env
            .send_payer(self.env.ix(data, self.init_registry_accounts()))
    }

    /// `InitRegistry`'s accounts, signed by the admin.
    pub fn init_registry_accounts(&self) -> Vec<AccountMeta> {
        vec![
            ws(self.admin()),
            w(registry()),
            r(SYSTEM),
            r(self.env.program_data()),
        ]
    }

    pub fn set_roles_as(
        &mut self,
        signer: &Keypair,
        new_admin: Address,
        guardian: Address,
        reporters: [Address; 2],
        max_per_creator: u8,
    ) -> Sent {
        let mut data = vec![SET_ROLES];
        for key in [new_admin, guardian, reporters[0], reporters[1]] {
            data.extend_from_slice(key.as_ref());
        }
        data.push(max_per_creator);
        let accounts = vec![rs(signer.pubkey()), w(registry())];
        self.env.send(self.env.ix(data, accounts), &[signer])
    }

    pub fn set_pause_as(&mut self, signer: &Keypair, flags: u8) -> Sent {
        let accounts = vec![rs(signer.pubkey()), w(registry())];
        self.env
            .send(self.env.ix(vec![SET_PAUSE, flags], accounts), &[signer])
    }

    pub fn init_payer_as(&mut self, admin: &Keypair, lamports: u64) -> Sent {
        let mut data = vec![INIT_PAYER];
        data.extend_from_slice(&lamports.to_le_bytes());
        let mut accounts = vec![ws(admin.pubkey()), r(registry()), w(payer()), r(SYSTEM)];
        if self.rollup() {
            accounts.extend(self.env.delegation_tail(&payer()));
        }
        self.env.send(self.env.ix(data, accounts), &[admin])
    }

    pub fn init_payer(&mut self, lamports: u64) -> Sent {
        let admin = self.admin_key();
        self.init_payer_as(&admin, lamports)
    }

    // ---- specs ----

    pub fn create_index_ix(
        &self,
        payer: &Address,
        creator: &Address,
        id: u32,
        p: &IndexParams,
    ) -> Instruction {
        let mut data = vec![CREATE_INDEX, p.min_n, p.top_n];
        data.extend_from_slice(&p.cap_bps.to_le_bytes());
        data.extend_from_slice(&p.impact_bps.to_le_bytes());
        let mut name = [0u8; 32];
        name[..p.name.len()].copy_from_slice(p.name.as_bytes());
        data.extend_from_slice(&name);
        data.extend_from_slice(&(p.rule.len() as u16).to_le_bytes());
        data.extend_from_slice(&p.rule);
        let accounts = vec![
            ws(*payer),
            rs(*creator),
            w(registry()),
            w(spec(id)),
            r(SYSTEM),
        ];
        self.env.ix(data, accounts)
    }

    /// The id the next `CreateIndex` gets.
    pub fn next_id(&self) -> u32 {
        self.env.get::<Registry>(&registry()).index_count + 1
    }

    /// `CreateIndex` paid by the admin (the relay) and signed by `creator`.
    pub fn create_index_as(&mut self, creator: &Keypair, p: &IndexParams) -> Sent {
        let admin = self.admin_key();
        let ix = self.create_index_ix(&admin.pubkey(), &creator.pubkey(), self.next_id(), p);
        self.env.send(ix, &[&admin, creator])
    }

    /// Creates an index with `p` and returns its id.
    pub fn create_index(&mut self, p: &IndexParams) -> u32 {
        let id = self.next_id();
        let creator = self.creator.insecure_clone();
        self.create_index_as(&creator, p).expect("CreateIndex");
        id
    }

    pub fn set_weights_ix(
        &self,
        reporter: &Address,
        id: u32,
        epoch: u32,
        flags: u8,
        weights: &[Weight],
    ) -> Instruction {
        let mut data = vec![SET_WEIGHTS];
        data.extend_from_slice(&epoch.to_le_bytes());
        data.push(flags);
        data.push(weights.len() as u8);
        for (mint, sell, cap) in weights {
            data.extend_from_slice(mint.as_ref());
            data.extend_from_slice(&sell.to_le_bytes());
            data.extend_from_slice(&cap.to_le_bytes());
        }
        let accounts = vec![rs(*reporter), r(registry()), w(spec(id))];
        self.env.ix(data, accounts)
    }

    pub fn set_weights_as(
        &mut self,
        reporter: &Keypair,
        id: u32,
        epoch: u32,
        flags: u8,
        weights: &[Weight],
    ) -> Sent {
        let ix = self.set_weights_ix(&reporter.pubkey(), id, epoch, flags, weights);
        self.env.send(ix, &[reporter])
    }

    pub fn set_weights(&mut self, id: u32, epoch: u32, flags: u8, weights: &[Weight]) -> Sent {
        let reporter = self.reporter_key();
        self.set_weights_as(&reporter, id, epoch, flags, weights)
    }

    pub fn retire_as(&mut self, signer: &Keypair, id: u32) -> Sent {
        let accounts = vec![rs(signer.pubkey()), r(registry()), w(spec(id))];
        self.env
            .send(self.env.ix(vec![RETIRE_INDEX], accounts), &[signer])
    }

    pub fn close_index_as(&mut self, signer: &Keypair, id: u32, rent_to: Address) -> Sent {
        let accounts = vec![rs(signer.pubkey()), r(registry()), w(spec(id)), w(rent_to)];
        self.env
            .send(self.env.ix(vec![CLOSE_INDEX], accounts), &[signer])
    }

    // ---- rollup-only accounts ----

    /// `InitPage` at the nonce the tests use for `(kind, index)`.
    pub fn init_page_as(
        &mut self,
        reporter: &Keypair,
        kind: u8,
        index: u32,
        target: Address,
    ) -> Sent {
        let nonce = match kind {
            page_kind::TOKEN_BOARD => board_nonce(index as u8),
            page_kind::LEVEL_BOARD => levels_nonce(index as u16),
            _ => state_nonce(index),
        };
        self.init_page_with(reporter, kind, index, nonce, target)
    }

    /// `InitPage` at `nonce`. A state also takes its index's level page.
    pub fn init_page_with(
        &mut self,
        reporter: &Keypair,
        kind: u8,
        index: u32,
        nonce: Nonce,
        target: Address,
    ) -> Sent {
        self.make_page(reporter, kind, index, nonce, target, None)
    }

    pub fn make_page(
        &mut self,
        reporter: &Keypair,
        kind: u8,
        index: u32,
        nonce: Nonce,
        target: Address,
        previous: Option<Address>,
    ) -> Sent {
        // The mock Magic program hands over an account the test staged.
        if self.rollup() && !self.env.exists(&target) {
            let len = match kind {
                page_kind::TOKEN_BOARD => size_of::<TokenBoard>(),
                page_kind::LEVEL_BOARD => size_of::<LevelBoard>(),
                _ => size_of::<IndexState>(),
            };
            self.env.stage_ephemeral(target, len);
        }
        let mut data = vec![INIT_PAGE, kind];
        data.extend_from_slice(&index.to_le_bytes());
        data.extend_from_slice(&nonce);
        let mut accounts = vec![
            ws(reporter.pubkey()),
            r(registry()),
            w(payer()),
            w(target),
            r(SYSTEM),
            w(MAGIC_VAULT),
            r(MAGIC_PROGRAM),
        ];
        if kind == page_kind::INDEX_STATE {
            accounts.push(w(level_page(index)));
        }
        if let Some(old) = previous {
            accounts.push(r(old));
        }
        self.env.send(self.env.ix(data, accounts), &[reporter])
    }

    pub fn init_board(&mut self, page: u8) -> Sent {
        let reporter = self.reporter_key();
        self.init_page_as(&reporter, page_kind::TOKEN_BOARD, page.into(), board(page))
    }
    pub fn init_levels(&mut self, page: u16) -> Sent {
        let reporter = self.reporter_key();
        self.init_page_as(&reporter, page_kind::LEVEL_BOARD, page.into(), levels(page))
    }
    pub fn init_state(&mut self, id: u32) -> Sent {
        let reporter = self.reporter_key();
        self.init_page_as(&reporter, page_kind::INDEX_STATE, id, state(id))
    }

    pub fn set_token_as(&mut self, reporter: &Keypair, page: u8, slot: u8, mint: Address) -> Sent {
        let mut data = vec![SET_TOKEN, slot];
        data.extend_from_slice(mint.as_ref());
        let accounts = vec![
            rs(reporter.pubkey()),
            r(registry()),
            r(payer()),
            w(board(page)),
        ];
        self.env.send(self.env.ix(data, accounts), &[reporter])
    }

    pub fn set_token(&mut self, page: u8, slot: u8, mint: Address) -> Sent {
        let reporter = self.reporter_key();
        self.set_token_as(&reporter, page, slot, mint)
    }

    /// Retires a slot: it keeps its last price and takes no more posts.
    pub fn retire_token(&mut self, page: u8, slot: u8) -> Sent {
        self.set_token(page, slot, SYSTEM)
    }

    pub fn post_ix(&self, reporter: &Address, page: u8, posts: &[Post]) -> Instruction {
        let mut data = vec![POST_PRICES, posts.len() as u8];
        for (slot, price, conf_bps, publish_time) in posts {
            data.push(*slot);
            data.extend_from_slice(&price.to_le_bytes());
            data.extend_from_slice(&conf_bps.to_le_bytes());
            data.extend_from_slice(&publish_time.to_le_bytes());
        }
        let accounts = vec![rs(*reporter), r(registry()), r(payer()), w(board(page))];
        self.env.ix(data, accounts)
    }

    pub fn post_as(&mut self, reporter: &Keypair, page: u8, posts: &[Post]) -> Sent {
        let ix = self.post_ix(&reporter.pubkey(), page, posts);
        self.env.send(ix, &[reporter])
    }

    pub fn post(&mut self, page: u8, posts: &[Post]) -> Sent {
        let reporter = self.reporter_key();
        self.post_as(&reporter, page, posts)
    }

    /// Posts `(slot, price)` pairs at the current time with no confidence
    /// interval. Every post must land.
    pub fn price(&mut self, page: u8, prices: &[(u8, u64)]) {
        let now = self.now();
        let posts: Vec<Post> = prices.iter().map(|&(s, p)| (s, p, 0, now)).collect();
        self.post(page, &posts).expect("PostPrices");
        for (slot, price) in prices {
            let token = self.token(page, *slot);
            assert_eq!(
                (token.price, token.flags),
                (*price, 0),
                "post to slot {slot} was refused"
            );
        }
    }

    fn pages(pages: &[u8]) -> impl Iterator<Item = AccountMeta> + '_ {
        pages.iter().map(|page| r(board(*page)))
    }
    fn pages_mut(pages: &[u8]) -> impl Iterator<Item = AccountMeta> + '_ {
        pages.iter().map(|page| w(board(*page)))
    }

    pub fn reseed_ix(
        &self,
        reporter: &Address,
        id: u32,
        resume: (u64, u64),
        max_age_s: u16,
        refs: &[(u8, u8)],
        pages: &[u8],
    ) -> Instruction {
        let mut data = vec![RESEED];
        data.extend_from_slice(&resume.0.to_le_bytes());
        data.extend_from_slice(&resume.1.to_le_bytes());
        data.extend_from_slice(&max_age_s.to_le_bytes());
        data.push(refs.len() as u8);
        for (page, slot) in refs {
            data.extend_from_slice(&[*page, *slot]);
        }
        let mut accounts = vec![
            rs(*reporter),
            r(registry()),
            r(spec(id)),
            w(state(id)),
            w(level_page(id)),
            r(payer()),
        ];
        accounts.extend(Self::pages_mut(pages));
        self.env.ix(data, accounts)
    }

    pub fn reseed_as(
        &mut self,
        reporter: &Keypair,
        id: u32,
        resume: (u64, u64),
        max_age_s: u16,
        refs: &[(u8, u8)],
        pages: &[u8],
    ) -> Sent {
        let ix = self.reseed_ix(&reporter.pubkey(), id, resume, max_age_s, refs, pages);
        self.env.send(ix, &[reporter])
    }

    /// `Reseed` with no resume level and the default price age.
    pub fn reseed(&mut self, id: u32, refs: &[(u8, u8)], pages: &[u8]) -> Sent {
        let reporter = self.reporter_key();
        self.reseed_as(&reporter, id, (0, 0), 0, refs, pages)
    }

    pub fn update_level_ix(&self, id: u32, pages: &[u8]) -> Instruction {
        let mut accounts = vec![r(spec(id)), r(state(id)), w(level_page(id)), r(payer())];
        accounts.extend(Self::pages(pages));
        self.env.ix(vec![UPDATE_LEVEL], accounts)
    }

    pub fn update_level(&mut self, id: u32, pages: &[u8]) -> Sent {
        self.env.send_payer(self.update_level_ix(id, pages))
    }

    pub fn roll_ix(&self, id: u32, pages: &[u8]) -> Instruction {
        let mut accounts = vec![r(spec(id)), w(state(id)), w(level_page(id)), r(payer())];
        accounts.extend(Self::pages(pages));
        self.env.ix(vec![ROLL], accounts)
    }

    pub fn roll(&mut self, id: u32, pages: &[u8]) -> Sent {
        self.env.send_payer(self.roll_ix(id, pages))
    }

    /// The crank `ScheduleCrank` creates for `(kind, id)` at the tests'
    /// crank number `nonce`.
    pub fn crank_address(kind: u8, id: u32, nonce: u32) -> Address {
        crank::crank_address(&payer(), &crank_seed(kind, id, &crank_nonce(nonce)))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn schedule_crank_ix(
        &self,
        reporter: &Address,
        id: u32,
        kind: u8,
        interval_slots: u64,
        remaining: u64,
        nonce: u32,
        pages: &[u8],
    ) -> Instruction {
        let mut data = vec![SCHEDULE_CRANK, kind];
        data.extend_from_slice(&interval_slots.to_le_bytes());
        data.extend_from_slice(&remaining.to_le_bytes());
        data.extend_from_slice(&crank_nonce(nonce));
        let mut accounts = vec![
            rs(*reporter),
            r(registry()),
            r(spec(id)),
            w(state(id)),
            r(level_page(id)),
            w(payer()),
            w(Self::crank_address(kind, id, nonce)),
            w(MAGIC_VAULT),
            r(MAGIC_PROGRAM),
            r(HYDRA),
        ];
        accounts.extend(Self::pages(pages));
        self.env.ix(data, accounts)
    }

    pub fn schedule_crank(
        &mut self,
        id: u32,
        kind: u8,
        interval_slots: u64,
        remaining: u64,
        nonce: u32,
        pages: &[u8],
    ) -> Sent {
        let reporter = self.reporter_key();
        let ix = self.schedule_crank_ix(
            &reporter.pubkey(),
            id,
            kind,
            interval_slots,
            remaining,
            nonce,
            pages,
        );
        self.env.send(ix, &[&reporter])
    }

    pub fn cancel_crank_ix(&self, reporter: &Address, crank: Address) -> Instruction {
        let accounts = vec![
            rs(*reporter),
            r(registry()),
            w(payer()),
            w(crank),
            w(MAGIC_VAULT),
            r(MAGIC_PROGRAM),
            r(HYDRA),
        ];
        self.env.ix(vec![CANCEL_CRANK], accounts)
    }

    pub fn cancel_crank(&mut self, kind: u8, id: u32, nonce: u32) -> Sent {
        let reporter = self.reporter_key();
        let ix = self.cancel_crank_ix(&reporter.pubkey(), Self::crank_address(kind, id, nonce));
        self.env.send(ix, &[&reporter])
    }

    pub fn close_state_as(&mut self, reporter: &Keypair, id: u32, pages: &[u8]) -> Sent {
        let mut accounts = vec![
            ws(reporter.pubkey()),
            r(registry()),
            r(spec(id)),
            w(state(id)),
            w(level_page(id)),
            w(payer()),
            w(MAGIC_VAULT),
            r(MAGIC_PROGRAM),
        ];
        accounts.extend(Self::pages_mut(pages));
        self.env
            .send(self.env.ix(vec![CLOSE_STATE], accounts), &[reporter])
    }

    // ---- reads ----

    pub fn registry(&self) -> Registry {
        self.env.get(&registry())
    }
    pub fn spec(&self, id: u32) -> IndexSpec {
        self.env.get(&spec(id))
    }
    pub fn state(&self, id: u32) -> IndexState {
        self.env.get(&state(id))
    }
    pub fn token(&self, page: u8, slot: u8) -> TokenSlot {
        self.env.get::<TokenBoard>(&board(page)).slots[usize::from(slot)]
    }
    pub fn level(&self, id: u32) -> LevelSlot {
        self.env.get::<LevelBoard>(&level_page(id)).slots[slot_of(id)]
    }
    /// The payer: the nonces of the pages it sponsored.
    pub fn payer(&self) -> Payer {
        self.env.get(&payer())
    }
    /// The constituents of a spec that are in use.
    pub fn constituents(&self, id: u32) -> Vec<Constituent> {
        let spec = self.spec(id);
        spec.constituents[..usize::from(spec.n)].to_vec()
    }
    /// Both weight columns of a state, as sums.
    pub fn weight_sums(&self, id: u32) -> (u64, u64) {
        let state = self.state(id);
        let used = &state.c[..usize::from(state.n)];
        (
            used.iter().map(|c| u64::from(c.dw_sell)).sum(),
            used.iter().map(|c| u64::from(c.dw_cap)).sum(),
        )
    }

    // ---- shortcuts ----

    /// Token board page 0 with `mint(i + 1)` in slot `i`, each priced.
    pub fn tokens(&mut self, prices: &[u64]) {
        if !self.env.exists(&board(0)) {
            self.init_board(0).expect("InitPage board");
        }
        for (i, price) in prices.iter().enumerate() {
            let slot = i as u8;
            if self.token(0, slot).mint == [0; 32] {
                self.set_token(0, slot, mint(slot + 1)).expect("SetToken");
            }
            self.price(0, &[(slot, *price)]);
        }
    }

    /// An active index over slots `0..weights.len()` of page 0, seeded at
    /// 1,000: `weights[i]` is `(sellable bps, cap bps)` of `mint(i + 1)`.
    /// The tokens must be priced already.
    pub fn index(&mut self, weights: &[(u16, u16)]) -> u32 {
        let id = self.create_index(&IndexParams::default());
        let set: Vec<Weight> = weights
            .iter()
            .enumerate()
            .map(|(i, (sell, cap))| (mint(i as u8 + 1), *sell, *cap))
            .collect();
        self.set_weights(id, 1, 0, &set).expect("SetWeights");
        if !self.env.exists(&level_page(id)) {
            self.init_levels(page_of(id) as u16)
                .expect("InitPage levels");
        }
        self.init_state(id).expect("InitPage state");
        let refs: Vec<(u8, u8)> = (0..weights.len() as u8).map(|slot| (0, slot)).collect();
        self.reseed(id, &refs, &[0]).expect("Reseed");
        id
    }

    /// Five tokens at $1, $2, $3, $4 and $5 and an index over them with
    /// weights 25/25/20/20/10 (sellable) and 40/30/15/10/5 (cap).
    pub fn five() -> (Self, u32) {
        let mut world = Self::local();
        world.tokens(&[USD, 2 * USD, 3 * USD, 4 * USD, 5 * USD]);
        let id = world.index(&FIVE);
        (world, id)
    }
}

pub const FIVE: [(u16, u16); 5] = [
    (2_500, 4_000),
    (2_500, 3_000),
    (2_000, 1_500),
    (2_000, 1_000),
    (1_000, 500),
];
