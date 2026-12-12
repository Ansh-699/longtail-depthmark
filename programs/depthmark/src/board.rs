//! The rollup-only accounts: token price pages, level pages and index
//! states, and the prices a reporter posts into the token pages.
//!
//! In rollup mode these are MagicBlock ephemeral accounts sponsored by the
//! payer: they exist only in the rollup and can never be committed. In
//! local mode they are ordinary program accounts paid by the reporter.
//! Each one's address ends with the nonce its parent keeps (`state.rs`).

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use rollup_kit::{
    account::{
        bytes, bytes_mut, cast, cast_mut, create_pda, init_header, load, load_mut, now, Layout,
    },
    magicblock,
    reference::{check_post, Caps, Slot},
    seeds, Error as KitError, Reader,
};

use crate::{
    error::Error,
    level::level_slot,
    registry::{load_payer, load_payer_mut, load_registry, require_reporter},
    state::*,
};

/// What a price post may do: confidence up to 2%, 2 s of clock skew, a move
/// of 0.5% plus 0.1% a second since the previous post, never above 10%.
pub const PRICE_CAPS: Caps = Caps {
    max_confidence_bps: 200,
    max_future_seconds: 2,
    move_base_bps: 50,
    move_bps_per_second: 10,
    move_max_bps: 1_000,
};
pub const MAX_POSTS: usize = 40;
/// Board pages an instruction may carry: an index's own, and at a reseed
/// the ones it is leaving as well.
pub const MAX_PAGE_ACCOUNTS: usize = 2 * MAX_PAGES;

/// The token board pages passed to an instruction. Slots are handed out as
/// copies and written one at a time, so no two references to a page exist.
pub struct Pages<'a> {
    views: &'a [AccountView],
    numbers: [u8; MAX_PAGE_ACCOUNTS],
}

impl<'a> Pages<'a> {
    /// Every account in `accounts` must be a token board page at the nonce
    /// `payer` keeps for it, each a different one; `writable` also requires
    /// that they can be written.
    pub fn load(
        accounts: &'a [AccountView],
        payer: &Payer,
        program_id: &Address,
        writable: bool,
    ) -> Result<Self, ProgramError> {
        if accounts.len() > MAX_PAGE_ACCOUNTS {
            return Err(Error::BadParams.into());
        }
        let mut numbers = [0u8; MAX_PAGE_ACCOUNTS];
        for (i, view) in accounts.iter().enumerate() {
            let page = cast::<TokenBoard>(bytes(view))?.page;
            let seeds = board_seeds(payer, &page)?;
            if writable {
                load_mut::<TokenBoard, 3>(view, &seeds, program_id)?;
            } else {
                load::<TokenBoard, 3>(view, &seeds, program_id, false)?;
            }
            if numbers[..i].contains(&page) {
                return Err(Error::BadParams.into());
            }
            numbers[i] = page;
        }
        Ok(Self {
            views: accounts,
            numbers,
        })
    }

    pub fn len(&self) -> usize {
        self.views.len()
    }

    pub fn is_empty(&self) -> bool {
        self.views.is_empty()
    }

    fn view(&self, page: u8) -> Result<&'a AccountView, ProgramError> {
        let at = self.numbers[..self.views.len()]
            .iter()
            .position(|number| *number == page)
            .ok_or(Error::MissingPage)?;
        Ok(&self.views[at])
    }

    pub fn has(&self, page: u8) -> bool {
        self.view(page).is_ok()
    }

    /// A copy of slot `slot` of page `page`.
    pub fn slot(&self, page: u8, slot: u8) -> Result<TokenSlot, ProgramError> {
        let board = cast::<TokenBoard>(bytes(self.view(page)?))?;
        Ok(*board.slots.get(usize::from(slot)).ok_or(Error::BadParams)?)
    }

    /// Counts one more (`hold`) or one fewer index state on a slot. Only on
    /// pages loaded as writable.
    pub fn count(&self, page: u8, slot: u8, hold: bool) -> ProgramResult {
        let board = cast_mut::<TokenBoard>(bytes_mut(self.view(page)?))?;
        let slot = board
            .slots
            .get_mut(usize::from(slot))
            .ok_or(Error::BadParams)?;
        slot.refs = if hold {
            slot.refs.checked_add(1)
        } else {
            slot.refs.checked_sub(1)
        }
        .ok_or(KitError::ArithmeticOverflow)?;
        Ok(())
    }
}

