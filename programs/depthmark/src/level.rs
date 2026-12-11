//! Index levels. They are computed in the rollup from the token board:
//! nobody posts a level, so reporter load grows with tokens, not indices.
//!
//! ```text
//! r_i       = price_i / base_price_i
//! level     = base_level * sum(dw_sell_i * r_i)        (cap_level with dw_cap)
//! conf_bps  = sum(dw_sell_i * (fresh_i ? conf_i : 10,000))
//! DEGRADED  if more than 10% of the sellable weight is stale
//! HALTED    if more than 30% is, or fewer than min_n constituents are fresh
//! ```
//!
//! A level changes only through `UpdateLevel`, `Roll` and `Reseed`, and is
//! the same just before and just after a roll or a reseed: both columns of
//! weights always sum to exactly [`WEIGHT_ONE`], so at unchanged prices the
//! level is exactly the base level.

use pinocchio::{
    cpi::Signer,
    error::ProgramError,
    sysvars::{clock::Clock, Sysvar},
    AccountView, Address, ProgramResult,
};
use rollup_kit::{
    account::{bytes, cast, close_account, load, load_mut, now},
    magicblock,
    per::crank,
    seeds, Error as KitError, Reader,
};

use crate::{
    board::Pages,
    error::Error,
    opcode,
    registry::{load_payer, load_payer_mut, load_registry, payer_bump, require_reporter},
    spec::load_spec,
    state::*,
};

/// A price ratio of 1, in billionths.
pub const RATIO_ONE: u128 = 1_000_000_000;
/// A price is fresh for this long unless the reseed says otherwise.
pub const DEFAULT_MAX_AGE_S: u16 = 30;
pub const MIN_MAX_AGE_S: u16 = 5;
pub const MAX_MAX_AGE_S: u16 = 900;
/// Stale sellable weight, in billionths, above which a level is degraded...
pub const DEGRADED_ABOVE: u64 = WEIGHT_ONE as u64 / 10;
/// ...and above which it halts.
pub const HALTED_ABOVE: u64 = WEIGHT_ONE as u64 * 3 / 10;
pub const ROLL_INTERVAL: i64 = 24 * 3_600;
/// Time constant of the level's moving average.
pub const EMA_SECONDS: i64 = 300;
/// A crank instruction's accounts: spec, state, level page, payer, board
/// pages.
pub const CRANK_ACCOUNTS: usize = 4 + MAX_PAGES;

fn overflow() -> ProgramError {
    KitError::ArithmeticOverflow.into()
}

/// `price / base_price` in billionths, rounded down.
pub fn ratio(price: u64, base_price: u64) -> Result<u128, ProgramError> {
    if base_price == 0 {
        return Err(Error::StalePrice.into());
    }
    Ok(u128::from(price) * RATIO_ONE / u128::from(base_price))
}

/// `base * sum`, where `sum` is weights (billionths) times ratios
/// (billionths), rounded down.
pub fn scaled(base: u64, sum: u128) -> Result<u64, ProgramError> {
    let product = u128::from(base).checked_mul(sum).ok_or_else(overflow)?;
    u64::try_from(product / (RATIO_ONE * WEIGHT_ONE as u128)).map_err(|_| overflow())
}

/// The moving average after `elapsed` seconds at `level`: it closes
/// `elapsed / (300 + elapsed)` of the gap.
pub fn ema(previous: u64, level: u64, elapsed: i64) -> u64 {
    if elapsed <= 0 {
        return previous;
    }
    let gap = i128::from(level) - i128::from(previous);
    let step = gap * i128::from(elapsed) / (i128::from(EMA_SECONDS) + i128::from(elapsed));
    (i128::from(previous) + step) as u64
}

