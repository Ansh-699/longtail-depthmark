#![cfg(feature = "runtime-tests")]
//! Seeded random walk over price posts, level updates, rolls, rebalances
//! and tokens dying and being replaced, on two indices that share a board.
//! Depthmark holds no money; what it must never get wrong is the level.
//! After every step:
//!
//! * **Exact weights.** Both weight columns of every state sum to exactly
//!   1e9, and the spec's to exactly 10,000 with no sellable weight above
//!   the cap. The weights the walk sets come from `indexmath::cap_weights`,
//!   so this also shows the program accepts whatever that routine returns.
//! * **Continuity.** The level right after a roll or a reseed equals, to
//!   the atom, what the old weights were worth at that moment.
//! * **The level is the portfolio.** A model that only knows the weights
//!   set and the prices posted holds a buy-and-hold portfolio in floating
//!   point; the published level stays within rounding of its value through
//!   any number of rolls and rebalances.
//! * **Every published slot** equals a reference computed here from the
//!   accounts: level, twin, average, confidence, stale share, flags. A
//!   halted update changes nothing but the status fields.
//! * **Slots.** A board slot counts exactly the states that hold it, and a
//!   held slot cannot be given to another token.

mod common;
use common::*;
use indexmath::weights::cap_weights;

const STEPS: usize = 350;
const TOKENS: usize = 10;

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

/// One board slot as the model knows it.
#[derive(Clone)]
struct Token {
    page: u8,
    slot: u8,
    /// `mint(mint)` is in the slot.
    mint: u8,
    /// The last price the board accepted, and the first one.
    price: u64,
    first: u64,
    alive: bool,
}

/// A buy-and-hold portfolio: units of each token held.
#[derive(Clone, Default)]
struct Portfolio(Vec<(usize, f64)>);

impl Portfolio {
    fn value(&self, tokens: &[Token]) -> f64 {
        self.0
            .iter()
            .map(|(token, units)| units * tokens[*token].price as f64)
            .sum()
    }
    /// `value` spread over `weights` (bps) at the current prices.
    fn buy(value: f64, weights: &[(usize, u16)], tokens: &[Token]) -> Self {
        Self(
            weights
                .iter()
                .map(|(token, bps)| {
                    (
                        *token,
                        value * f64::from(*bps) / 10_000.0 / tokens[*token].price as f64,
                    )
                })
                .collect(),
        )
    }
}

struct Index {
    id: u32,
    members: Vec<usize>,
    sell: Portfolio,
    cap: Portfolio,
    /// Rolls and reseeds so far: each may round once.
    rebases: u32,
}

#[derive(Default, Debug)]
struct Counts {
    accepted: usize,
    refused: usize,
    updates: usize,
    halted: usize,
    rolls: usize,
    rolls_refused: usize,
    rebalances: usize,
    kills: usize,
    replaced: usize,
    held: usize,
    /// The largest gap seen between a published level and the model's
    /// portfolio, as a fraction.
    worst: f64,
}

struct Walk {
    world: World,
    rng: Rng,
    tokens: Vec<Token>,
    indices: Vec<Index>,
    next_mint: u8,
    counts: Counts,
}

/// What the constituents of `state` add up to at the board's prices.
struct Sums {
    sell: u128,
    cap: u128,
    conf: u128,
    stale: u64,
    live: u8,
    oldest: i64,
}

impl Walk {
    fn boards(&self) -> [TokenBoard; 2] {
        [self.world.env.get(&board(0)), self.world.env.get(&board(1))]
    }

    fn sums(&self, state: &IndexState) -> Sums {
        let boards = self.boards();
        let now = self.world.now();
        let mut sums = Sums {
            sell: 0,
            cap: 0,
            conf: 0,
            stale: 0,
            live: 0,
            oldest: i64::MAX,
        };
        for c in &state.c[..usize::from(state.n)] {
            let token = boards[usize::from(c.page)].slots[usize::from(c.slot)];
            assert_eq!(token.mint, c.mint, "a held slot kept its mint");
            let r = u128::from(token.price) * 1_000_000_000 / u128::from(c.base_price);
            sums.sell += u128::from(c.dw_sell) * r;
            sums.cap += u128::from(c.dw_cap) * r;
            let fresh = token.flags & TOKEN_RETIRED == 0
                && now - token.publish_time <= i64::from(state.max_age_s);
            if fresh {
                sums.conf += u128::from(c.dw_sell) * u128::from(token.conf_bps);
                sums.live += 1;
                sums.oldest = sums.oldest.min(token.publish_time);
            } else {
                sums.conf += u128::from(c.dw_sell) * 10_000;
                sums.stale += u64::from(c.dw_sell);
            }
        }
        sums
    }

