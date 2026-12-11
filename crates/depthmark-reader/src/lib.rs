//! Reads a Depthmark index level from inside another rollup program.
//!
//! ```ignore
//! let level = depthmark_reader::read(board, payer, &DEPTHMARK_ID, index_id, now, 30, 200)?;
//! // level.level is the sellable-weighted level, 1e6 per index point.
//! ```
//!
//! The level board is a rollup-only account, so the consumer runs in the
//! same rollup. Its address ends with a nonce the program's payer keeps
//! (`["levels", page, nonce]`), so a consumer passes the payer too and the
//! page is checked against the payer's nonce. This crate also holds the
//! board's and the payer's layouts, which the Depthmark program itself
//! uses: there is one definition of each.
#![no_std]

use pinocchio::{error::ProgramError, AccountView, Address};
use rollup_kit::account::{bytes, cast, check_pda, Layout};

/// A level board page is the PDA `["levels", page u16 LE, nonce]`, the
/// nonce the one [`Payer::levels`] keeps for that page.
pub const LEVELS_SEED: &[u8] = b"levels";
pub const SLOTS_PER_PAGE: u32 = 128;
/// Levels carry six decimals: an index starts at 1,000.000000.
pub const LEVEL_SCALE: u64 = 1_000_000;

/// The program's delegated fee payer is the PDA `["payer"]`.
pub const PAYER_SEED: &[u8] = b"payer";
/// Token board pages the payer keeps a nonce for: pages `0..32`.
pub const BOARD_PAGES: usize = 32;
/// Level board pages the payer keeps a nonce for: pages `0..64`, so index
/// ids up to `64 * 128 - 1`.
pub const LEVEL_PAGES: usize = 64;

/// More than 10% of the index's weight has no fresh price.
pub const FLAG_DEGRADED: u8 = 1;
/// More than 30% has none, or too few constituents are live. A halted slot
/// keeps its last level and publish time.
pub const FLAG_HALTED: u8 = 2;

/// 8 bytes a creator picks at random, the last seed of an account the
/// rollup creates; all zeros means "not made yet".
pub type Nonce = [u8; 8];

/// One index's published level. 72 bytes.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct LevelSlot {
    /// 0 for a slot nobody made a state for.
    pub index_id: u32,
    /// The weight epoch the level was computed under.
    pub epoch: u32,
    /// Sellable-weighted level.
    pub level: u64,
    /// The cap-weighted twin.
    pub cap_level: u64,
    /// Five-minute time-weighted average of `level`.
    pub ema_level: u64,
    /// The oldest price that went into the level, unix seconds.
    pub publish_time: i64,
    /// When the level was last written.
    pub updated_at: i64,
    /// Levels written so far.
    pub seq: u64,
    /// Weighted confidence of the prices; a stale price counts as 10,000.
    pub conf_bps: u16,
    /// Weight without a fresh price.
    pub stale_bps: u16,
    /// Constituents with a fresh price, of `n`.
    pub live: u8,
    pub n: u8,
    pub flags: u8,
    /// The nonce the index's state was made at, `["state", id, nonce]`.
    pub state_nonce: Nonce,
    pub _pad: u8,
}

/// 128 level slots. Index `id` lives in page `id / 128`, slot `id % 128`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LevelBoard {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub page: u16,
    pub _pad: [u8; 4],
    pub slots: [LevelSlot; SLOTS_PER_PAGE as usize],
}

/// The program's fee payer in the rollup: it sponsors the rollup-only
/// accounts and the cranks, and keeps the nonce each page was made at, so
/// nobody can know a page's address before the page exists.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Payer {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub _pad: [u8; 6],
    /// Token board page `p` is `["board", p, boards[p]]`; zeros: not made.
    pub boards: [Nonce; BOARD_PAGES],
    /// Level board page `p` is `["levels", p, levels[p]]`; zeros: not made.
    pub levels: [Nonce; LEVEL_PAGES],
}

unsafe impl Layout for LevelBoard {
    const DISC: [u8; 8] = *b"DMLEVELS";
}
unsafe impl Layout for Payer {
    const DISC: [u8; 8] = *b"DMPAYER_";
}

const _: () = {
    assert!(core::mem::size_of::<LevelSlot>() == 72);
    assert!(core::mem::size_of::<LevelBoard>() == 9_232);
    assert!(core::mem::size_of::<Payer>() == 784);
};

/// The page that holds an index's level.
pub const fn page_of(index_id: u32) -> u32 {
    index_id / SLOTS_PER_PAGE
}

/// The slot of an index within its page.
pub const fn slot_of(index_id: u32) -> usize {
    (index_id % SLOTS_PER_PAGE) as usize
}

/// A level that passed every check.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Level {
    pub level: u64,
    /// Five-minute average.
    pub ema: u64,
    pub conf_bps: u16,
    pub publish_time: i64,
}

/// Why a level was not returned. Codes sit in `0x7D00..`, apart from the
/// kit's (`0x6B00..`) and the Depthmark program's (`0x7000..`).
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Not an account of the Depthmark program, not a level board, not the
    /// page the program's payer names, or the payer is not the program's.
    NotALevelBoard = 0x7D00,
    /// A level board, but not the page this index lives in.
    WrongPage = 0x7D01,
    /// The index has no published level.
    UnknownIndex = 0x7D02,
    Halted = 0x7D03,
    /// The oldest price in the level is older than the caller accepts.
    Stale = 0x7D04,
    ConfidenceTooWide = 0x7D05,
}

impl From<Error> for ProgramError {
    fn from(error: Error) -> Self {
        ProgramError::Custom(error as u32)
    }
}

/// The level of `index_id`, if `board` is its page of the Depthmark program
/// `program_id`, at the nonce `payer` (the program's payer) keeps for it,
/// and the level is live, at most `max_age_s` old and no less certain than
/// `max_conf_bps`.
pub fn read(
    board: &AccountView,
    payer: &AccountView,
    program_id: &Address,
    index_id: u32,
    now: i64,
    max_age_s: u32,
    max_conf_bps: u16,
) -> Result<Level, Error> {
    if !board.owned_by(program_id) || !payer.owned_by(program_id) {
        return Err(Error::NotALevelBoard);
    }
    let page = cast::<LevelBoard>(bytes(board)).map_err(|_| Error::NotALevelBoard)?;
    if u32::from(page.page) != page_of(index_id) {
        return Err(Error::WrongPage);
    }
    let nonces = cast::<Payer>(bytes(payer)).map_err(|_| Error::NotALevelBoard)?;
    check_pda(payer, &[PAYER_SEED], program_id).map_err(|_| Error::NotALevelBoard)?;
    let nonce = nonces
        .levels
        .get(usize::from(page.page))
        .ok_or(Error::NotALevelBoard)?;
    check_pda(
        board,
        &[LEVELS_SEED, &page.page.to_le_bytes(), nonce],
        program_id,
    )
    .map_err(|_| Error::NotALevelBoard)?;
    let slot = &page.slots[slot_of(index_id)];
    if slot.index_id != index_id || slot.seq == 0 {
        return Err(Error::UnknownIndex);
    }
    if slot.flags & FLAG_HALTED != 0 {
        return Err(Error::Halted);
    }
    if now.saturating_sub(slot.publish_time) > i64::from(max_age_s) {
        return Err(Error::Stale);
    }
    if slot.conf_bps > max_conf_bps {
        return Err(Error::ConfidenceTooWide);
    }
    Ok(Level {
        level: slot.level,
        ema: slot.ema_level,
        conf_bps: slot.conf_bps,
        publish_time: slot.publish_time,
    })
}