/// Weights after prices moved by `ratios`: `w_i * r_i / sum`, where `sum`
/// is `sum(w_j * r_j)`. Each is rounded down and what rounding dropped goes
/// to the largest, so the column still sums to exactly [`WEIGHT_ONE`].
pub fn drift(weights: &mut [u32], ratios: &[u128], sum: u128) -> ProgramResult {
    if sum == 0 || weights.is_empty() {
        return Err(overflow());
    }
    let mut total = 0u32;
    let mut largest = 0;
    for i in 0..weights.len() {
        let share = u128::from(weights[i])
            .checked_mul(ratios[i])
            .and_then(|v| v.checked_mul(u128::from(WEIGHT_ONE)))
            .ok_or_else(overflow)?
            / sum;
        weights[i] = share as u32;
        total += weights[i];
        if weights[i] > weights[largest] {
            largest = i;
        }
    }
    weights[largest] += WEIGHT_ONE - total;
    Ok(())
}

/// What one pass over an index's constituents adds up to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Totals {
    /// `sum(dw_sell_i * r_i)`: 1e18 at unchanged prices.
    pub sell: u128,
    pub cap: u128,
    conf: u128,
    /// Sellable weight without a fresh price, in billionths.
    pub stale: u64,
    /// Constituents with a fresh price.
    pub live: u8,
    /// The oldest fresh publish time.
    pub oldest: i64,
}

impl Default for Totals {
    fn default() -> Self {
        Self {
            sell: 0,
            cap: 0,
            conf: 0,
            stale: 0,
            live: 0,
            oldest: i64::MAX,
        }
    }
}

impl Totals {
    /// Adds one constituent at the board's price and returns its ratio. A
    /// stale price still counts at its last value, with no confidence.
    pub fn add(
        &mut self,
        constituent: &StateConstituent,
        token: &TokenSlot,
        now: i64,
        max_age_s: i64,
    ) -> Result<u128, ProgramError> {
        let r = ratio(token.price, constituent.base_price)?;
        let (sell, cap) = (
            u128::from(constituent.dw_sell),
            u128::from(constituent.dw_cap),
        );
        self.sell = sell
            .checked_mul(r)
            .and_then(|v| self.sell.checked_add(v))
            .ok_or_else(overflow)?;
        self.cap = cap
            .checked_mul(r)
            .and_then(|v| self.cap.checked_add(v))
            .ok_or_else(overflow)?;
        let fresh =
            token.flags & TOKEN_RETIRED == 0 && now.saturating_sub(token.publish_time) <= max_age_s;
        if fresh {
            self.conf += sell * u128::from(token.conf_bps);
            self.live += 1;
            self.oldest = self.oldest.min(token.publish_time);
        } else {
            self.conf += sell * u128::from(BPS);
            self.stale += u64::from(constituent.dw_sell);
        }
        Ok(r)
    }

    pub fn conf_bps(&self) -> u16 {
        (self.conf / u128::from(WEIGHT_ONE)).min(u128::from(BPS)) as u16
    }

    pub fn stale_bps(&self) -> u16 {
        (self.stale / u64::from(WEIGHT_PER_BP)).min(u64::from(BPS)) as u16
    }

    pub fn flags(&self, min_n: u8) -> u8 {
        let mut flags = 0;
        if self.stale > DEGRADED_ABOVE {
            flags |= FLAG_DEGRADED;
        }
        if self.stale > HALTED_ABOVE || self.live < min_n {
            flags |= FLAG_HALTED;
        }
        flags
    }
}

/// The state of index `id`, at the nonce its level slot keeps.
fn load_state<'a>(
    view: &'a AccountView,
    nonce: &Nonce,
    id: u32,
    program_id: &Address,
) -> Result<&'a IndexState, ProgramError> {
    load::<IndexState, 3>(
        view,
        &[STATE_SEED, &id.to_le_bytes(), nonce],
        program_id,
        false,
    )
}

fn load_state_mut<'a>(
    view: &'a AccountView,
    nonce: &Nonce,
    id: u32,
    program_id: &Address,
) -> Result<&'a mut IndexState, ProgramError> {
    load_mut::<IndexState, 3>(view, &[STATE_SEED, &id.to_le_bytes(), nonce], program_id)
}

