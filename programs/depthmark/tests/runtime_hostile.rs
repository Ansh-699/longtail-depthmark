#![cfg(feature = "runtime-tests")]
//! Seeded hostile sequences around two live indices that share a board: an
//! outsider sends what anyone may send (`UpdateLevel`, `Roll`) with
//! whatever board pages it likes, at whatever moment, and tries what only
//! a reporter may do; the reporter tries what the program's bounds forbid.
//! Between them prices move by up to 1.3 times the cap and time jumps.
//! After every step:
//!
//! * an instruction is accepted exactly when its rules say so, and a
//!   refused one changed no account of the program;
//! * an outsider's `UpdateLevel` published exactly what one over the
//!   index's own page publishes at the same moment;
//! * an accepted `Roll` did not move either level, to the atom;
//! * both weight columns of each state still sum to exactly 1e9, and every
//!   board slot counts exactly the states that hold it.

mod common;
use common::*;

const STEPS: usize = 400;
const TOKENS: u8 = 5;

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

/// Page lists an outsider may pass: the index's own page 0, the unrelated
/// page 1, in any order, missing or twice.
const PAGE_LISTS: [&[u8]; 8] = [
    &[0],
    &[0, 1],
    &[1, 0],
    &[1],
    &[],
    &[0, 0],
    &[0, 1, 0],
    &[1, 1, 0],
];

fn valid(pages: &[u8]) -> bool {
    pages.contains(&0) && (1..pages.len()).all(|i| !pages[..i].contains(&pages[i]))
}

#[derive(Default, Debug)]
struct Counts {
    updates: usize,
    halted: usize,
    rolls: usize,
    refused: usize,
}

struct Hostile {
    world: World,
    rng: Rng,
    ids: [u32; 2],
    outsider: Keypair,
    first: [u64; TOKENS as usize],
    counts: Counts,
}

impl Hostile {
    fn new(seed: u64) -> Self {
        let mut world = World::local();
        let first = [USD, 2 * USD, 3 * USD, 4 * USD, 5 * USD];
        world.tokens(&first);
        let a = world.index(&FIVE);
        let mut reversed = FIVE;
        reversed.reverse();
        let b = world.index(&reversed);
        // A page no index draws on, with a token of its own.
        world.init_board(1).expect("InitPage board 1");
        world.set_token(1, 0, mint(9)).expect("SetToken");
        world.price(1, &[(0, 7 * USD)]);
        let outsider = world.env.funded(Keypair::new_from_array([66; 32]));
        Self {
            world,
            rng: Rng(seed),
            ids: [a, b],
            outsider,
            first,
            counts: Counts::default(),
        }
    }

    /// Every account of the program the walk touches.
    fn accounts(&self) -> Vec<Address> {
        let mut all = vec![
            registry(),
            payer(),
            board(0),
            board(1),
            level_page(self.ids[0]),
        ];
        for id in self.ids {
            all.extend([spec(id), state(id)]);
        }
        all
    }

    fn snapshot(&self) -> Vec<Vec<u8>> {
        self.accounts()
            .iter()
            .map(|a| self.world.env.data(a))
            .collect()
    }

    /// `result` must be a refusal that left every account as it was.
    fn refused(&mut self, what: &str, before: &[Vec<u8>], result: Sent) {
        assert!(result.is_err(), "{what} was accepted");
        assert_eq!(
            before,
            self.snapshot(),
            "{what}: a refused instruction changed an account"
        );
        self.counts.refused += 1;
    }

    /// Prices move: some by more than the cap allows, which the board flags.
    fn post(&mut self) {
        self.world.tick(1 + self.rng.below(40) as i64);
        let now = self.world.now();
        let mut posts: Vec<Post> = vec![];
        for slot in 0..TOKENS {
            if self.rng.below(4) == 0 {
                continue;
            }
            let last = self.world.token(0, slot);
            let cap = PRICE_CAPS
                .move_base_bps
                .saturating_add((now - last.publish_time) as u64 * PRICE_CAPS.move_bps_per_second)
                .min(PRICE_CAPS.move_max_bps);
            let moved = last.price / 10_000 * self.rng.below(cap * 13 / 10 + 1);
            let price = if self.rng.below(2) == 0 {
                last.price + moved
            } else {
                last.price - moved
            };
            let first = self.first[usize::from(slot)];
            posts.push((
                slot,
                price.clamp(first / 3, first * 3),
                self.rng.below(150) as u16,
                now,
            ));
        }
        if !posts.is_empty() {
            self.world
                .post(0, &posts)
                .expect("PostPrices lands, refused posts flagged");
        }
    }

