//! Account layouts. Every account starts with `disc [8], version u8,
//! bump u8`; all fields are at most 8-byte aligned and every struct is
//! padded by hand, so the layout is the same on the host and on SBF.
//!
//! | Account | Seeds | Where | Bytes |
//! | --- | --- | --- | --- |
//! | [`Registry`] | `"registry"` | Solana only, read in the rollup | 256 |
//! | [`IndexSpec`] | `"index", id u32` | Solana only, read in the rollup | 1,560 |
//! | [`Payer`] | `"payer"` | delegated | 784 |
//! | [`TokenBoard`] | `"board", page u8, nonce` | rollup only (ephemeral) | 9,616 |
//! | [`IndexState`] | `"state", id u32, nonce` | rollup only (ephemeral) | 1,464 |
//! | `LevelBoard` | `"levels", page u16, nonce` | rollup only (ephemeral) | 9,232 |
//!
//! Prices, base prices, drifted weights and levels are derived from
//! CoinGecko data and exist only in the rollup-only accounts, which cannot
//! be committed to Solana. The Solana accounts hold what Depthmark itself
//! decided: the rule and the weights.
//!
//! **Nonces.** Anyone who knows the address of an account the rollup is
//! about to create can block it for good by sending it lamports on Solana
//! first (rollup-kit's "Addresses nobody can block"). So each one ends with
//! a nonce the reporter picks at random in the transaction that makes it,
//! and that transaction writes the nonce into the account's parent: the
//! payer for the pages ([`Payer::boards`], [`Payer::levels`]), the index's
//! level slot for its state (`LevelSlot::state_nonce`), and the state for
//! its cranks ([`IndexState::cranks`]). Every reader derives the address
//! from the parent.

use rollup_kit::account::Layout;

pub use depthmark_reader::{
    page_of, slot_of, LevelBoard, LevelSlot, Nonce, Payer, BOARD_PAGES, FLAG_DEGRADED, FLAG_HALTED,
    LEVELS_SEED, LEVEL_PAGES, LEVEL_SCALE, PAYER_SEED, SLOTS_PER_PAGE,
};

pub const REGISTRY_SEED: &[u8] = b"registry";
pub const INDEX_SEED: &[u8] = b"index";
pub const BOARD_SEED: &[u8] = b"board";
pub const STATE_SEED: &[u8] = b"state";

/// `SetWeights` carries every mint and both weights of an index in one
/// transaction, 36 bytes a constituent. Signed and paid by the reporter,
/// with both compute budget instructions, 25 constituents make 1,196 bytes
/// of the 1,232 a packet holds. A 26th would fill a legacy transaction to
/// the last byte and not fit a version 0 one (`tests/runtime_spec.rs`).
pub const MAX_CONSTITUENTS: usize = 25;
pub const MIN_CONSTITUENTS: u8 = 5;
pub const MAX_RULE_LEN: usize = 510;
pub const TOKENS_PER_PAGE: usize = 150;
/// Board pages one index may draw its constituents from.
pub const MAX_PAGES: usize = 4;
/// Index ids start at 1 and live on the level pages the payer keeps a
/// nonce for.
pub const MAX_INDEX_ID: u32 = LEVEL_PAGES as u32 * SLOTS_PER_PAGE - 1;

/// Weights are in basis points on Solana...
pub const BPS: u32 = 10_000;
/// ...and in billionths in the rollup, where they drift with prices.
pub const WEIGHT_ONE: u32 = 1_000_000_000;
pub const WEIGHT_PER_BP: u32 = WEIGHT_ONE / BPS;
/// A new index starts at 1,000.
pub const BASE_LEVEL: u64 = 1_000 * LEVEL_SCALE;

/// `Registry.pause` bits.
pub const PAUSE_CREATE: u8 = 1;
/// Stops everything a reporter signs: weights, tokens, prices, reseeds.
pub const PAUSE_REPORTER: u8 = 2;
pub const PAUSE_ALL: u8 = PAUSE_CREATE | PAUSE_REPORTER;

/// `IndexSpec.status`.
pub mod status {
    /// Created, no weights yet.
    pub const DRAFT: u8 = 0;
    pub const ACTIVE: u8 = 1;
    /// Too few constituents at the last rebalance; the last weights stay.
    pub const SUSPENDED: u8 = 2;
    /// Final.
    pub const RETIRED: u8 = 3;
}

/// `IndexSpec.flags`: the last weights were set outside the weekly schedule.
pub const SPEC_EMERGENCY: u8 = 1;

/// `TokenSlot.flags`. The high byte holds the low byte of the error that
/// refused the last post.
pub const TOKEN_RETIRED: u16 = 1;
pub const TOKEN_REJECTED: u16 = 2;

/// `InitPage` kinds.
pub mod page_kind {
    pub const TOKEN_BOARD: u8 = 0;
    pub const LEVEL_BOARD: u8 = 1;
    pub const INDEX_STATE: u8 = 2;
}

