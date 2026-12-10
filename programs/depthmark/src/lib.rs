//! Depthmark: sector indices weighted by sellable value, next to their
//! cap-weighted twins.
//!
//! Solana holds what Depthmark decided: the rule each index was published
//! from and the weights chosen for it (`Registry`, `IndexSpec`). The rollup
//! holds everything derived from market data, in accounts that cannot be
//! committed: token prices, base prices, drifted weights and the levels
//! themselves. A reporter posts token prices; levels are computed from them
//! by `UpdateLevel`, which anyone, usually a crank, may call.
//!
//! **Modes.** `Registry.validator` picks the mode at `InitRegistry`. All
//! zeros is local mode: nothing is delegated, the rollup-only accounts are
//! ordinary program accounts and no MagicBlock call is made, so LiteSVM
//! runs every instruction. Every check runs in both modes.
//!
//! Layouts are in [`state`], instructions in [`registry`], [`spec`],
//! [`board`] and [`level`].
#![no_std]

pinocchio::nostd_panic_handler!();

use pinocchio::{error::ProgramError, AccountView, Address, ProgramResult};
use rollup_kit::{magicblock, Reader};

pub mod board;
pub mod error;
pub mod kit_gaps;
pub mod level;
pub mod registry;
pub mod spec;
pub mod state;

pub use error::Error;

include!(concat!(env!("OUT_DIR"), "/program_id.rs"));

/// First data byte. Opcodes stay below 196: the undelegate callback's
/// discriminator starts with that byte and is routed before dispatch.
pub mod opcode {
    pub const INIT_REGISTRY: u8 = 0;
    pub const SET_ROLES: u8 = 1;
    pub const SET_PAUSE: u8 = 2;
    pub const INIT_PAYER: u8 = 3;
    pub const CREATE_INDEX: u8 = 4;
    pub const SET_WEIGHTS: u8 = 5;
    pub const RETIRE_INDEX: u8 = 6;
    pub const CLOSE_INDEX: u8 = 7;
    pub const INIT_PAGE: u8 = 8;
    pub const SET_TOKEN: u8 = 9;
    pub const POST_PRICES: u8 = 10;
    pub const RESEED: u8 = 11;
    pub const UPDATE_LEVEL: u8 = 12;
    pub const ROLL: u8 = 13;
    pub const SCHEDULE_CRANK: u8 = 14;
    pub const CLOSE_STATE: u8 = 15;
    pub const CANCEL_CRANK: u8 = 16;
}

pub fn process_instruction(
    program_id: &Address,
    accounts: &mut [AccountView],
    data: &[u8],
) -> ProgramResult {
    if program_id != &ID {
        return Err(ProgramError::IncorrectProgramId);
    }
    let accounts: &[AccountView] = accounts;
    // The payer is delegated: if the delegation program ever hands it back,
    // this is the call it makes.
    if data.starts_with(&magicblock::EXTERNAL_UNDELEGATE_DISCRIMINATOR) {
        return magicblock::external_undelegate(program_id, accounts, data);
    }
    let (&tag, rest) = data.split_first().ok_or(Error::InvalidInstruction)?;
    let data = &mut Reader(rest);
    use opcode::*;
    match tag {
        INIT_REGISTRY => registry::init_registry(program_id, accounts, data),
        SET_ROLES => registry::set_roles(program_id, accounts, data),
        SET_PAUSE => registry::set_pause(program_id, accounts, data),
        INIT_PAYER => registry::init_payer(program_id, accounts, data),
        CREATE_INDEX => spec::create_index(program_id, accounts, data),
        SET_WEIGHTS => spec::set_weights(program_id, accounts, data),
        RETIRE_INDEX => spec::retire_index(program_id, accounts),
        CLOSE_INDEX => spec::close_index(program_id, accounts),
        INIT_PAGE => board::init_page(program_id, accounts, data),
        SET_TOKEN => board::set_token(program_id, accounts, data),
        POST_PRICES => board::post_prices(program_id, accounts, data),
        RESEED => level::reseed(program_id, accounts, data),
        UPDATE_LEVEL => level::update_level(program_id, accounts),
        ROLL => level::roll(program_id, accounts),
        SCHEDULE_CRANK => level::schedule_crank(program_id, accounts, data),
        CLOSE_STATE => level::close_state(program_id, accounts),
        CANCEL_CRANK => level::cancel_crank(program_id, accounts),
        _ => Err(Error::InvalidInstruction.into()),
    }
}

#[cfg(feature = "bpf-entrypoint")]
mod entrypoint {
    use pinocchio::{no_allocator, program_entrypoint, AccountView, Address, ProgramResult};

    program_entrypoint!(process_instruction);
    // The official rollup crate links `alloc`; nothing this program calls
    // allocates.
    no_allocator!();

    fn process_instruction(
        program_id: &Address,
        accounts: &mut [AccountView],
        data: &[u8],
    ) -> ProgramResult {
        crate::process_instruction(program_id, accounts, data)
    }
}