    /// Every token posted again at its price, a second on: all fresh.
    fn refresh(&mut self) {
        self.world.tick(1);
        let prices: Vec<(u8, u64)> = (0..TOKENS)
            .map(|s| (s, self.world.token(0, s).price))
            .collect();
        self.world.price(0, &prices);
    }

    fn fresh(&self, id: u32) -> bool {
        let state = self.world.state(id);
        let now = self.world.now();
        state.c[..usize::from(state.n)].iter().all(|c| {
            let token = self.world.token(c.page, c.slot);
            token.flags & TOKEN_RETIRED == 0
                && now - token.publish_time <= i64::from(state.max_age_s)
        })
    }

    fn outsider_update(&mut self) {
        let id = self.ids[self.rng.below(2) as usize];
        let pages = PAGE_LISTS[self.rng.below(PAGE_LISTS.len() as u64) as usize];
        let before = self.snapshot();
        let ix = self.world.update_level_ix(id, pages);
        let outsider = self.outsider.insecure_clone();
        let result = self.world.env.send(ix, &[&outsider]);
        if !valid(pages) {
            return self.refused(&format!("UpdateLevel over {pages:?}"), &before, result);
        }
        result.unwrap_or_else(|e| panic!("UpdateLevel over {pages:?}: {e}"));
        let theirs = self.world.level(id);
        // The same moment, over the index's own page.
        self.world.update_level(id, &[0]).expect("UpdateLevel");
        let ours = self.world.level(id);
        if theirs.flags & FLAG_HALTED != 0 {
            self.counts.halted += 1;
            assert_eq!(
                ours, theirs,
                "halted: only the status fields, and the same ones"
            );
        } else {
            assert_eq!(
                ours,
                LevelSlot {
                    seq: theirs.seq + 1,
                    ..theirs
                },
                "pages {pages:?}"
            );
        }
        self.counts.updates += 1;
    }

    fn outsider_roll(&mut self) {
        let id = self.ids[self.rng.below(2) as usize];
        let pages = PAGE_LISTS[self.rng.below(PAGE_LISTS.len() as u64) as usize];
        // What the index is worth just before, published over its own page.
        self.world.update_level(id, &[0]).expect("UpdateLevel");
        let before_level = self.world.level(id);
        let state = self.world.state(id);
        let due = self.world.now() - state.base_time >= ROLL_INTERVAL;
        let fresh = self.fresh(id);
        let before = self.snapshot();
        let ix = self.world.roll_ix(id, pages);
        let outsider = self.outsider.insecure_clone();
        let result = self.world.env.send(ix, &[&outsider]);
        if !(valid(pages) && due && fresh) {
            let what = format!("Roll over {pages:?} (due {due}, fresh {fresh})");
            return self.refused(&what, &before, result);
        }
        result.unwrap_or_else(|e| panic!("Roll over {pages:?}: {e}"));
        let after = self.world.level(id);
        assert_eq!(
            (after.level, after.cap_level, after.flags),
            (before_level.level, before_level.cap_level, 0),
            "a roll moved the level of index {id}"
        );
        assert_eq!(self.world.state(id).base_time, self.world.now());
        self.counts.rolls += 1;
    }

    /// The outsider tries what only a reporter, an admin or a creator may do.
    fn outsider_privileged(&mut self) {
        let outsider = self.outsider.insecure_clone();
        let id = self.ids[self.rng.below(2) as usize];
        let before = self.snapshot();
        let slot = self.rng.below(u64::from(TOKENS)) as u8;
        let epoch = self.world.spec(id).epoch;
        let weights: Vec<Weight> = FIVE
            .iter()
            .enumerate()
            .map(|(i, (s, c))| (mint(i as u8 + 1), *s, *c))
            .collect();
        let (what, result) = match self.rng.below(7) {
            0 => (
                "SetToken",
                self.world.set_token_as(&outsider, 0, slot, mint(200)),
            ),
            1 => (
                "SetToken retire",
                self.world
                    .set_token_as(&outsider, 0, slot, Address::new_from_array([0; 32])),
            ),
            2 => {
                let now = self.world.now() + 1;
                (
                    "PostPrices",
                    self.world.post_as(&outsider, 0, &[(slot, USD, 0, now)]),
                )
            }
            3 => (
                "Reseed",
                self.world.reseed_as(
                    &outsider,
                    id,
                    (0, 0),
                    0,
                    &[(0, 0), (0, 1), (0, 2), (0, 3), (0, 4)],
                    &[0],
                ),
            ),
            4 => ("CloseState", self.world.close_state_as(&outsider, id, &[0])),
            5 => (
                "SetWeights",
                self.world
                    .set_weights_as(&outsider, id, epoch + 1, WEIGHTS_EMERGENCY, &weights),
            ),
            _ => ("RetireIndex", self.world.retire_as(&outsider, id)),
        };
        self.refused(&format!("{what} by an outsider"), &before, result);
    }