/// The seeds of token board page `page`: `["board", page, nonce]`, the
/// nonce the payer keeps for it.
fn board_seeds<'a>(payer: &'a Payer, page: &'a u8) -> Result<[&'a [u8]; 3], ProgramError> {
    let nonce = payer
        .boards
        .get(usize::from(*page))
        .ok_or(Error::BadParams)?;
    Ok([BOARD_SEED, core::slice::from_ref(page), nonce])
}

/// 8 `InitPage` (rollup; a reporter): `[reporter (s,w), registry, payer
/// (w), target (w), system_program, magic_vault (w), magic_program]`, and
/// for an index state the index's `level_page (w)`. Data `kind u8, index
/// u32, nonce [8]`: kind 0 a token board page (`index` its number, below
/// 32), 1 a level board page (below 64), 2 the state of index `index`.
///
/// The account is made at `[seed, index, nonce]`, and the nonce, which the
/// reporter picks at random, goes into its parent in the same transaction:
/// the payer for a page, the index's level slot for a state. A reporter
/// rebuilding after a reset may append the old board PDA (readonly). Only
/// a missing page allows replacing its nonce. A state cannot be replaced
/// separately, as its token slots may still hold references to it.
pub fn init_page(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [reporter, registry, payer, target, _system, magic_vault, magic_program, rest @ ..] =
        accounts
    else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let kind = data.u8()?;
    let index = data.u32()?;
    let nonce = magicblock::read_nonce(data)?;
    data.end()?;
    let registry = load_registry(registry, program_id)?;
    require_reporter(registry, reporter)?;
    let payer_state = load_payer_mut(payer, program_id)?;
    let payer_bump = payer_state.bump;

    let index_bytes = index.to_le_bytes();
    let number = usize::try_from(index).map_err(|_| Error::BadParams)?;
    let (seed, index_seed, len, parent): (&[u8], &[u8], usize, &mut Nonce) = match kind {
        page_kind::TOKEN_BOARD if number < BOARD_PAGES => (
            BOARD_SEED,
            &index_bytes[..1],
            TokenBoard::LEN,
            &mut payer_state.boards[number],
        ),
        page_kind::LEVEL_BOARD if number < LEVEL_PAGES => (
            LEVELS_SEED,
            &index_bytes[..2],
            LevelBoard::LEN,
            &mut payer_state.levels[number],
        ),
        page_kind::INDEX_STATE if (1..=MAX_INDEX_ID).contains(&index) => {
            let [level_page, ..] = rest else {
                return Err(ProgramError::NotEnoughAccountKeys);
            };
            let slot = level_slot(level_page, payer_state, index, program_id)?;
            slot.index_id = index;
            (
                STATE_SEED,
                &index_bytes[..],
                IndexState::LEN,
                &mut slot.state_nonce,
            )
        }
        _ => return Err(Error::BadParams.into()),
    };
    if *parent != [0; 8] {
        let Some(old) = rest.first() else {
            return Err(KitError::AlreadyInitialized.into());
        };
        // Recompute from the parent we just locked. A stale RPC read, an
        // arbitrary empty account or a live page cannot authorize a reset.
        if kind == page_kind::INDEX_STATE
            || *parent == nonce
            || !old.owned_by(&pinocchio_system::ID)
            || old.data_len() != 0
            || *old.address()
                != Address::find_program_address(&[seed, index_seed, parent], program_id).0
        {
            return Err(KitError::AlreadyInitialized.into());
        }
    }
    let (address, bump) = Address::find_program_address(&[seed, index_seed, &nonce], program_id);
    if *target.address() != address {
        return Err(KitError::InvalidAccount.into());
    }
    let b = [bump];
    let target_seeds = seeds!(seed, index_seed, &nonce, &b);
    let target_signer = Signer::from(&target_seeds);
    if registry.rollup() {
        let pb = [payer_bump];
        let payer_seeds = seeds!(PAYER_SEED, &pb);
        magicblock::create_ephemeral(
            payer,
            target,
            magic_vault,
            magic_program,
            len as u32,
            &[Signer::from(&payer_seeds), target_signer],
        )?;
    } else {
        create_pda(reporter, target, len, program_id, &[target_signer])?;
    }
    let data = bytes_mut(target);
    match kind {
        page_kind::TOKEN_BOARD => init_header::<TokenBoard>(data, bump)?.page = index as u8,
        page_kind::LEVEL_BOARD => init_header::<LevelBoard>(data, bump)?.page = index as u16,
        _ => init_header::<IndexState>(data, bump)?.id = index,
    }
    *parent = nonce;
    Ok(())
}