    /// `(level, cap_level)` the state is worth now.
    fn worth(&self, id: u32) -> (u64, u64) {
        let state = self.world.state(id);
        let sums = self.sums(&state);
        let scale = |base: u64, sum: u128| (u128::from(base) * sum / 10u128.pow(18)) as u64;
        (
            scale(state.base_level, sums.sell),
            scale(state.base_cap_level, sums.cap),
        )
    }

    /// The slot an update must leave behind.
    fn expected(&self, id: u32, previous: LevelSlot) -> LevelSlot {
        let state = self.world.state(id);
        let spec = self.world.spec(id);
        let sums = self.sums(&state);
        let now = self.world.now();
        let mut slot = previous;
        slot.epoch = state.epoch;
        slot.n = state.n;
        slot.live = sums.live;
        slot.stale_bps = (sums.stale / 100_000) as u16;
        slot.flags = 0;
        if sums.stale > 100_000_000 {
            slot.flags |= FLAG_DEGRADED;
        }
        if sums.stale > 300_000_000 || sums.live < spec.min_n {
            slot.flags |= FLAG_HALTED;
            return slot;
        }
        let (level, cap_level) = self.worth(id);
        let elapsed = now - previous.updated_at;
        slot.ema_level = if previous.seq == 0 {
            level
        } else if elapsed <= 0 {
            previous.ema_level
        } else {
            let gap = i128::from(level) - i128::from(previous.ema_level);
            (i128::from(previous.ema_level)
                + gap * i128::from(elapsed) / (300 + i128::from(elapsed))) as u64
        };
        slot.level = level;
        slot.cap_level = cap_level;
        slot.conf_bps = (sums.conf / 1_000_000_000) as u16;
        slot.publish_time = sums.oldest;
        slot.updated_at = now;
        slot.seq += 1;
        slot
    }

    fn new(seed: u64) -> Self {
        let mut world = World::local();
        let mut rng = Rng(seed);
        world.init_board(0).unwrap();
        world.init_board(1).unwrap();
        world.init_levels(0).unwrap();
        let mut tokens = vec![];
        for t in 0..TOKENS {
            let (page, slot) = ((t / 5) as u8, (t % 5) as u8);
            // From a hundredth of a cent to a hundred dollars.
            let price = 10u64.pow(8 + rng.below(7) as u32) * (1 + rng.below(9));
            world.set_token(page, slot, mint(t as u8 + 1)).unwrap();
            world.price(page, &[(slot, price)]);
            tokens.push(Token {
                page,
                slot,
                mint: t as u8 + 1,
                price,
                first: price,
                alive: true,
            });
        }
        let mut walk = Self {
            world,
            rng,
            tokens,
            indices: vec![],
            next_mint: TOKENS as u8 + 1,
            counts: Counts::default(),
        };
        for _ in 0..2 {
            let id = walk.world.create_index(&IndexParams::default());
            walk.world.init_state(id).unwrap();
            walk.indices.push(Index {
                id,
                members: vec![],
                sell: Portfolio::default(),
                cap: Portfolio::default(),
                rebases: 0,
            });
        }
        walk.rebalance(0);
        walk.rebalance(1);
        walk
    }

    /// Posts every live token again at its price, one second on: all fresh.
    fn refresh(&mut self) {
        self.world.tick(1);
        for page in 0..2u8 {
            let prices: Vec<(u8, u64)> = self
                .tokens
                .iter()
                .filter(|t| t.alive && t.page == page)
                .map(|t| (t.slot, t.price))
                .collect();
            if !prices.is_empty() {
                self.world.price(page, &prices);
            }
        }
    }

