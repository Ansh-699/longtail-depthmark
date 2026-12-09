//! The program's own errors, `0x7000..`. The kit's are `0x6B00..=0x6BFF`
//! and the reader crate's `0x7D00..`.

use pinocchio::error::ProgramError;

#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidInstruction = 0x7000,
    /// The signer does not hold the role the instruction needs.
    Unauthorized = 0x7001,
    Paused = 0x7002,
    RuleTooLong = 0x7003,
    /// A parameter is outside its bounds.
    BadParams = 0x7004,
    /// A weight column does not sum to exactly 10,000.
    WeightsSum = 0x7005,
    WeightAboveCap = 0x7006,
    /// An index needs at least 5 constituents.
    TooFewConstituents = 0x7007,
    /// Less than 6 days since the last weights, and not an emergency.
    RebalanceTooSoon = 0x7008,
    /// Weights for an epoch other than the next one, a reseed of a state
    /// that already holds the spec's weights, or a level asked of a state
    /// that does not hold them yet.
    EpochMismatch = 0x7009,
    /// A board slot does not hold the mint the index expects there.
    MintMismatch = 0x700A,
    /// A price is missing, too old, or not newer than the one before it.
    StalePrice = 0x700B,
    PriceMoveTooLarge = 0x700C,
    ConfidenceTooWide = 0x700D,
    /// Less than 24 hours since the last reseed or roll.
    RollTooSoon = 0x700E,
    IndexNotActive = 0x700F,
    /// The index must be retired first.
    NotRetired = 0x7010,
    /// A board slot that holds a token must be retired before it is reused.
    SlotInUse = 0x7011,
    /// A board page the index draws from was not passed.
    MissingPage = 0x7012,
}

impl From<Error> for ProgramError {
    fn from(error: Error) -> Self {
        ProgramError::Custom(error as u32)
    }
}