/// `ScheduleCrank` kinds.
pub mod crank_kind {
    pub const UPDATE_LEVEL: u8 = 0;
    pub const ROLL: u8 = 1;
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct Registry {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub pause: u8,
    /// How many indices the relay publishes for one creator. A policy
    /// value the relay reads; the program does not count per creator.
    pub max_per_creator: u8,
    /// Indices created so far; the next one gets `index_count + 1`.
    pub index_count: u32,
    pub admin: [u8; 32],
    /// May pause, never unpause.
    pub guardian: [u8; 32],
    pub reporters: [[u8; 32]; 2],
    /// MagicBlock validator the payer is delegated to. All zero = local
    /// mode: no MagicBlock call is made.
    pub validator: [u8; 32],
    pub _reserved: [u8; 80],
}

impl Registry {
    pub fn rollup(&self) -> bool {
        self.validator != [0; 32]
    }
}

/// One constituent with the weights Depthmark chose, in basis points.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Constituent {
    pub mint: [u8; 32],
    /// Weight by sellable value.
    pub w_sell_bps: u16,
    /// Weight by market cap: the twin.
    pub w_cap_bps: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct IndexSpec {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub status: u8,
    /// Constituents in the current weights.
    pub n: u8,
    pub min_n: u8,
    pub top_n: u8,
    /// No sellable weight may exceed this.
    pub cap_bps: u16,
    pub id: u32,
    /// Raised by every accepted set of weights.
    pub epoch: u32,
    pub created_at: i64,
    pub rebalanced_at: i64,
    /// The price impact sellable value is measured at.
    pub impact_bps: u16,
    pub rule_len: u16,
    pub flags: u8,
    pub _pad: [u8; 3],
    pub creator: [u8; 32],
    /// Who paid the rent, and gets it back when the index is closed.
    pub payer: [u8; 32],
    /// UTF-8, zero padded.
    pub name: [u8; 32],
    /// The rule as canonical JSON, `rule_len` bytes, stored verbatim.
    pub rule: [u8; MAX_RULE_LEN],
    pub _pad2: [u8; 2],
    /// Sorted by mint.
    pub constituents: [Constituent; MAX_CONSTITUENTS],
    pub _tail: [u8; 4],
}

/// One token's posted price.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct TokenSlot {
    /// All zero = empty.
    pub mint: [u8; 32],
    /// 1e-12 dollars per whole token.
    pub price: u64,
    /// When the source observed the price, unix seconds.
    pub publish_time: i64,
    /// Accepted posts.
    pub seq: u64,
    pub conf_bps: u16,
    pub flags: u16,
    /// Index states that hold this slot. A slot in use keeps its mint.
    pub refs: u16,
    pub _pad: [u8; 2],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct TokenBoard {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    pub page: u8,
    pub _pad: [u8; 5],
    pub slots: [TokenSlot; TOKENS_PER_PAGE],
}

/// One constituent as the level computation needs it.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StateConstituent {
    /// The board slot must still hold this mint.
    pub mint: [u8; 32],
    /// The price at the last reseed or roll.
    pub base_price: u64,
    /// Weights at `base_price`, in billionths. Each column sums to
    /// exactly [`WEIGHT_ONE`].
    pub dw_sell: u32,
    pub dw_cap: u32,
    pub page: u8,
    pub slot: u8,
    pub _pad: [u8; 6],
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct IndexState {
    pub disc: [u8; 8],
    pub version: u8,
    pub bump: u8,
    /// 0 until the first reseed.
    pub n: u8,
    pub _pad: u8,
    /// The spec epoch these weights came from.
    pub epoch: u32,
    /// The levels at `base_time`.
    pub base_level: u64,
    pub base_cap_level: u64,
    pub base_time: i64,
    pub id: u32,
    /// A price older than this is stale for this index.
    pub max_age_s: u16,
    pub _pad2: [u8; 2],
    /// The nonce of the index's last scheduled crank of each kind
    /// (`crank_kind`), the tail of its seed; zeros: none scheduled.
    pub cranks: [Nonce; 2],
    pub c: [StateConstituent; MAX_CONSTITUENTS],
}

unsafe impl Layout for Registry {
    const DISC: [u8; 8] = *b"DMREGIST";
}
unsafe impl Layout for IndexSpec {
    const DISC: [u8; 8] = *b"DMINDEXS";
}
unsafe impl Layout for TokenBoard {
    const DISC: [u8; 8] = *b"DMTOKENS";
}
unsafe impl Layout for IndexState {
    const DISC: [u8; 8] = *b"DMSTATE_";
}

const _: () = {
    assert!(size_of::<Registry>() == 256);
    assert!(size_of::<Constituent>() == 36);
    assert!(size_of::<IndexSpec>() == 1_560);
    assert!(size_of::<Payer>() == 784);
    assert!(size_of::<TokenSlot>() == 64);
    assert!(size_of::<TokenBoard>() == 9_616);
    assert!(size_of::<StateConstituent>() == 56);
    assert!(size_of::<IndexState>() == 1_464);
    assert!(size_of::<LevelBoard>() == 9_232);
    // An account created by CPI and written in the same instruction.
    assert!(size_of::<TokenBoard>() <= 10_240);
};
