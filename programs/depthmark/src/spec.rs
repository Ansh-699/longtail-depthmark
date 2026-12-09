//! Index specs: the rule a creator published and the weights Depthmark
//! chose for it. Solana only; the rollup reads them.

use pinocchio::{cpi::Signer, error::ProgramError, AccountView, Address, ProgramResult};
use rollup_kit::{
    account::Layout,
    account::{
        bytes, bytes_mut, cast, close_account, create_pda, init_header, load, load_mut, now,
    },
    seeds, Error as KitError, Reader,
};

use crate::{
    error::Error,
    registry::{is_admin, load_registry, require_reporter},
    state::*,
};

pub const MIN_IMPACT_BPS: u16 = 50;
pub const MAX_IMPACT_BPS: u16 = 500;
/// Scheduled weights are at least this far apart.
pub const REBALANCE_INTERVAL: i64 = 6 * 24 * 3_600;
/// `SetWeights` flag: outside the schedule (a dead token, a rug).
pub const WEIGHTS_EMERGENCY: u8 = 1;

/// The spec at `view`, whatever its id.
pub fn load_spec<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a IndexSpec, ProgramError> {
    let id = cast::<IndexSpec>(bytes(view))?.id;
    load::<IndexSpec, 2>(view, &[INDEX_SEED, &id.to_le_bytes()], program_id, false)
}

fn load_spec_mut<'a>(
    view: &'a AccountView,
    program_id: &Address,
) -> Result<&'a mut IndexSpec, ProgramError> {
    let id = cast::<IndexSpec>(bytes(view))?.id;
    load_mut::<IndexSpec, 2>(view, &[INDEX_SEED, &id.to_le_bytes()], program_id)
}