    /// The reporter tries what the program's bounds forbid.
    fn reporter_out_of_bounds(&mut self) {
        let reporter = self.world.reporter_key();
        let id = self.ids[self.rng.below(2) as usize];
        let before = self.snapshot();
        let slot = self.rng.below(u64::from(TOKENS)) as u8;
        let refs = [(0, 0), (0, 1), (0, 2), (0, 3), (0, 4)];
        // After six days scheduled weights are the reporter's right.
        let inside = self.world.now() - self.world.spec(id).rebalanced_at < REBALANCE_INTERVAL;
        let (what, result) = match self.rng.below(4 + u64::from(inside)) {
            // A held slot handed to another token.
            0 => (
                "SetToken on a held slot",
                self.world.set_token(0, slot, mint(200)),
            ),
            // A live index restated at a level of the reporter's choosing.
            1 => (
                "Reseed with a resume level",
                self.world.reseed_as(
                    &reporter,
                    id,
                    (7 * BASE_LEVEL, 7 * BASE_LEVEL),
                    0,
                    &refs,
                    &[0],
                ),
            ),
            // The same weights loaded again: a rebalance nobody announced.
            2 => (
                "Reseed at the same epoch",
                self.world.reseed_as(&reporter, id, (0, 0), 0, &refs, &[0]),
            ),
            // Closing the state of an index that is still active.
            3 => (
                "CloseState of an active index",
                self.world.close_state_as(&reporter, id, &[0]),
            ),
            // Scheduled weights inside six days.
            _ => {
                let epoch = self.world.spec(id).epoch;
                let weights: Vec<Weight> = FIVE
                    .iter()
                    .enumerate()
                    .map(|(i, (s, c))| (mint(i as u8 + 1), *s, *c))
                    .collect();
                (
                    "SetWeights inside six days",
                    self.world.set_weights(id, epoch + 1, 0, &weights),
                )
            }
        };
        self.refused(what, &before, result);
    }

    fn check(&self) {
        for id in self.ids {
            assert_eq!(
                self.world.weight_sums(id),
                (1_000_000_000, 1_000_000_000),
                "index {id}"
            );
        }
        for slot in 0..TOKENS {
            let holders = self
                .ids
                .iter()
                .filter(|id| {
                    let state = self.world.state(**id);
                    state.c[..usize::from(state.n)]
                        .iter()
                        .any(|c| (c.page, c.slot) == (0, slot))
                })
                .count();
            assert_eq!(
                usize::from(self.world.token(0, slot).refs),
                holders,
                "slot {slot}"
            );
        }
        assert_eq!(self.world.token(1, 0).refs, 0);
    }

    fn step(&mut self) {
        match self.rng.below(16) {
            0..=4 => self.post(),
            5 => self.world.tick(31 + self.rng.below(4_000) as i64),
            6 => {
                // A day goes by, then prices come back: a roll is due.
                self.world.tick(DAY);
                self.refresh();
            }
            7 => self.refresh(),
            8..=10 => self.outsider_update(),
            11 | 12 => self.outsider_roll(),
            13 | 14 => self.outsider_privileged(),
            _ => self.reporter_out_of_bounds(),
        }
        self.check();
    }
}

#[test]
fn hostile_sequences_leave_the_levels_and_the_slots_right() {
    for seed in [3, 1_234_567, 0xDEAD_BEEF, 42] {
        let mut walk = Hostile::new(seed);
        walk.check();
        for _ in 0..STEPS {
            walk.step();
        }
        let c = &walk.counts;
        println!("seed {seed}: {c:?}");
        // The walk reached every kind of outcome.
        assert!(
            c.updates > 20 && c.halted > 0 && c.rolls > 0 && c.refused > 50,
            "seed {seed}: {c:?}"
        );
    }
}