    /// Time passes and some tokens post a new price; some try to move
    /// further than the cap lets them.
    fn post(&mut self) {
        self.world.tick(1 + self.rng.below(25) as i64);
        let now = self.world.now();
        for page in 0..2u8 {
            let mut posts: Vec<Post> = vec![];
            let mut wanted = vec![];
            for t in 0..TOKENS {
                let token = self.tokens[t].clone();
                if !token.alive || token.page != page || self.rng.below(3) == 0 {
                    continue;
                }
                let last = self.world.token(page, token.slot);
                let cap = PRICE_CAPS
                    .move_base_bps
                    .saturating_add(
                        (now - last.publish_time) as u64 * PRICE_CAPS.move_bps_per_second,
                    )
                    .min(PRICE_CAPS.move_max_bps);
                // Up to 1.3 times what the cap allows, either way.
                let bps = self.rng.below(cap * 13 / 10 + 1);
                let moved = token.price / 10_000 * bps;
                let price = if self.rng.below(2) == 0 {
                    token.price + moved
                } else {
                    token.price - moved
                };
                // Stay within a third and three times the first price.
                let price = price.clamp(token.first / 3, token.first * 3);
                posts.push((token.slot, price, self.rng.below(150) as u16, now));
                wanted.push((t, price));
            }
            if posts.is_empty() {
                continue;
            }
            self.world.post(page, &posts).unwrap();
            for (t, price) in wanted {
                let slot = self.world.token(page, self.tokens[t].slot);
                if slot.publish_time == now && slot.flags == 0 {
                    assert_eq!(slot.price, price);
                    self.tokens[t].price = price;
                    self.counts.accepted += 1;
                } else {
                    assert_eq!(
                        slot.price, self.tokens[t].price,
                        "a refused post changes nothing"
                    );
                    assert_ne!(slot.flags & TOKEN_REJECTED, 0);
                    self.counts.refused += 1;
                }
            }
        }
    }

    fn update(&mut self, i: usize) {
        let id = self.indices[i].id;
        let previous = self.world.level(id);
        let expected = self.expected(id, previous);
        self.world.update_level(id, &[0, 1]).expect("UpdateLevel");
        let level = self.world.level(id);
        assert_eq!(level, expected, "index {id}");
        self.counts.updates += 1;
        if level.flags & FLAG_HALTED != 0 {
            self.counts.halted += 1;
            assert_eq!(
                (
                    level.level,
                    level.ema_level,
                    level.publish_time,
                    level.updated_at,
                    level.seq
                ),
                (
                    previous.level,
                    previous.ema_level,
                    previous.publish_time,
                    previous.updated_at,
                    previous.seq
                ),
                "a halted level keeps what it last published"
            );
            return;
        }
        assert!(level.publish_time <= self.world.now());
        self.check_portfolio(i, &level);
    }

    /// The published levels against the model's buy-and-hold portfolios.
    fn check_portfolio(&mut self, i: usize, level: &LevelSlot) {
        let index = &self.indices[i];
        let mut worst = self.counts.worst;
        // What a roll or a reseed can lose to rounding. Each of at most 8
        // weights is rounded down by under 1e-9 and the sum of that goes to
        // the largest, so weights are off by at most 1.6e-8 in total. A
        // price stays within a third and three times its first value, so
        // it moves by at most 8 times its base before the next rebase:
        // 1.3e-7 of the level. The level itself and the price ratios round
        // by about 1e-9 each.
        let tolerance = f64::from(index.rebases + 1) * 2e-7;
        for (published, portfolio, name) in [
            (level.level, &index.sell, "sellable"),
            (level.cap_level, &index.cap, "cap"),
        ] {
            let model = portfolio.value(&self.tokens);
            let error = (published as f64 / model - 1.0).abs();
            assert!(
                error <= tolerance,
                "index {} {name}: published {published}, portfolio {model}, off by {error:e} after {} rebases",
                index.id,
                index.rebases
            );
            worst = worst.max(error);
        }
        self.counts.worst = worst;
    }

    fn check_weights(&self) {
        for index in &self.indices {
            assert_eq!(
                self.world.weight_sums(index.id),
                (1_000_000_000, 1_000_000_000),
                "index {}",
                index.id
            );
            let spec = self.world.spec(index.id);
            let used = self.world.constituents(index.id);
            let sell: u32 = used.iter().map(|c| u32::from(c.w_sell_bps)).sum();
            let cap: u32 = used.iter().map(|c| u32::from(c.w_cap_bps)).sum();
            assert_eq!((sell, cap), (10_000, 10_000));
            assert!(used
                .iter()
                .all(|c| (1..=spec.cap_bps).contains(&c.w_sell_bps)));
            assert!(used.windows(2).all(|pair| pair[0].mint < pair[1].mint));
        }
    }

