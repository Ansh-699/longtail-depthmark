//! The registry (roles, pause, the mode switch) and the delegated payer.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use pinocchio_system::instructions::Transfer;
use rollup_kit::{
    account::{
        bytes_mut, create_pda, init_header, load, load_mut, require_upgrade_authority, Layout,
    },
    magicblock::{self, DelegationTail},
    seeds, Error as KitError, Reader,
};

use crate::{error::Error, state::*};

pub fn load_registry<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a Registry, ProgramError> {
    load::<Registry, 1>(view, &[REGISTRY_SEED], program_id, false)
}

pub fn is_admin(registry: &Registry, signer: &AccountView) -> bool {
    signer.is_signer() && signer.address().to_bytes() == registry.admin
}

/// A reporter's signature, while reporters are not paused.
pub fn require_reporter(registry: &Registry, signer: &AccountView) -> ProgramResult {
    let key = signer.address().to_bytes();
    // An unset reporter slot is all zeros and must not match anything.
    if !signer.is_signer() || key == [0; 32] || !registry.reporters.contains(&key) {
        return Err(Error::Unauthorized.into());
    }
    if registry.pause & PAUSE_REPORTER != 0 {
        return Err(Error::Paused.into());
    }
    Ok(())
}

/// The program's payer, read only: the nonces of the pages it sponsored.
pub fn load_payer<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a Payer, ProgramError> {
    load::<Payer, 1>(view, &[PAYER_SEED], program_id, false)
}

/// The program's payer, writable.
pub fn load_payer_mut<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a mut Payer, ProgramError> {
    load_mut::<Payer, 1>(view, &[PAYER_SEED], program_id)
}

/// The payer's bump, after checking the account is the program's payer and
/// writable.
pub fn payer_bump(payer: &AccountView, program_id: &Address) -> Result<u8, ProgramError> {
    Ok(load_payer_mut(payer, program_id)?.bump)
}

/// 0 `InitRegistry` (Solana; once, by the program's upgrade authority):
/// `[admin (s,w), registry (w), system_program, program_data]`. Data
/// `validator [32]` (zero = local mode), `guardian [32]`, `reporter0 [32]`,
/// `reporter1 [32]`, `max_per_creator u8`.
///
/// The admin must be the upgrade authority recorded in `program_data`, the
/// program's ProgramData account: otherwise anyone could init a fresh
/// deploy first and own the registry.
pub fn init_registry(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, registry, _system, program_data, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    require_upgrade_authority(program_id, program_data, admin)?;
    let validator = data.key()?;
    let guardian = data.key()?;
    let reporters = [data.key()?, data.key()?];
    let max_per_creator = data.u8()?;
    data.end()?;
    let (address, bump) = Address::find_program_address(&[REGISTRY_SEED], program_id);
    if *registry.address() != address {
        return Err(KitError::InvalidAccount.into());
    }
    let b = [bump];
    create_pda(
        admin,
        registry,
        Registry::LEN,
        program_id,
        &[Signer::from(&seeds!(REGISTRY_SEED, &b))],
    )?;
    let state = init_header::<Registry>(bytes_mut(registry), bump)?;
    state.admin = admin.address().to_bytes();
    state.guardian = guardian;
    state.reporters = reporters;
    state.validator = validator;
    state.max_per_creator = max_per_creator;
    Ok(())
}

/// 1 `SetRoles` (Solana; the admin): `[admin (s), registry (w)]`. Data
/// `new_admin [32]` (zero keeps the admin), `guardian [32]`, `reporter0
/// [32]`, `reporter1 [32]`, `max_per_creator u8`. The validator cannot be
/// changed: it decides where the accounts live.
pub fn set_roles(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, registry, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let new_admin = data.key()?;
    let guardian = data.key()?;
    let reporters = [data.key()?, data.key()?];
    let max_per_creator = data.u8()?;
    data.end()?;
    let state = load_mut::<Registry, 1>(registry, &[REGISTRY_SEED], program_id)?;
    if !is_admin(state, admin) {
        return Err(Error::Unauthorized.into());
    }
    if new_admin != [0; 32] {
        state.admin = new_admin;
    }
    state.guardian = guardian;
    state.reporters = reporters;
    state.max_per_creator = max_per_creator;
    Ok(())
}

/// 2 `SetPause` (Solana; the admin or the guardian): `[signer (s), registry
/// (w)]`. Data `flags u8` (1 creating indices, 2 everything a reporter
/// signs). The admin sets any flags; the guardian can only add.
pub fn set_pause(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [signer, registry, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let flags = data.u8()?;
    data.end()?;
    let state = load_mut::<Registry, 1>(registry, &[REGISTRY_SEED], program_id)?;
    if flags & !PAUSE_ALL != 0 {
        return Err(Error::BadParams.into());
    }
    let guardian = signer.is_signer()
        && state.guardian != [0; 32]
        && signer.address().to_bytes() == state.guardian;
    // The guardian may not clear a flag that is set.
    if !(is_admin(state, signer) || (guardian && flags & state.pause == state.pause)) {
        return Err(Error::Unauthorized.into());
    }
    state.pause = flags;
    Ok(())
}

/// 3 `InitPayer` (Solana; the admin): `[admin (s,w), registry, payer (w),
/// system_program]`, then in rollup mode one delegation tail for the payer.
/// Data `lamports u64`: what the payer takes into the rollup to sponsor
/// rollup-only accounts and cranks. It starts with no page nonces.
pub fn init_payer(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [admin, registry, payer, system, tail @ ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let lamports = data.u64()?;
    data.end()?;
    let registry = load_registry(registry, program_id)?;
    if !is_admin(registry, admin) {
        return Err(Error::Unauthorized.into());
    }
    let (address, bump) = Address::find_program_address(&[PAYER_SEED], program_id);
    if *payer.address() != address {
        return Err(KitError::InvalidAccount.into());
    }
    let b = [bump];
    let payer_seeds = seeds!(PAYER_SEED, &b);
    let signer = Signer::from(&payer_seeds);
    create_pda(
        admin,
        payer,
        Payer::LEN,
        program_id,
        core::slice::from_ref(&signer),
    )?;
    init_header::<Payer>(bytes_mut(payer), bump)?;
    if lamports > 0 {
        Transfer {
            from: admin,
            to: payer,
            lamports,
        }
        .invoke()?;
    }
    if registry.rollup() {
        magicblock::delegate(
            program_id,
            payer,
            &[PAYER_SEED],
            &signer,
            admin,
            system,
            &DelegationTail::parse(tail)?,
            &Address::new_from_array(registry.validator),
        )?;
    }
    Ok(())
}