/// A token board page, at the nonce `payer` (the program's payer account)
/// keeps for its number.
fn load_board_mut<'a>(
    view: &'a AccountView,
    payer: &AccountView,
    program_id: &Address,
) -> Result<&'a mut TokenBoard, ProgramError> {
    let payer = load_payer(payer, program_id)?;
    let page = cast::<TokenBoard>(bytes(view))?.page;
    load_mut::<TokenBoard, 3>(view, &board_seeds(payer, &page)?, program_id)
}

/// 9 `SetToken` (rollup; a reporter): `[reporter (s), registry, payer,
/// page (w)]`. Data `slot u8, mint [32]`.
///
/// A mint goes into an empty slot, or into a retired one that no index
/// state holds any more. The zero mint retires the slot instead: it keeps
/// its mint and last price, so an index that still holds the token values
/// it there, and it takes no more posts.
pub fn set_token(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [reporter, registry, payer, page, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let slot = data.u8()?;
    let mint = data.key()?;
    data.end()?;
    require_reporter(load_registry(registry, program_id)?, reporter)?;
    let board = load_board_mut(page, payer, program_id)?;
    let slot = board
        .slots
        .get_mut(usize::from(slot))
        .ok_or(Error::BadParams)?;
    if mint == [0; 32] {
        if slot.mint == [0; 32] {
            return Err(Error::BadParams.into());
        }
        slot.flags |= TOKEN_RETIRED;
        return Ok(());
    }
    if slot.mint != [0; 32] && (slot.flags & TOKEN_RETIRED == 0 || slot.refs != 0) {
        return Err(Error::SlotInUse.into());
    }
    *slot = TokenSlot {
        mint,
        ..TokenSlot::default()
    };
    Ok(())
}

/// Why a post is refused, if it is.
fn check_price(
    slot: &TokenSlot,
    price: u64,
    conf_bps: u16,
    publish_time: i64,
    now: i64,
) -> Result<(), Error> {
    if slot.mint == [0; 32] || slot.flags & TOKEN_RETIRED != 0 {
        return Err(Error::MintMismatch);
    }
    let value = i64::try_from(price).map_err(|_| Error::BadParams)?;
    if u64::from(conf_bps) > PRICE_CAPS.max_confidence_bps {
        return Err(Error::ConfidenceTooWide);
    }
    let previous = Slot {
        value: slot.price as i64,
        confidence: 0,
        publish_time: slot.publish_time,
        sequence: slot.seq,
    };
    // Confidence is posted in bps and was checked above.
    check_post(&previous, value, 0, publish_time, now, &PRICE_CAPS).map_err(|error| match error {
        KitError::StalePost => Error::StalePrice,
        KitError::MoveTooLarge => Error::PriceMoveTooLarge,
        _ => Error::BadParams,
    })
}

/// 10 `PostPrices` (rollup; a reporter): `[reporter (s), registry, payer,
/// page (w)]`. Data `count u8` (1 to 40), then `count` times `slot u8, price
/// u64, conf_bps u16, publish_time i64`.
///
/// Each post is checked on its own with the kit's `check_post`: a positive
/// price, confidence at most 2%, a publish time after the slot's last and
/// not in the future, and a move inside the cap. A post that fails is
/// skipped and the slot is flagged with the reason; the rest of the batch
/// still lands.
pub fn post_prices(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [reporter, registry, payer, page, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let count = usize::from(data.u8()?);
    if count == 0 || count > MAX_POSTS {
        return Err(Error::BadParams.into());
    }
    require_reporter(load_registry(registry, program_id)?, reporter)?;
    let board = load_board_mut(page, payer, program_id)?;
    let now = now()?;
    for _ in 0..count {
        let index = data.u8()?;
        let price = data.u64()?;
        let conf_bps = data.u16()?;
        let publish_time = data.i64()?;
        let slot = board
            .slots
            .get_mut(usize::from(index))
            .ok_or(Error::BadParams)?;
        match check_price(slot, price, conf_bps, publish_time, now) {
            Ok(()) => {
                slot.price = price;
                slot.conf_bps = conf_bps;
                slot.publish_time = publish_time;
                slot.seq += 1;
                slot.flags = 0;
            }
            Err(reason) => {
                slot.flags =
                    (slot.flags & TOKEN_RETIRED) | TOKEN_REJECTED | ((reason as u16 & 0xFF) << 8);
            }
        }
    }
    data.end()
}