    fn check_slots(&self) {
        for (t, token) in self.tokens.iter().enumerate() {
            let holders = self
                .indices
                .iter()
                .filter(|index| index.members.contains(&t))
                .count();
            let slot = self.world.token(token.page, token.slot);
            assert_eq!(usize::from(slot.refs), holders, "slot of token {t}");
            assert_eq!(slot.mint, mint(token.mint).to_bytes());
            assert_eq!(slot.flags & TOKEN_RETIRED == 0, token.alive);
        }
    }

    /// A day passes and the base moves to now.
    fn roll(&mut self, i: usize) {
        let id = self.indices[i].id;
        let since = self.world.now() - self.world.state(id).base_time;
        self.world
            .tick((ROLL_INTERVAL - since).max(0) + self.rng.below(3_600) as i64);
        self.refresh();
        let dead = self.indices[i]
            .members
            .iter()
            .any(|t| !self.tokens[*t].alive);
        if dead {
            // No rebasing on a price nobody vouches for.
            assert_err(self.world.roll(id, &[0, 1]), Error::StalePrice);
            self.counts.rolls_refused += 1;
            return;
        }
        let before = self.worth(id);
        let seq = self.world.level(id).seq;
        self.world.roll(id, &[0, 1]).expect("Roll");
        let level = self.world.level(id);
        assert_eq!(
            (level.level, level.cap_level, level.seq),
            (before.0, before.1, seq + 1),
            "a roll does not move the level"
        );
        let state = self.world.state(id);
        assert_eq!(
            (state.base_level, state.base_cap_level, state.base_time),
            (before.0, before.1, self.world.now())
        );
        self.indices[i].rebases += 1;
        self.counts.rolls += 1;
        self.check_portfolio(i, &level);
    }

    /// New constituents and weights for index `i`, then a reseed.
    fn rebalance(&mut self, i: usize) {
        let id = self.indices[i].id;
        let mut alive: Vec<usize> = (0..TOKENS).filter(|t| self.tokens[*t].alive).collect();
        // A random five to eight of the live tokens.
        let count = (5 + self.rng.below(4) as usize).min(alive.len());
        while alive.len() > count {
            let drop = self.rng.below(alive.len() as u64) as usize;
            alive.remove(drop);
        }
        alive.sort_by_key(|t| self.tokens[*t].mint);
        // Raw values over five orders of magnitude, as sellable value and
        // market cap are; the weights come from the service's own routine.
        let raw = |rng: &mut Rng| -> Vec<f64> {
            (0..count)
                .map(|_| (1 + rng.below(9_999)) as f64 * 10f64.powi(rng.below(5) as i32))
                .collect()
        };
        let spec = self.world.spec(id);
        let sell = cap_weights(&raw(&mut self.rng), spec.cap_bps).unwrap();
        let cap = cap_weights(&raw(&mut self.rng), 10_000).unwrap();
        let set: Vec<Weight> = alive
            .iter()
            .enumerate()
            .map(|(k, t)| (mint(self.tokens[*t].mint), sell[k], cap[k]))
            .collect();
        let scheduled =
            spec.epoch == 0 || self.world.now() - spec.rebalanced_at >= REBALANCE_INTERVAL;
        let flags = if scheduled { 0 } else { WEIGHTS_EMERGENCY };
        self.world
            .set_weights(id, spec.epoch + 1, flags, &set)
            .expect("the program accepts the weights indexmath computes");

        self.refresh();
        let first = self.world.state(id).n == 0;
        let before = if first {
            (BASE_LEVEL, BASE_LEVEL)
        } else {
            self.worth(id)
        };
        let seq = self.world.level(id).seq;
        let refs: Vec<(u8, u8)> = alive
            .iter()
            .map(|t| (self.tokens[*t].page, self.tokens[*t].slot))
            .collect();
        self.world.reseed(id, &refs, &[0, 1]).expect("Reseed");
        let level = self.world.level(id);
        assert_eq!(
            (level.level, level.cap_level, level.seq, level.epoch),
            (before.0, before.1, seq + 1, spec.epoch + 1),
            "a rebalance does not move the level"
        );
        assert_eq!((level.flags, usize::from(level.live)), (0, count));

        // The model sells everything at the board's prices and buys the
        // new weights.
        let index = &mut self.indices[i];
        let (sell_value, cap_value) = if first {
            (1_000e6, 1_000e6)
        } else {
            (
                index.sell.value(&self.tokens),
                index.cap.value(&self.tokens),
            )
        };
        let pick = |weights: &[u16]| -> Vec<(usize, u16)> {
            alive.iter().copied().zip(weights.iter().copied()).collect()
        };
        index.sell = Portfolio::buy(sell_value, &pick(&sell), &self.tokens);
        index.cap = Portfolio::buy(cap_value, &pick(&cap), &self.tokens);
        index.members = alive;
        index.rebases += 1;
        self.counts.rebalances += 1;
        self.check_portfolio(i, &level);
    }