/// The level page index `id` lives in, at the nonce the payer keeps for
/// it. Read only: `ScheduleCrank` only names it.
fn load_levels<'a>(
    view: &'a AccountView,
    payer: &Payer,
    id: u32,
    program_id: &Address,
) -> Result<&'a LevelBoard, ProgramError> {
    let page = page_of(id) as u16;
    let nonce = payer
        .levels
        .get(usize::from(page))
        .ok_or(Error::BadParams)?;
    load::<LevelBoard, 3>(
        view,
        &[LEVELS_SEED, &page.to_le_bytes(), nonce],
        program_id,
        false,
    )
}

/// The level slot of index `id`, if `view` is the page it lives in, at the
/// nonce the payer keeps for that page. It also keeps the nonce of the
/// index's state.
pub fn level_slot<'a>(
    view: &'a AccountView,
    payer: &Payer,
    id: u32,
    program_id: &Address,
) -> Result<&'a mut LevelSlot, ProgramError> {
    let page = page_of(id) as u16;
    let nonce = payer
        .levels
        .get(usize::from(page))
        .ok_or(Error::BadParams)?;
    let board =
        load_mut::<LevelBoard, 3>(view, &[LEVELS_SEED, &page.to_le_bytes(), nonce], program_id)?;
    Ok(&mut board.slots[slot_of(id)])
}

/// The spec is active and the state (found from the spec's id) holds its
/// current weights.
fn require_live(spec: &IndexSpec, state: &IndexState) -> ProgramResult {
    if spec.status != status::ACTIVE {
        return Err(Error::IndexNotActive.into());
    }
    if state.n == 0 || state.epoch != spec.epoch {
        return Err(Error::EpochMismatch.into());
    }
    Ok(())
}

/// Values the state at the board's prices. Every constituent's slot must
/// still hold its mint.
fn value(
    state: &IndexState,
    pages: &Pages,
    now: i64,
    ratios: &mut [u128; MAX_CONSTITUENTS],
) -> Result<Totals, ProgramError> {
    let mut totals = Totals::default();
    let max_age_s = i64::from(state.max_age_s);
    let constituents = state.c.iter().take(usize::from(state.n));
    for (constituent, r) in constituents.zip(ratios.iter_mut()) {
        let token = pages.slot(constituent.page, constituent.slot)?;
        if token.mint != constituent.mint {
            return Err(Error::MintMismatch.into());
        }
        *r = totals.add(constituent, &token, now, max_age_s)?;
    }
    Ok(totals)
}

/// Writes the level slot. A halted level keeps its last level, average,
/// confidence, publish time and sequence: only the status fields change.
fn publish(
    slot: &mut LevelSlot,
    state: &IndexState,
    min_n: u8,
    totals: &Totals,
    now: i64,
) -> ProgramResult {
    // `InitPage` named the index in its slot when it made the state, and
    // the state was found through that slot.
    slot.epoch = state.epoch;
    slot.n = state.n;
    slot.live = totals.live;
    slot.stale_bps = totals.stale_bps();
    slot.flags = totals.flags(min_n);
    if slot.flags & FLAG_HALTED != 0 {
        return Ok(());
    }
    let level = scaled(state.base_level, totals.sell)?;
    slot.ema_level = if slot.seq == 0 {
        level
    } else {
        ema(slot.ema_level, level, now.saturating_sub(slot.updated_at))
    };
    slot.level = level;
    slot.cap_level = scaled(state.base_cap_level, totals.cap)?;
    slot.conf_bps = totals.conf_bps();
    slot.publish_time = totals.oldest;
    slot.updated_at = now;
    slot.seq += 1;
    Ok(())
}

