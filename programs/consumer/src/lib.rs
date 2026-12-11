//! A consumer of Depthmark levels, for the tests: the smallest program that
//! imports `depthmark-reader`. It returns the level it read as return data
//! and fails with the reader's error when the reader refuses.
//!
//! `[level_page, payer]` (Depthmark's payer, which keeps the page's nonce),
//! data `depthmark_program [32], index_id u32, max_age_s u32, max_conf_bps
//! u16`. Returns `level u64, ema u64, conf_bps u16,
//! publish_time i64` (26 bytes, little-endian).
#![no_std]

pinocchio::nostd_panic_handler!();

use pinocchio::{
    cpi::set_return_data,
    error::ProgramError,
    sysvars::{clock::Clock, Sysvar},
    AccountView, Address, ProgramResult,
};

pub fn process_instruction(
    _program_id: &Address,
    accounts: &mut [AccountView],
    data: &[u8],
) -> ProgramResult {
    let [board, payer, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let Ok(data) = <&[u8; 42]>::try_from(data) else {
        return Err(ProgramError::InvalidInstructionData);
    };
    let word = |at: usize| u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    let mut program = [0u8; 32];
    program.copy_from_slice(&data[..32]);
    let level = depthmark_reader::read(
        board,
        payer,
        &Address::new_from_array(program),
        word(32),
        Clock::get()?.unix_timestamp,
        word(36),
        u16::from_le_bytes([data[40], data[41]]),
    )?;
    let mut out = [0u8; 26];
    out[0..8].copy_from_slice(&level.level.to_le_bytes());
    out[8..16].copy_from_slice(&level.ema.to_le_bytes());
    out[16..18].copy_from_slice(&level.conf_bps.to_le_bytes());
    out[18..26].copy_from_slice(&level.publish_time.to_le_bytes());
    set_return_data(&out);
    Ok(())
}

#[cfg(feature = "bpf-entrypoint")]
mod entrypoint {
    use pinocchio::{no_allocator, program_entrypoint, AccountView, Address, ProgramResult};

    program_entrypoint!(process_instruction);
    no_allocator!();

    fn process_instruction(
        program_id: &Address,
        accounts: &mut [AccountView],
        data: &[u8],
    ) -> ProgramResult {
        crate::process_instruction(program_id, accounts, data)
    }
}
