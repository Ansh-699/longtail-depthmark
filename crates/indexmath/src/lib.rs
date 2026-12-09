//! Depthmark's off-chain maths. Pure functions, no I/O.
//!
//! * [`depth`]: sellable value, the dollars a token's seasoned pools would
//!   pay before the price falls by a set impact.
//! * [`weights`]: capped integer weights that sum to exactly 10,000 bps,
//!   and the page metrics built on them.
//! * [`rules`]: the index rule language and its canonical JSON form.

pub mod depth;
pub mod rules;
pub mod weights;

/// The most constituents an index can hold. `SetWeights` carries every
/// mint and both weights in one transaction; 25 is what fits a 1,232-byte
/// packet next to the compute budget instructions.
pub const MAX_CONSTITUENTS: usize = 25;
/// The fewest constituents an index may be defined with.
pub const MIN_CONSTITUENTS: usize = 5;
/// Weights are in basis points and sum to this.
pub const BPS: u32 = 10_000;