/// 11 `Reseed` (rollup; a reporter): `[reporter (s), registry, spec, state
/// (w), level_page (w), payer]`, then the token board pages (w) of the new
/// constituents and, at a rebalance, of the old ones. Data `resume_level
/// u64, resume_cap_level u64, max_age_s u16 (0 = 30), n u8`, then `n` times
/// `page u8, slot u8`: where each constituent of the spec, in the spec's
/// order, is on the board.
///
/// Loads the spec's weights into the state. Each named slot must hold the
/// constituent's mint and a fresh price, which becomes its base price. The
/// state then holds those slots (and lets go of the ones it held before),
/// so none of them can be given to another token under it.
///
/// * A state that already holds weights must be behind the spec's epoch:
///   the same weights are not loaded twice, which would be a rebalance
///   nobody announced. (Behind by any number: if two sets of weights land
///   on Solana before one reseed, the state still catches up.) The level
///   is computed under the old weights at the current prices and becomes
///   the new base, so the level does not move. No resume level is
///   accepted: the reporter cannot restate a live index.
/// * A state that holds none (a new index, or a rollup that was reset)
///   starts at the resume levels, or 1,000 where they are zero.
pub fn reseed(program_id: &Address, accounts: &[AccountView], data: &mut Reader) -> ProgramResult {
    let [reporter, registry, spec, state, level_page, payer, pages @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let resume_level = data.u64()?;
    let resume_cap_level = data.u64()?;
    let max_age_s = match data.u16()? {
        0 => DEFAULT_MAX_AGE_S,
        age @ MIN_MAX_AGE_S..=MAX_MAX_AGE_S => age,
        _ => return Err(Error::BadParams.into()),
    };
    let n = usize::from(data.u8()?);
    require_reporter(load_registry(registry, program_id)?, reporter)?;
    let spec = load_spec(spec, program_id)?;
    let payer = load_payer(payer, program_id)?;
    let slot = level_slot(level_page, payer, spec.id, program_id)?;
    let state = load_state_mut(state, &slot.state_nonce, spec.id, program_id)?;
    if spec.status != status::ACTIVE {
        return Err(Error::IndexNotActive.into());
    }
    if n != usize::from(spec.n) {
        return Err(Error::BadParams.into());
    }
    let pages = Pages::load(pages, payer, program_id, true)?;
    let now = now()?;
    let mut ratios = [0u128; MAX_CONSTITUENTS];

    let (base_level, base_cap_level) = if state.n > 0 {
        if state.epoch >= spec.epoch {
            return Err(Error::EpochMismatch.into());
        }
        if resume_level != 0 || resume_cap_level != 0 {
            return Err(Error::BadParams.into());
        }
        let old = value(state, &pages, now, &mut ratios)?;
        for constituent in state.c.iter().take(usize::from(state.n)) {
            pages.count(constituent.page, constituent.slot, false)?;
        }
        (
            scaled(state.base_level, old.sell)?,
            scaled(state.base_cap_level, old.cap)?,
        )
    } else {
        let or_base = |level: u64| if level == 0 { BASE_LEVEL } else { level };
        (or_base(resume_level), or_base(resume_cap_level))
    };

    let mut used = [0u8; MAX_PAGES];
    let mut used_count = 0;
    for (i, constituent) in state.c.iter_mut().enumerate() {
        if i >= n {
            *constituent = StateConstituent::default();
            continue;
        }
        let page = data.u8()?;
        let index = data.u8()?;
        if !used[..used_count].contains(&page) {
            if used_count == MAX_PAGES {
                return Err(Error::BadParams.into());
            }
            used[used_count] = page;
            used_count += 1;
        }
        let token = pages.slot(page, index)?;
        let chosen = &spec.constituents[i];
        if token.mint != chosen.mint {
            return Err(Error::MintMismatch.into());
        }
        if token.flags & TOKEN_RETIRED != 0
            || token.price == 0
            || now.saturating_sub(token.publish_time) > i64::from(max_age_s)
        {
            return Err(Error::StalePrice.into());
        }
        pages.count(page, index, true)?;
        *constituent = StateConstituent {
            mint: chosen.mint,
            base_price: token.price,
            dw_sell: u32::from(chosen.w_sell_bps) * WEIGHT_PER_BP,
            dw_cap: u32::from(chosen.w_cap_bps) * WEIGHT_PER_BP,
            page,
            slot: index,
            _pad: [0; 6],
        };
    }
    data.end()?;
    state.n = n as u8;
    state.epoch = spec.epoch;
    state.base_level = base_level;
    state.base_cap_level = base_cap_level;
    state.base_time = now;
    state.max_age_s = max_age_s;

    let totals = value(state, &pages, now, &mut ratios)?;
    publish(slot, state, spec.min_n, &totals, now)
}

/// 12 `UpdateLevel` (rollup; anyone, usually a crank): `[spec, state,
/// level_page (w), payer]`, then the token board pages the index draws
/// from.
pub fn update_level(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [spec, state, level_page, payer, pages @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let spec = load_spec(spec, program_id)?;
    let payer = load_payer(payer, program_id)?;
    let slot = level_slot(level_page, payer, spec.id, program_id)?;
    let state = load_state(state, &slot.state_nonce, spec.id, program_id)?;
    require_live(spec, state)?;
    let pages = Pages::load(pages, payer, program_id, false)?;
    let now = now()?;
    let mut ratios = [0u128; MAX_CONSTITUENTS];
    let totals = value(state, &pages, now, &mut ratios)?;
    publish(slot, state, spec.min_n, &totals, now)
}

/// 13 `Roll` (rollup; anyone, usually a crank): `[spec, state (w),
/// level_page (w), payer]`, then the token board pages. At least 24 hours
/// after the last reseed or roll, and only while every price is fresh.
///
/// Moves the base to now: the base level becomes the current level, each
/// weight becomes what buy-and-hold has made of it, each base price the
/// current price. The level does not move.
pub fn roll(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [spec, state, level_page, payer, pages @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let spec = load_spec(spec, program_id)?;
    let payer = load_payer(payer, program_id)?;
    let slot = level_slot(level_page, payer, spec.id, program_id)?;
    let state = load_state_mut(state, &slot.state_nonce, spec.id, program_id)?;
    require_live(spec, state)?;
    let pages = Pages::load(pages, payer, program_id, false)?;
    let now = now()?;
    if now.saturating_sub(state.base_time) < ROLL_INTERVAL {
        return Err(Error::RollTooSoon.into());
    }
    let mut ratios = [0u128; MAX_CONSTITUENTS];
    let totals = value(state, &pages, now, &mut ratios)?;
    if totals.live != state.n {
        return Err(Error::StalePrice.into());
    }

    let n = usize::from(state.n);
    let mut sell = [0u32; MAX_CONSTITUENTS];
    let mut cap = [0u32; MAX_CONSTITUENTS];
    for (i, constituent) in state.c.iter().take(n).enumerate() {
        sell[i] = constituent.dw_sell;
        cap[i] = constituent.dw_cap;
    }
    drift(&mut sell[..n], &ratios[..n], totals.sell)?;
    drift(&mut cap[..n], &ratios[..n], totals.cap)?;
    state.base_level = scaled(state.base_level, totals.sell)?;
    state.base_cap_level = scaled(state.base_cap_level, totals.cap)?;
    state.base_time = now;
    for (i, constituent) in state.c.iter_mut().take(n).enumerate() {
        constituent.dw_sell = sell[i];
        constituent.dw_cap = cap[i];
        constituent.base_price = pages.slot(constituent.page, constituent.slot)?.price;
    }

    let totals = value(state, &pages, now, &mut ratios)?;
    publish(slot, state, spec.min_n, &totals, now)
}

/// The seed of the crank of `kind` for index `id` at `nonce`: `depthmark`,
/// the kind and the id, with the nonce in the last 8 bytes
/// (`crank::nonce_seed`), so nobody knows a crank's address before the
/// crank exists.
pub fn crank_seed(kind: u8, id: u32, nonce: &Nonce) -> [u8; 32] {
    let mut base = [0u8; 32];
    base[..9].copy_from_slice(b"depthmark");
    base[9] = kind;
    base[10..14].copy_from_slice(&id.to_le_bytes());
    crank::nonce_seed(base, nonce)
}

/// 14 `ScheduleCrank` (rollup; a reporter): `[reporter (s), registry, spec,
/// state (w), level_page, payer (w), crank (w), magic_vault (w),
/// magic_program, hydra_program]`, then exactly the token board pages the
/// index draws from. Data `kind u8 (0 UpdateLevel, 1 Roll), interval_slots
/// u64, remaining u64 (0 = forever), nonce [8]`.
///
/// Has Hydra run `UpdateLevel` or `Roll` for the index every
/// `interval_slots` rollup slots, `remaining` times, over the accounts
/// given here, the first run one interval from now. The crank's seed ends
/// with the nonce, which the reporter picks at random, and the state keeps
/// it (`cranks[kind]`), so the crank's address is unknown until it exists;
/// one someone funded is refused (`AddressTaken`): send again with a fresh
/// nonce. The crank is sponsored by the payer, which is also its cancel
/// authority: a reporter cancels it with `CancelCrank`. A reseed that
/// changes the pages needs a new crank. In local mode this runs the checks
/// and keeps the nonce, and creates nothing.
pub fn schedule_crank(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [reporter, registry, spec_view, state_view, level_page, payer, crank_view, magic_vault, magic_program, hydra_program, page_views @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let kind = data.u8()?;
    let interval_slots = data.u64()?;
    let remaining = data.u64()?;
    let nonce = magicblock::read_nonce(data)?;
    data.end()?;
    let registry = load_registry(registry, program_id)?;
    require_reporter(registry, reporter)?;
    let spec = load_spec(spec_view, program_id)?;
    let payer_state = load_payer_mut(payer, program_id)?;
    let levels = load_levels(level_page, payer_state, spec.id, program_id)?;
    let state_nonce = levels.slots[slot_of(spec.id)].state_nonce;
    let state = load_state_mut(state_view, &state_nonce, spec.id, program_id)?;
    require_live(spec, state)?;
    let (scheduled_opcode, state_writable) = match kind {
        crank_kind::UPDATE_LEVEL => (opcode::UPDATE_LEVEL, false),
        crank_kind::ROLL => (opcode::ROLL, true),
        _ => return Err(Error::BadParams.into()),
    };
    if interval_slots == 0 {
        return Err(Error::BadParams.into());
    }

    // The scheduled instruction runs over these pages forever: they must
    // be the state's pages, all of them and nothing else.
    let pages = Pages::load(page_views, payer_state, program_id, false)?;
    let mut distinct = 0;
    for (i, constituent) in state.c.iter().take(usize::from(state.n)).enumerate() {
        if !pages.has(constituent.page) {
            return Err(Error::MissingPage.into());
        }
        if !state.c[..i].iter().any(|c| c.page == constituent.page) {
            distinct += 1;
        }
    }
    if pages.len() != distinct {
        return Err(Error::BadParams.into());
    }
    if registry.rollup() {
        let mut metas = [crank::SchedMeta::readonly([0; 32]); CRANK_ACCOUNTS];
        metas[0] = crank::SchedMeta::readonly(spec_view.address().to_bytes());
        metas[1] = crank::SchedMeta {
            pubkey: state_view.address().to_bytes(),
            is_writable: state_writable,
        };
        metas[2] = crank::SchedMeta::writable(level_page.address().to_bytes());
        metas[3] = crank::SchedMeta::readonly(payer.address().to_bytes());
        for (meta, view) in metas[4..].iter_mut().zip(page_views) {
            *meta = crank::SchedMeta::readonly(view.address().to_bytes());
        }
        let instruction = crank::ScheduledIx {
            program_id: program_id.to_bytes(),
            metas: &metas[..4 + page_views.len()],
            data: &[scheduled_opcode],
        };
        let pb = [payer_state.bump];
        let payer_seeds = seeds!(PAYER_SEED, &pb);
        let signers = [Signer::from(&payer_seeds)];
        // The first run one interval from now: a crank due at an earlier
        // slot runs once a slot until it catches up (the kit's `crank` docs).
        let start_slot = Clock::get()?
            .slot
            .checked_add(interval_slots)
            .ok_or_else(overflow)?;
        // Checks the vault, the Magic and Hydra programs, the crank's
        // address and that nobody funded it before it calls Hydra.
        crank::schedule_at(
            payer,
            crank_view,
            magic_vault,
            magic_program,
            hydra_program,
            crank_seed(kind, spec.id, &nonce),
            payer.address().to_bytes(),
            start_slot,
            interval_slots,
            remaining,
            instruction,
            &signers,
        )?;
    }
    state.cranks[usize::from(kind)] = nonce;
    Ok(())
}

/// 16 `CancelCrank` (rollup; a reporter): `[reporter (s), registry, payer
/// (w), crank (w), magic_vault (w), magic_program, hydra_program]`.
///
/// Cancels one of the program's Hydra cranks; its rent goes back to the
/// payer. A crank that a reseed replaced, or of an index that retired,
/// otherwise stays for good: it keeps running, or fails until Hydra's
/// cranker parks it, and holds its rent. The payer is every crank's
/// authority because a wallet cannot be: Hydra refunds a cancelled
/// crank's rent to its authority, and the rollup refuses a transaction
/// that credits a wallet it does not hold (`InvalidAccountForFee` on the
/// local rollup, 10 Dec 2026). In local mode this checks the reporter and
/// the payer and calls nothing; the kit checks the MagicBlock accounts
/// where it uses them, in rollup mode.
pub fn cancel_crank(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [reporter, registry, payer, crank_view, magic_vault, magic_program, hydra_program, ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let registry = load_registry(registry, program_id)?;
    require_reporter(registry, reporter)?;
    let payer_bump = payer_bump(payer, program_id)?;
    if !registry.rollup() {
        return Ok(());
    }
    let pb = [payer_bump];
    let payer_seeds = seeds!(PAYER_SEED, &pb);
    // The kit checks the vault and the Magic and Hydra programs; Hydra that
    // the crank is its own and that the payer is its authority.
    crank::cancel(
        payer,
        crank_view,
        magic_vault,
        magic_program,
        hydra_program,
        &[Signer::from(&payer_seeds)],
    )
}

/// 15 `CloseState` (rollup; a reporter): `[reporter (s,w), registry, spec,
/// state (w), level_page (w), payer (w), magic_vault (w), magic_program]`,
/// then the token board pages (w) the state draws from. For an index that
/// is retired, or whose spec is already closed: lets go of the state's
/// board slots, closes the state and clears the level slot, so readers
/// find no level.
pub fn close_state(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [reporter, registry, spec, state_view, level_page, payer, magic_vault, magic_program, page_views @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let registry = load_registry(registry, program_id)?;
    require_reporter(registry, reporter)?;
    // The id the state names: its level slot then says whether it is the
    // state at the nonce that slot keeps.
    let id = cast::<IndexState>(bytes(state_view))?.id;
    let payer_state = load_payer_mut(payer, program_id)?;
    let slot = level_slot(level_page, payer_state, id, program_id)?;
    let state = load_state_mut(state_view, &slot.state_nonce, id, program_id)?;
    if spec.owned_by(program_id) {
        let spec = load_spec(spec, program_id)?;
        if spec.id != id {
            return Err(KitError::InvalidAccount.into());
        }
        if spec.status != status::RETIRED {
            return Err(Error::NotRetired.into());
        }
    } else {
        // A closed spec: its address, with nothing in it.
        let (address, _) =
            Address::find_program_address(&[INDEX_SEED, &id.to_le_bytes()], program_id);
        if *spec.address() != address || !spec.is_data_empty() {
            return Err(KitError::InvalidAccount.into());
        }
    }
    let pages = Pages::load(page_views, payer_state, program_id, true)?;
    for constituent in state.c.iter().take(usize::from(state.n)) {
        pages.count(constituent.page, constituent.slot, false)?;
    }
    // The slot forgets the state's nonce with its level, so the index
    // could have a state again.
    *slot = LevelSlot::default();
    if registry.rollup() {
        let pb = [payer_state.bump];
        let payer_seeds = seeds!(PAYER_SEED, &pb);
        magicblock::close_ephemeral(
            payer,
            state_view,
            magic_vault,
            magic_program,
            &Signer::from(&payer_seeds),
        )
    } else {
        close_account(state_view, reporter)
    }
}
