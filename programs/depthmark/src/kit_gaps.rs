//! What rollup-kit lacks, kept here until the kit has it.

use pinocchio::{cpi::Signer, AccountView, ProgramResult};
use rollup_kit::{magicblock, per::crank, Error as KitError};

/// The kit's `crank::schedule` and `schedule_runs`, with a start slot.
///
/// The kit's helpers always send `start_slot` 0. Hydra starts a crank's
/// next run at `start_slot` and moves it on by `interval_slots` after each
/// run that succeeds, so a crank created that way on a rollup at slot `S`
/// first runs about `S / interval_slots` times back to back, one a slot,
/// before it keeps its period. Seen on the local rollup on 10 Dec 2026: a
/// 20-slot crank created at slot 177 ran at slots 177 to 186, then 200.
///
/// Same checks as the kit's helpers: the vault, the Magic and Hydra
/// programs and the crank's address. `remaining` 0 is forever.
#[allow(clippy::too_many_arguments)]
pub fn schedule_crank_at(
    sponsor: &AccountView,
    crank: &AccountView,
    vault: &AccountView,
    magic_program: &AccountView,
    hydra_program: &AccountView,
    seed: [u8; 32],
    authority: [u8; 32],
    start_slot: u64,
    interval_slots: u64,
    remaining: u64,
    instruction: crank::ScheduledIx,
    signers: &[Signer],
) -> ProgramResult {
    if *vault.address() != magicblock::EPHEMERAL_VAULT_ID
        || *magic_program.address() != magicblock::MAGIC_PROGRAM_ID
        || *hydra_program.address() != crank::HYDRA_EPHEMERAL_PROGRAM_ID
        || *crank.address() != crank::crank_address(sponsor.address(), &seed)
    {
        return Err(KitError::MagicBlockInvalidAccount.into());
    }
    crank::ephemeral::create::<{ crank::SCHEDULE_DATA_MAX }>(
        sponsor,
        crank,
        vault,
        magic_program,
        &crank::CreateArgs {
            seed,
            authority,
            start_slot,
            interval_slots,
            remaining,
            priority_tip: 0,
            cu_limit: 0,
            scheduled: &[instruction],
        },
        signers,
    )
}