/// 4 `CreateIndex` (Solana): `[payer (s,w), creator (s), registry (w), spec
/// (w), system_program]`. Data `min_n u8, top_n u8, cap_bps u16, impact_bps
/// u16, name [32], rule_len u16, rule [rule_len]`.
///
/// The spec is `["index", registry.index_count + 1]`. The rule is stored
/// as sent; only the numbers are checked: `5 <= min_n <= top_n <= 25`,
/// `cap_bps * min_n >= 10,000` so every allowed size can reach 100% under
/// the cap, `50 <= impact_bps <= 500`. A new index is a draft until its
/// first weights.
pub fn create_index(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [payer, creator, registry, spec, _system, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let min_n = data.u8()?;
    let top_n = data.u8()?;
    let cap_bps = data.u16()?;
    let impact_bps = data.u16()?;
    let name = data.array::<32>()?;
    let rule_len = usize::from(data.u16()?);
    if rule_len > MAX_RULE_LEN {
        return Err(Error::RuleTooLong.into());
    }
    let rule = data.slice(rule_len)?;
    data.end()?;
    if !payer.is_signer() || !creator.is_signer() {
        return Err(ProgramError::MissingRequiredSignature);
    }
    let registry = load_mut::<Registry, 1>(registry, &[REGISTRY_SEED], program_id)?;
    if registry.pause & PAUSE_CREATE != 0 {
        return Err(Error::Paused.into());
    }
    if min_n < MIN_CONSTITUENTS {
        return Err(Error::TooFewConstituents.into());
    }
    if min_n > top_n
        || usize::from(top_n) > MAX_CONSTITUENTS
        || u32::from(cap_bps) > BPS
        || u32::from(cap_bps) * u32::from(min_n) < BPS
        || !(MIN_IMPACT_BPS..=MAX_IMPACT_BPS).contains(&impact_bps)
        || rule_len == 0
        || name[0] == 0
    {
        return Err(Error::BadParams.into());
    }
    let id = registry.index_count + 1;
    if id > MAX_INDEX_ID {
        return Err(Error::BadParams.into());
    }
    let id_bytes = id.to_le_bytes();
    let (address, bump) = Address::find_program_address(&[INDEX_SEED, &id_bytes], program_id);
    if *spec.address() != address {
        return Err(KitError::InvalidAccount.into());
    }
    let b = [bump];
    create_pda(
        payer,
        spec,
        IndexSpec::LEN,
        program_id,
        &[Signer::from(&seeds!(INDEX_SEED, &id_bytes, &b))],
    )?;
    let state = init_header::<IndexSpec>(bytes_mut(spec), bump)?;
    state.status = status::DRAFT;
    state.min_n = min_n;
    state.top_n = top_n;
    state.cap_bps = cap_bps;
    state.id = id;
    state.created_at = now()?;
    state.impact_bps = impact_bps;
    state.rule_len = rule_len as u16;
    state.creator = creator.address().to_bytes();
    state.payer = payer.address().to_bytes();
    state.name = name;
    state.rule[..rule_len].copy_from_slice(rule);
    registry.index_count = id;
    Ok(())
}

/// 5 `SetWeights` (Solana; a reporter): `[reporter (s), registry, spec
/// (w)]`. Data `epoch u32, flags u8 (1 emergency), n u8`, then `n` times
/// `mint [32], w_sell_bps u16, w_cap_bps u16`.
///
/// `epoch` must be the spec's epoch plus one, so a weight set is applied
/// once. Scheduled weights are at least 6 days apart; the emergency flag
/// lifts that and is recorded. With `min_n <= n <= top_n` the set must be
/// sorted by mint without repeats, every sellable weight between 1 bp and
/// the cap, and each column must sum to exactly 10,000; the index is then
/// active at the new epoch. With `n < min_n` the index is suspended
/// instead: nothing but the status changes, and its last weights stay on
/// record.
pub fn set_weights(
    program_id: &Address,
    accounts: &[AccountView],
    data: &mut Reader,
) -> ProgramResult {
    let [reporter, registry, spec, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let epoch = data.u32()?;
    let flags = data.u8()?;
    let n = data.u8()?;
    require_reporter(load_registry(registry, program_id)?, reporter)?;
    let state = load_spec_mut(spec, program_id)?;
    if state.status == status::RETIRED {
        return Err(Error::IndexNotActive.into());
    }
    if flags & !WEIGHTS_EMERGENCY != 0 || n > state.top_n {
        return Err(Error::BadParams.into());
    }
    if state.epoch.checked_add(1) != Some(epoch) {
        return Err(Error::EpochMismatch.into());
    }
    let now = now()?;
    if state.epoch != 0
        && flags & WEIGHTS_EMERGENCY == 0
        && now.saturating_sub(state.rebalanced_at) < REBALANCE_INTERVAL
    {
        return Err(Error::RebalanceTooSoon.into());
    }
    if n < state.min_n {
        // The entries must still be there, so the data is what it says.
        data.slice(usize::from(n) * size_of::<Constituent>())?;
        data.end()?;
        state.status = status::SUSPENDED;
        return Ok(());
    }

    // Written as read: a refusal below reverts the whole instruction.
    let (mut sum_sell, mut sum_cap) = (0u32, 0u32);
    let mut previous = [0u8; 32];
    for slot in state.constituents.iter_mut().take(usize::from(n)) {
        let mint = data.key()?;
        let w_sell_bps = data.u16()?;
        let w_cap_bps = data.u16()?;
        // Strictly rising: sorted, no repeats, and never the zero address.
        if mint <= previous || w_sell_bps == 0 {
            return Err(Error::BadParams.into());
        }
        if w_sell_bps > state.cap_bps {
            return Err(Error::WeightAboveCap.into());
        }
        sum_sell += u32::from(w_sell_bps);
        sum_cap += u32::from(w_cap_bps);
        previous = mint;
        *slot = Constituent {
            mint,
            w_sell_bps,
            w_cap_bps,
        };
    }
    data.end()?;
    if sum_sell != BPS || sum_cap != BPS {
        return Err(Error::WeightsSum.into());
    }
    for slot in state.constituents.iter_mut().skip(usize::from(n)) {
        *slot = Constituent {
            mint: [0; 32],
            w_sell_bps: 0,
            w_cap_bps: 0,
        };
    }
    state.n = n;
    state.epoch = epoch;
    state.status = status::ACTIVE;
    state.rebalanced_at = now;
    state.flags = flags & WEIGHTS_EMERGENCY;
    Ok(())
}

/// The creator of the spec or the registry's admin.
fn require_owner(registry: &Registry, spec: &IndexSpec, signer: &AccountView) -> ProgramResult {
    let creator = signer.is_signer() && signer.address().to_bytes() == spec.creator;
    if creator || is_admin(registry, signer) {
        Ok(())
    } else {
        Err(Error::Unauthorized.into())
    }
}

/// 6 `RetireIndex` (Solana; the creator or the admin): `[signer (s),
/// registry, spec (w)]`. Final: a retired index takes no weights and its
/// level stops.
pub fn retire_index(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [signer, registry, spec, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_spec_mut(spec, program_id)?;
    require_owner(load_registry(registry, program_id)?, state, signer)?;
    if state.status == status::RETIRED {
        return Err(Error::IndexNotActive.into());
    }
    state.status = status::RETIRED;
    Ok(())
}

/// 7 `CloseIndex` (Solana; the creator or the admin): `[signer (s),
/// registry, spec (w), payer (w)]`. Closes a retired spec; the rent goes
/// back to whoever paid it.
pub fn close_index(program_id: &Address, accounts: &[AccountView]) -> ProgramResult {
    let [signer, registry, spec, payer, ..] = accounts else {
        return Err(ProgramError::NotEnoughAccountKeys);
    };
    let state = load_spec_mut(spec, program_id)?;
    require_owner(load_registry(registry, program_id)?, state, signer)?;
    if state.status != status::RETIRED {
        return Err(Error::NotRetired.into());
    }
    if payer.address().to_bytes() != state.payer {
        return Err(KitError::InvalidAccount.into());
    }
    close_account(spec, payer)
}