    /// A token stops trading: its slot is retired.
    fn kill(&mut self) {
        let alive: Vec<usize> = (0..TOKENS).filter(|t| self.tokens[*t].alive).collect();
        if alive.len() <= 7 {
            return;
        }
        let t = alive[self.rng.below(alive.len() as u64) as usize];
        let token = self.tokens[t].clone();
        self.world.retire_token(token.page, token.slot).unwrap();
        self.tokens[t].alive = false;
        self.counts.kills += 1;
    }

    /// A retired slot is given to a new token, if no index holds it.
    fn replace(&mut self) {
        let Some(t) = (0..TOKENS).find(|t| !self.tokens[*t].alive) else {
            return;
        };
        if self.next_mint == u8::MAX {
            return;
        }
        let token = self.tokens[t].clone();
        let held = self.indices.iter().any(|index| index.members.contains(&t));
        let result = self
            .world
            .set_token(token.page, token.slot, mint(self.next_mint));
        if held {
            assert_err(result, Error::SlotInUse);
            self.counts.held += 1;
            return;
        }
        result.expect("SetToken on a free retired slot");
        let price = 10u64.pow(8 + self.rng.below(7) as u32) * (1 + self.rng.below(9));
        self.world.price(token.page, &[(token.slot, price)]);
        self.tokens[t] = Token {
            mint: self.next_mint,
            price,
            first: price,
            alive: true,
            ..token
        };
        self.next_mint += 1;
        self.counts.replaced += 1;
    }

    fn step(&mut self) {
        let i = self.rng.below(2) as usize;
        match self.rng.below(100) {
            0..=44 => self.post(),
            45..=69 => self.update(i),
            70..=77 => self.roll(i),
            78..=89 => self.rebalance(i),
            90..=94 => self.kill(),
            _ => self.replace(),
        }
        self.check_weights();
        self.check_slots();
    }
}

fn run(seed: u64) -> Counts {
    let mut walk = Walk::new(seed);
    for _ in 0..STEPS {
        walk.step();
    }
    // Close with every index refreshed and updated once more.
    for i in 0..2 {
        walk.rebalance(i);
        walk.update(i);
    }
    walk.counts
}

#[test]
fn levels_stay_exact_and_continuous_through_any_walk() {
    let mut total = Counts::default();
    for seed in [1, 2, 3, 20_261_209] {
        let counts = run(seed);
        println!("seed {seed}: {counts:?}");
        total.accepted += counts.accepted;
        total.refused += counts.refused;
        total.updates += counts.updates;
        total.halted += counts.halted;
        total.rolls += counts.rolls;
        total.rolls_refused += counts.rolls_refused;
        total.rebalances += counts.rebalances;
        total.kills += counts.kills;
        total.replaced += counts.replaced;
        total.held += counts.held;
        total.worst = total.worst.max(counts.worst);
    }
    // The walk must really have been through each of these.
    assert!(total.accepted > 1_000, "{total:?}");
    assert!(total.refused > 100, "{total:?}");
    assert!(total.updates > 200, "{total:?}");
    assert!(total.halted > 5, "{total:?}");
    assert!(total.rolls > 30, "{total:?}");
    assert!(total.rolls_refused > 0, "{total:?}");
    assert!(total.rebalances > 60, "{total:?}");
    assert!(total.kills > 10, "{total:?}");
    assert!(total.replaced > 5, "{total:?}");
    assert!(total.held > 0, "{total:?}");
    // In practice rounding costs far less than the bound allows.
    assert!(total.worst < 1e-6, "{total:?}");
}
