#!/usr/bin/env python3
"""One-line mutations of the program and the reader. Each drops a check or
flips a rule; the runtime tests must notice.

    python3 scripts/mutants.py            # every mutant
    python3 scripts/mutants.py 12 40      # only these numbers
    python3 scripts/mutants.py --list

For each mutant: apply it, rebuild both programs for SBF, run the LiteSVM
suites (the property test only if the faster ones pass), restore the file.
A mutant that no test fails on is a SURVIVOR and is printed at the end.
Run it with a clean working tree: it edits source files in place.
"""
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
P = "programs/depthmark/src/"
READER = "crates/depthmark-reader/src/lib.rs"

# (file, text in the file exactly once, replacement, what the mutant does)
MUTANTS = [
    # --- registry.rs ---
    (P + "registry.rs", "    signer.is_signer() && signer.address().to_bytes() == registry.admin", "    signer.address().to_bytes() == registry.admin", "admin needs no signature"),
    (P + "registry.rs", "if !signer.is_signer() || key == [0; 32] || !registry.reporters.contains(&key) {", "if key == [0; 32] || !registry.reporters.contains(&key) {", "reporter needs no signature"),
    (P + "registry.rs", "if !signer.is_signer() || key == [0; 32] || !registry.reporters.contains(&key) {", "if !signer.is_signer() || !registry.reporters.contains(&key) {", "the zero address is a reporter"),
    (P + "registry.rs", "if !signer.is_signer() || key == [0; 32] || !registry.reporters.contains(&key) {", "if !signer.is_signer() || key == [0; 32] {", "anyone who signs is a reporter"),
    (P + "registry.rs", "if registry.pause & PAUSE_REPORTER != 0 {", "if false {", "reporter pause ignored"),
    (P + "registry.rs", "    if !admin.is_signer() {\n        return Err(ProgramError::MissingRequiredSignature);\n    }\n    let (address, bump) = Address::find_program_address(&[REGISTRY_SEED], program_id);", "    let (address, bump) = Address::find_program_address(&[REGISTRY_SEED], program_id);", "InitRegistry without the admin's signature"),
    (P + "registry.rs", "    if *registry.address() != address {", "    if false {", "InitRegistry at any address"),
    (P + "registry.rs", "    let max_per_creator = data.u8()?;\n    data.end()?;\n    if !admin.is_signer() {", "    let max_per_creator = data.u8()?;\n    if !admin.is_signer() {", "InitRegistry accepts trailing data"),
    (P + "registry.rs", "    if !is_admin(state, admin) {\n        return Err(Error::Unauthorized.into());\n    }\n    if new_admin != [0; 32] {", "    if new_admin != [0; 32] {", "anyone sets roles"),
    (P + "registry.rs", "    if new_admin != [0; 32] {\n        state.admin = new_admin;\n    }", "    state.admin = new_admin;", "the zero address replaces the admin"),
    (P + "registry.rs", "    if flags & !PAUSE_ALL != 0 {", "    if false {", "unknown pause flags accepted"),
    (P + "registry.rs", "        && state.guardian != [0; 32]\n", "", "the zero address is the guardian"),
    (P + "registry.rs", "(guardian && flags & state.pause == state.pause)", "guardian", "the guardian can unpause"),
    (P + "registry.rs", "    if !(is_admin(state, signer) || (guardian && flags & state.pause == state.pause)) {", "    if !(is_admin(state, signer) || guardian || true) {", "anyone pauses"),
    (P + "registry.rs", "    let registry = load_registry(registry, program_id)?;\n    if !is_admin(registry, admin) {\n        return Err(Error::Unauthorized.into());\n    }", "    let registry = load_registry(registry, program_id)?;", "anyone creates the payer"),
    (P + "registry.rs", "    if *payer.address() != address {", "    if false {", "InitPayer at any address"),
    (P + "registry.rs", "    if registry.rollup() {\n        magicblock::delegate(", "    if false {\n        magicblock::delegate(", "the payer is never delegated"),
    (P + "registry.rs", "    if lamports > 0 {\n        Transfer {", "    if false {\n        Transfer {", "the payer is not funded"),
    # --- spec.rs ---
    (P + "spec.rs", "    if rule_len > MAX_RULE_LEN {\n        return Err(Error::RuleTooLong.into());\n    }\n", "", "rule length unchecked"),
    (P + "spec.rs", "    let rule = data.slice(rule_len)?;\n    data.end()?;", "    let rule = data.slice(rule_len)?;", "CreateIndex accepts trailing data"),
    (P + "spec.rs", "if !payer.is_signer() || !creator.is_signer() {", "if !payer.is_signer() {", "an index in someone else's name"),
    (P + "spec.rs", "if registry.pause & PAUSE_CREATE != 0 {", "if false {", "create pause ignored"),
    (P + "spec.rs", "    if min_n < MIN_CONSTITUENTS {", "    if false {", "fewer than five constituents allowed"),
    (P + "spec.rs", "    if min_n > top_n\n        || ", "    if ", "min above top allowed"),
    (P + "spec.rs", "        || usize::from(top_n) > MAX_CONSTITUENTS\n", "", "more than 25 constituents allowed"),
    (P + "spec.rs", "        || u32::from(cap_bps) > BPS\n", "", "cap above 100% allowed"),
    (P + "spec.rs", "        || u32::from(cap_bps) * u32::from(min_n) < BPS\n", "", "a cap that cannot reach 100% allowed"),
    (P + "spec.rs", "        || !(MIN_IMPACT_BPS..=MAX_IMPACT_BPS).contains(&impact_bps)\n", "", "impact unchecked"),
    (P + "spec.rs", "        || rule_len == 0\n", "", "empty rule allowed"),
    (P + "spec.rs", "        || name[0] == 0\n", "", "empty name allowed"),
    (P + "spec.rs", "    if id > MAX_INDEX_ID {", "    if false {", "index ids past the level pages"),
    (P + "spec.rs", "    if *spec.address() != address {\n        return Err(KitError::InvalidAccount.into());\n    }\n    let b = [bump];", "    let b = [bump];", "CreateIndex at any address"),
    (P + "spec.rs", "    registry.index_count = id;", "", "the index counter does not advance"),
    (P + "spec.rs", "    let n = data.u8()?;\n    require_reporter(load_registry(registry, program_id)?, reporter)?;", "    let n = data.u8()?;", "anyone sets weights"),
    (P + "spec.rs", "    if state.status == status::RETIRED {\n        return Err(Error::IndexNotActive.into());\n    }\n    if flags & !WEIGHTS_EMERGENCY", "    if flags & !WEIGHTS_EMERGENCY", "weights for a retired index"),
    (P + "spec.rs", "    if flags & !WEIGHTS_EMERGENCY != 0 || n > state.top_n {", "    if n > state.top_n {", "unknown weight flags accepted"),
    (P + "spec.rs", "    if flags & !WEIGHTS_EMERGENCY != 0 || n > state.top_n {", "    if flags & !WEIGHTS_EMERGENCY != 0 {", "more constituents than the index allows"),
    (P + "spec.rs", "    if state.epoch.checked_add(1) != Some(epoch) {", "    if false {", "weights for any epoch"),
    (P + "spec.rs", "    if state.epoch != 0\n        && flags & WEIGHTS_EMERGENCY == 0\n        && now.saturating_sub(state.rebalanced_at) < REBALANCE_INTERVAL\n    {", "    if false {", "weights at any time"),
    (P + "spec.rs", "        && now.saturating_sub(state.rebalanced_at) < REBALANCE_INTERVAL\n", "        && now.saturating_sub(state.rebalanced_at) <= REBALANCE_INTERVAL\n", "six days exactly is too soon"),
    (P + "spec.rs", "        && flags & WEIGHTS_EMERGENCY == 0\n", "", "an emergency does not lift the wait"),
    (P + "spec.rs", "        data.slice(usize::from(n) * size_of::<Constituent>())?;\n        data.end()?;\n", "", "a suspension with malformed data"),
    (P + "spec.rs", "        state.status = status::SUSPENDED;", "        state.status = status::ACTIVE;", "too few constituents keep the index active"),
    (P + "spec.rs", "        if mint <= previous || w_sell_bps == 0 {", "        if mint < previous || w_sell_bps == 0 {", "a mint twice"),
    (P + "spec.rs", "        if mint <= previous || w_sell_bps == 0 {", "        if w_sell_bps == 0 {", "unsorted mints"),
    (P + "spec.rs", "        if mint <= previous || w_sell_bps == 0 {", "        if mint <= previous {", "a zero sellable weight"),
    (P + "spec.rs", "        if w_sell_bps > state.cap_bps {", "        if false {", "weights above the cap"),
    (P + "spec.rs", "        if w_sell_bps > state.cap_bps {", "        if w_sell_bps >= state.cap_bps {", "a weight at the cap refused"),
    (P + "spec.rs", "    data.end()?;\n    if sum_sell != BPS || sum_cap != BPS {", "    if sum_sell != BPS || sum_cap != BPS {", "SetWeights accepts trailing data"),
    (P + "spec.rs", "    if sum_sell != BPS || sum_cap != BPS {", "    if sum_cap != BPS {", "sellable weights need not sum to 100%"),
    (P + "spec.rs", "    if sum_sell != BPS || sum_cap != BPS {", "    if sum_sell != BPS {", "cap weights need not sum to 100%"),
    (P + "spec.rs", "    state.epoch = epoch;\n", "", "the epoch does not advance"),
    (P + "spec.rs", "    state.rebalanced_at = now;\n", "", "the rebalance time is not recorded"),
    (P + "spec.rs", "    state.flags = flags & WEIGHTS_EMERGENCY;", "    state.flags = 0;", "an emergency is not recorded"),
    (P + "spec.rs", "    let creator = signer.is_signer() && signer.address().to_bytes() == spec.creator;", "    let creator = signer.address().to_bytes() == spec.creator;", "the creator needs no signature"),
    (P + "spec.rs", "    if creator || is_admin(registry, signer) {", "    if creator {", "the admin cannot retire"),
    (P + "spec.rs", "    if creator || is_admin(registry, signer) {", "    if is_admin(registry, signer) {", "the creator cannot retire"),
    (P + "spec.rs", "    if creator || is_admin(registry, signer) {", "    if true {", "anyone retires or closes an index"),
    (P + "spec.rs", "    if state.status == status::RETIRED {\n        return Err(Error::IndexNotActive.into());\n    }\n    state.status = status::RETIRED;", "    state.status = status::RETIRED;", "retiring twice"),
    (P + "spec.rs", "    if state.status != status::RETIRED {\n        return Err(Error::NotRetired.into());\n    }\n    if payer.address()", "    if payer.address()", "closing a live index"),
    (P + "spec.rs", "    if payer.address().to_bytes() != state.payer {", "    if false {", "the rent goes to anyone"),
    # --- board.rs ---
    (P + "board.rs", "        if accounts.len() > MAX_PAGE_ACCOUNTS {\n            return Err(Error::BadParams.into());\n        }\n", "", "any number of pages"),
    (P + "board.rs", "            if numbers[..i].contains(&page) {\n                return Err(Error::BadParams.into());\n            }\n", "", "a page given twice"),
    (P + "board.rs", "            let seeds: [&[u8]; 2] = [BOARD_SEED, &[page]];\n            if writable {", "            let seeds: [&[u8]; 2] = [BOARD_SEED, &[page]];\n            if false {", "read-only pages where they are written"),
    (P + "board.rs", "    let index = data.u32()?;\n    data.end()?;\n    let registry = load_registry(registry, program_id)?;\n    require_reporter(registry, reporter)?;", "    let index = data.u32()?;\n    data.end()?;\n    let registry = load_registry(registry, program_id)?;", "anyone creates pages"),
    (P + "board.rs", "    let index = data.u32()?;\n    data.end()?;\n    let registry", "    let index = data.u32()?;\n    let registry", "InitPage accepts trailing data"),
    (P + "board.rs", "page_kind::TOKEN_BOARD if index <= u32::from(u8::MAX) => {", "page_kind::TOKEN_BOARD => {", "token page numbers past 255"),
    (P + "board.rs", "page_kind::LEVEL_BOARD if index <= u32::from(u16::MAX) => {", "page_kind::LEVEL_BOARD => {", "level page numbers past 65,535"),
    (P + "board.rs", "page_kind::INDEX_STATE if (1..=MAX_INDEX_ID).contains(&index) => {", "page_kind::INDEX_STATE => {", "a state for index 0 or past the range"),
    (P + "board.rs", "    if *target.address() != address {", "    if false {", "InitPage at any address"),
    (P + "board.rs", "    let mint = data.key()?;\n    data.end()?;\n    require_reporter(load_registry(registry, program_id)?, reporter)?;", "    let mint = data.key()?;\n    data.end()?;", "anyone names tokens"),
    (P + "board.rs", "        if slot.mint == [0; 32] {\n            return Err(Error::BadParams.into());\n        }\n", "", "retiring an empty slot"),
    (P + "board.rs", "        slot.flags |= TOKEN_RETIRED;", "", "retiring does nothing"),
    (P + "board.rs", "(slot.flags & TOKEN_RETIRED == 0 || slot.refs != 0)", "(slot.flags & TOKEN_RETIRED == 0)", "a held slot given to another token"),
    (P + "board.rs", "(slot.flags & TOKEN_RETIRED == 0 || slot.refs != 0)", "(slot.refs != 0)", "a live slot overwritten"),
    (P + "board.rs", "    if slot.mint == [0; 32] || slot.flags & TOKEN_RETIRED != 0 {\n        return Err(Error::MintMismatch);\n    }", "    if slot.mint == [0; 32] {\n        return Err(Error::MintMismatch);\n    }", "a retired slot takes posts"),
    (P + "board.rs", "    if slot.mint == [0; 32] || slot.flags & TOKEN_RETIRED != 0 {\n        return Err(Error::MintMismatch);\n    }", "    if slot.flags & TOKEN_RETIRED != 0 {\n        return Err(Error::MintMismatch);\n    }", "an empty slot takes posts"),
    (P + "board.rs", "    if u64::from(conf_bps) > PRICE_CAPS.max_confidence_bps {", "    if false {", "any confidence accepted"),
    (P + "board.rs", "    if u64::from(conf_bps) > PRICE_CAPS.max_confidence_bps {", "    if u64::from(conf_bps) >= PRICE_CAPS.max_confidence_bps {", "confidence at the limit refused"),
    (P + "board.rs", "check_post(&previous, value, 0, publish_time, now, &PRICE_CAPS).map_err(", "Ok::<(), KitError>(()).map_err(", "the kit's post check skipped"),
    (P + "board.rs", "    move_base_bps: 50,", "    move_base_bps: 51,", "a looser move cap"),
    (P + "board.rs", "    move_max_bps: 1_000,", "    move_max_bps: 1_001,", "a looser largest move"),
    (P + "board.rs", "    max_future_seconds: 2,", "    max_future_seconds: 3,", "posts further from the future"),
    (P + "board.rs", "    if count == 0 || count > MAX_POSTS {", "    if count > MAX_POSTS {", "an empty batch"),
    (P + "board.rs", "    if count == 0 || count > MAX_POSTS {", "    if count == 0 {", "a batch over 40"),
    (P + "board.rs", "        return Err(Error::BadParams.into());\n    }\n    require_reporter(load_registry(registry, program_id)?, reporter)?;\n    let board = load_board_mut(page, program_id)?;\n    let now = now()?;", "        return Err(Error::BadParams.into());\n    }\n    let board = load_board_mut(page, program_id)?;\n    let now = now()?;", "anyone posts prices"),
    (P + "board.rs", "                slot.seq += 1;\n                slot.flags = 0;", "                slot.seq += 1;", "a good post does not clear the flag"),
    (P + "board.rs", "                slot.flags =\n                    (slot.flags & TOKEN_RETIRED) | TOKEN_REJECTED | ((reason as u16 & 0xFF) << 8);", "", "a refused post is not flagged"),
    (P + "board.rs", "        }\n    }\n    data.end()\n}", "        }\n    }\n    Ok(())\n}", "PostPrices accepts trailing data"),
    # --- level.rs ---
    (P + "level.rs", "    weights[largest] += WEIGHT_ONE - total;", "", "the rounding remainder is dropped"),
    (P + "level.rs", "token.flags & TOKEN_RETIRED == 0 && now.saturating_sub(token.publish_time) <= max_age_s;", "now.saturating_sub(token.publish_time) <= max_age_s;", "a retired token counts as fresh"),
    (P + "level.rs", "token.flags & TOKEN_RETIRED == 0 && now.saturating_sub(token.publish_time) <= max_age_s;", "token.flags & TOKEN_RETIRED == 0 && now.saturating_sub(token.publish_time) < max_age_s;", "a price at the age limit is stale"),
    (P + "level.rs", "token.flags & TOKEN_RETIRED == 0 && now.saturating_sub(token.publish_time) <= max_age_s;", "token.flags & TOKEN_RETIRED == 0;", "prices never go stale"),
    (P + "level.rs", "            self.conf += sell * u128::from(BPS);", "", "a stale price adds no uncertainty"),
    (P + "level.rs", "            self.oldest = self.oldest.min(token.publish_time);", "            self.oldest = self.oldest.max(token.publish_time);", "the publish time is the newest price"),
    (P + "level.rs", "        if self.stale > DEGRADED_ABOVE {", "        if self.stale >= DEGRADED_ABOVE {", "10% stale already degrades"),
    (P + "level.rs", "        if self.stale > HALTED_ABOVE || self.live < min_n {", "        if self.stale >= HALTED_ABOVE || self.live < min_n {", "30% stale already halts"),
    (P + "level.rs", "        if self.stale > HALTED_ABOVE || self.live < min_n {", "        if self.live < min_n {", "stale weight never halts"),
    (P + "level.rs", "        if self.stale > HALTED_ABOVE || self.live < min_n {", "        if self.stale > HALTED_ABOVE {", "too few live constituents never halt"),
    (P + "level.rs", "        if self.stale > HALTED_ABOVE || self.live < min_n {", "        if self.stale > HALTED_ABOVE || self.live <= min_n {", "exactly the minimum live halts"),
    (P + "level.rs", "fn require_live(spec: &IndexSpec, state: &IndexState) -> ProgramResult {\n    if spec.id != state.id {\n        return Err(KitError::InvalidAccount.into());\n    }", "fn require_live(spec: &IndexSpec, state: &IndexState) -> ProgramResult {", "a level under another index's spec"),
    (P + "level.rs", "    if spec.status != status::ACTIVE {\n        return Err(Error::IndexNotActive.into());\n    }\n    if state.n == 0 || state.epoch != spec.epoch {", "    if state.n == 0 || state.epoch != spec.epoch {", "levels for an index that is not active"),
    (P + "level.rs", "    if state.n == 0 || state.epoch != spec.epoch {", "    if state.n == 0 {", "levels under weights the spec replaced"),
    (P + "level.rs", "        if token.mint != constituent.mint {\n            return Err(Error::MintMismatch.into());\n        }\n        *r = totals.add(", "        *r = totals.add(", "a level from another token's price"),
    (P + "level.rs", "    if slot.flags & FLAG_HALTED != 0 {\n        return Ok(());\n    }", "", "a halted level is published"),
    (P + "level.rs", "    slot.ema_level = if slot.seq == 0 {", "    slot.ema_level = if false {", "the average starts from zero"),
    (P + "level.rs", "    slot.publish_time = totals.oldest;", "    slot.publish_time = now;", "the publish time is the update time"),
    (P + "level.rs", "    slot.seq += 1;\n    Ok(())\n}", "    Ok(())\n}", "the sequence does not advance"),
    (P + "level.rs", "    let step = gap * i128::from(elapsed) / (i128::from(EMA_SECONDS) + i128::from(elapsed));", "    let step = gap * i128::from(elapsed) / i128::from(EMA_SECONDS);", "another averaging rule"),
    (P + "level.rs", "    let n = usize::from(data.u8()?);\n    require_reporter(load_registry(registry, program_id)?, reporter)?;\n    let spec = load_spec(spec, program_id)?;\n    let state = load_state_mut(state, program_id)?;\n    if spec.id != state.id {", "    let n = usize::from(data.u8()?);\n    let spec = load_spec(spec, program_id)?;\n    let state = load_state_mut(state, program_id)?;\n    if spec.id != state.id {", "anyone reseeds"),
    (P + "level.rs", "    let state = load_state_mut(state, program_id)?;\n    if spec.id != state.id {\n        return Err(KitError::InvalidAccount.into());\n    }\n    if spec.status != status::ACTIVE {\n        return Err(Error::IndexNotActive.into());\n    }\n    if n != usize::from(spec.n) {", "    let state = load_state_mut(state, program_id)?;\n    if spec.status != status::ACTIVE {\n        return Err(Error::IndexNotActive.into());\n    }\n    if n != usize::from(spec.n) {", "a reseed from another index's spec"),
    (P + "level.rs", "    if spec.status != status::ACTIVE {\n        return Err(Error::IndexNotActive.into());\n    }\n    if n != usize::from(spec.n) {", "    if n != usize::from(spec.n) {", "a reseed of an index that is not active"),
    (P + "level.rs", "    if n != usize::from(spec.n) {\n        return Err(Error::BadParams.into());\n    }", "    if n > usize::from(spec.n) {\n        return Err(Error::BadParams.into());\n    }", "a reseed with fewer constituents than the spec"),
    (P + "level.rs", "        if state.epoch >= spec.epoch {", "        if state.epoch > spec.epoch {", "the same weights loaded twice"),
    (P + "level.rs", "        if resume_level != 0 || resume_cap_level != 0 {\n            return Err(Error::BadParams.into());\n        }\n", "", "a live index restated"),
    (P + "level.rs", "        let old = value(state, &pages, now, &mut ratios)?;\n        for constituent in state.c.iter().take(usize::from(state.n)) {\n            pages.count(constituent.page, constituent.slot, false)?;\n        }", "        let old = value(state, &pages, now, &mut ratios)?;", "old slots are never let go"),
    (P + "level.rs", "            scaled(state.base_level, old.sell)?,\n            scaled(state.base_cap_level, old.cap)?,\n        )\n    } else {", "            state.base_level,\n            state.base_cap_level,\n        )\n    } else {", "a rebalance keeps the old base instead of the level"),
    (P + "level.rs", "        let or_base = |level: u64| if level == 0 { BASE_LEVEL } else { level };", "        let or_base = |_level: u64| BASE_LEVEL;", "a resume level is ignored"),
    (P + "level.rs", "            if used_count == MAX_PAGES {\n                return Err(Error::BadParams.into());\n            }\n", "            if used_count == MAX_PAGES {\n                continue;\n            }\n", "constituents on more than four pages"),
    (P + "level.rs", "        if token.mint != chosen.mint {\n            return Err(Error::MintMismatch.into());\n        }\n        if token.flags & TOKEN_RETIRED != 0", "        if token.flags & TOKEN_RETIRED != 0", "a constituent priced from another token's slot"),
    (P + "level.rs", "        if token.flags & TOKEN_RETIRED != 0\n            || token.price == 0\n", "        if token.price == 0\n", "a retired token enters an index"),
    (P + "level.rs", "            || now.saturating_sub(token.publish_time) > i64::from(max_age_s)\n", "", "a stale price becomes a base price"),
    (P + "level.rs", "            || now.saturating_sub(token.publish_time) > i64::from(max_age_s)\n", "            || now.saturating_sub(token.publish_time) >= i64::from(max_age_s)\n", "a price at the age limit refused at reseed"),
    (P + "level.rs", "        pages.count(page, index, true)?;\n", "", "new slots are not held"),
    (P + "level.rs", "    data.end()?;\n    state.n = n as u8;", "    state.n = n as u8;", "Reseed accepts trailing data"),
    (P + "level.rs", "    state.epoch = spec.epoch;\n    state.base_level = base_level;", "    state.base_level = base_level;", "the state's epoch does not advance"),
    (P + "level.rs", "    state.base_time = now;\n    state.max_age_s = max_age_s;", "    state.max_age_s = max_age_s;", "a reseed does not restart the roll clock"),
    (P + "level.rs", "        age @ MIN_MAX_AGE_S..=MAX_MAX_AGE_S => age,", "        age => age,", "any price age accepted"),
    (P + "level.rs", "    if now.saturating_sub(state.base_time) < ROLL_INTERVAL {", "    if false {", "a roll at any time"),
    (P + "level.rs", "    if totals.live != state.n {\n        return Err(Error::StalePrice.into());\n    }", "", "a roll on stale prices"),
    (P + "level.rs", "    drift(&mut cap[..n], &ratios[..n], totals.cap)?;", "", "cap weights do not drift"),
    (P + "level.rs", "    drift(&mut sell[..n], &ratios[..n], totals.sell)?;", "", "sellable weights do not drift"),
    (P + "level.rs", "        constituent.base_price = pages.slot(constituent.page, constituent.slot)?.price;", "", "a roll keeps the old base prices"),
    (P + "level.rs", "    state.base_level = scaled(state.base_level, totals.sell)?;\n    state.base_cap_level = scaled(state.base_cap_level, totals.cap)?;\n    state.base_time = now;", "    state.base_level = scaled(state.base_level, totals.sell)?;\n    state.base_cap_level = scaled(state.base_cap_level, totals.cap)?;", "a roll does not restart its clock"),
    (P + "level.rs", "    let registry = load_registry(registry, program_id)?;\n    require_reporter(registry, reporter)?;\n    let spec = load_spec(spec_view, program_id)?;", "    let registry = load_registry(registry, program_id)?;\n    let spec = load_spec(spec_view, program_id)?;", "anyone schedules cranks"),
    (P + "level.rs", "    let nonce = data.u32()?;\n    data.end()?;", "    let nonce = data.u32()?;", "ScheduleCrank accepts trailing data"),
    (P + "level.rs", "    let state = load_state(state_view, program_id)?;\n    require_live(spec, state)?;\n    let page = page_of(state.id) as u16;", "    let state = load_state(state_view, program_id)?;\n    let page = page_of(state.id) as u16;", "a crank for an index that is not live"),
    (P + "level.rs", "    if interval_slots == 0 {\n        return Err(Error::BadParams.into());\n    }\n", "", "a crank with no interval"),
    (P + "level.rs", "        if !pages.has(constituent.page) {\n            return Err(Error::MissingPage.into());\n        }\n", "", "a crank without the index's pages"),
    (P + "level.rs", "    if pages.len() != distinct {\n        return Err(Error::BadParams.into());\n    }\n", "", "a crank with extra pages"),
    (P + "level.rs", "        crank_kind::ROLL => (opcode::ROLL, true),", "        crank_kind::ROLL => (opcode::ROLL, false),", "the roll crank cannot write the state"),
    (P + "level.rs", "        crank_kind::UPDATE_LEVEL => (opcode::UPDATE_LEVEL, false),", "        crank_kind::UPDATE_LEVEL => (opcode::ROLL, false),", "the update crank schedules a roll"),
    (P + "level.rs", "    let start_slot = Clock::get()?\n        .slot\n        .checked_add(interval_slots)\n        .ok_or_else(overflow)?;", "    let start_slot = 0;", "a new crank is due from slot 0"),
    (P + "level.rs", "        .checked_add(interval_slots)\n        .ok_or_else(overflow)?;", "        .wrapping_add(interval_slots);", "a first run past the last slot wraps"),
    (P + "level.rs", "        payer.address().to_bytes(),\n        start_slot,", "        reporter.address().to_bytes(),\n        start_slot,", "a wallet is the crank's authority"),
    (P + "level.rs", "        payer.address().to_bytes(),\n        start_slot,", "        [0; 32],\n        start_slot,", "a crank nobody can cancel"),
    # The vault, Magic, Hydra and crank-address checks of ScheduleCrank are
    # in kit_gaps.rs (the kit's helper cannot set a start slot).
    (P + "kit_gaps.rs", "    if *vault.address() != magicblock::EPHEMERAL_VAULT_ID\n        || *magic_program", "    if *magic_program", "a crank with any vault"),
    (P + "kit_gaps.rs", "        || *magic_program.address() != magicblock::MAGIC_PROGRAM_ID\n", "", "a crank with any Magic program"),
    (P + "kit_gaps.rs", "        || *hydra_program.address() != crank::HYDRA_EPHEMERAL_PROGRAM_ID\n", "", "a crank with any Hydra"),
    (P + "kit_gaps.rs", "        || *crank.address() != crank::crank_address(sponsor.address(), &seed)\n", "", "a crank at any address"),
    (P + "kit_gaps.rs", "            remaining,\n            priority_tip: 0,", "            remaining: 0,\n            priority_tip: 0,", "every crank runs forever"),
    # --- level.rs: CancelCrank ---
    (P + "level.rs", "    require_reporter(registry, reporter)?;\n    let payer_bump = payer_bump(payer, program_id)?;\n    if *magic_vault", "    let payer_bump = payer_bump(payer, program_id)?;\n    if *magic_vault", "anyone cancels a crank"),
    (P + "level.rs", "    if *magic_vault.address() != magicblock::EPHEMERAL_VAULT_ID\n        || *magic_program", "    if *magic_program", "CancelCrank with any vault"),
    (P + "level.rs", "        || *magic_program.address() != magicblock::MAGIC_PROGRAM_ID\n        || *hydra_program", "        || *hydra_program", "CancelCrank with any Magic program"),
    (P + "level.rs", "        || *hydra_program.address() != crank::HYDRA_EPHEMERAL_PROGRAM_ID\n    {\n        return Err(KitError::MagicBlockInvalidAccount.into());\n    }\n    if !registry.rollup()", "    {\n        return Err(KitError::MagicBlockInvalidAccount.into());\n    }\n    if !registry.rollup()", "CancelCrank with any Hydra"),
    (P + "level.rs", "    if !registry.rollup() {\n        return Ok(());\n    }\n    let pb = [payer_bump];\n    let payer_seeds = seeds!(PAYER_SEED, &pb);\n    // Hydra checks", "    let pb = [payer_bump];\n    let payer_seeds = seeds!(PAYER_SEED, &pb);\n    // Hydra checks", "CancelCrank calls Hydra in local mode"),
    (P + "level.rs", "    let registry = load_registry(registry, program_id)?;\n    require_reporter(registry, reporter)?;\n    let state = load_state_mut(state_view, program_id)?;", "    let registry = load_registry(registry, program_id)?;\n    let state = load_state_mut(state_view, program_id)?;", "anyone closes a state"),
    (P + "level.rs", "        if spec.id != id {\n            return Err(KitError::InvalidAccount.into());\n        }\n        if spec.status != status::RETIRED {", "        if spec.status != status::RETIRED {", "a state closed under another index's spec"),
    (P + "level.rs", "        if spec.status != status::RETIRED {\n            return Err(Error::NotRetired.into());\n        }", "", "the state of a live index closed"),
    (P + "level.rs", "        if *spec.address() != address || !spec.is_data_empty() {", "        if false {", "a state closed against any missing spec"),
    (P + "level.rs", "    let pages = Pages::load(page_views, program_id, true)?;\n    for constituent in state.c.iter().take(usize::from(state.n)) {\n        pages.count(constituent.page, constituent.slot, false)?;\n    }", "", "a closed state keeps its slots"),
    (P + "level.rs", "    *slot = LevelSlot::default();\n", "", "a closed index keeps its level"),
    (P + "lib.rs", "    if data.starts_with(&magicblock::EXTERNAL_UNDELEGATE_DISCRIMINATOR) {\n        return magicblock::external_undelegate(program_id, accounts, data);\n    }\n", "", "the undelegate callback is not routed"),
    # --- the reader crate ---
    (READER, "    if !board.owned_by(program_id) {\n        return Err(Error::NotALevelBoard);\n    }\n", "", "reader: any owner"),
    (READER, "    if u32::from(page.page) != page_of(index_id) {\n        return Err(Error::WrongPage);\n    }\n", "", "reader: any page"),
    (READER, "    check_pda(board, &[LEVELS_SEED, &page.page.to_le_bytes()], program_id)\n        .map_err(|_| Error::NotALevelBoard)?;\n", "", "reader: any address"),
    (READER, "    if slot.index_id != index_id || slot.seq == 0 {", "    if slot.seq == 0 {", "reader: another index's slot"),
    (READER, "    if slot.index_id != index_id || slot.seq == 0 {", "    if slot.index_id != index_id {", "reader: a slot never published"),
    (READER, "    if slot.flags & FLAG_HALTED != 0 {\n        return Err(Error::Halted);\n    }\n", "", "reader: a halted level"),
    (READER, "    if now.saturating_sub(slot.publish_time) > i64::from(max_age_s) {\n        return Err(Error::Stale);\n    }\n", "", "reader: any age"),
    (READER, "    if now.saturating_sub(slot.publish_time) > i64::from(max_age_s) {", "    if now.saturating_sub(slot.publish_time) >= i64::from(max_age_s) {", "reader: a level at the age limit refused"),
    (READER, "    if slot.conf_bps > max_conf_bps {\n        return Err(Error::ConfidenceTooWide);\n    }\n", "", "reader: any confidence"),
    (READER, "    if slot.conf_bps > max_conf_bps {", "    if slot.conf_bps >= max_conf_bps {", "reader: confidence at the limit refused"),
    (READER, "        ema: slot.ema_level,", "        ema: slot.level,", "reader: the level in place of the average"),
]

FAST = ["runtime_spec", "runtime_prices", "runtime_level", "runtime_rebalance", "runtime_reader", "runtime_rollup"]
SLOW = ["runtime_property", "runtime_cu"]


def run(command):
    return subprocess.run(command, cwd=ROOT, capture_output=True, text=True)


def build():
    for manifest in ["programs/depthmark/Cargo.toml", "programs/consumer/Cargo.toml"]:
        result = run(["cargo", "build-sbf", "--manifest-path", manifest, "--features", "bpf-entrypoint", "--sbf-out-dir", "target/deploy"])
        if result.returncode != 0:
            return False
    return True


def tests(names):
    command = ["cargo", "test", "-p", "depthmark", "--features", "runtime-tests"]
    for name in names:
        command += ["--test", name]
    result = run(command)
    if result.returncode == 0:
        return None
    failed = [line.split()[1] for line in result.stdout.splitlines() if line.startswith("test ") and line.endswith("FAILED")]
    return failed or ["(did not compile)"]


def main():
    arguments = sys.argv[1:]
    for file, old, _, what in MUTANTS:
        count = (ROOT / file).read_text().count(old)
        if count != 1:
            sys.exit(f"mutant '{what}': its text occurs {count} times in {file}, expected once")
    if "--list" in arguments:
        for number, (file, _, _, what) in enumerate(MUTANTS):
            print(f"{number:3} {Path(file).name:12} {what}")
        return
    chosen = [int(a) for a in arguments] or range(len(MUTANTS))
    survivors, unbuilt = [], []
    for number in chosen:
        file, old, new, what = MUTANTS[number]
        path = ROOT / file
        original = path.read_text()
        try:
            path.write_text(original.replace(old, new))
            if not build():
                unbuilt.append((number, what))
                print(f"{number:3} DID NOT BUILD  {what}", flush=True)
                continue
            failed = tests(FAST) or tests(SLOW)
            if failed:
                print(f"{number:3} caught         {what}  <- {failed[0]}" + (f" and {len(failed) - 1} more" if len(failed) > 1 else ""), flush=True)
            else:
                survivors.append((number, what))
                print(f"{number:3} SURVIVED       {what}", flush=True)
        finally:
            path.write_text(original)
    if not build() or tests(FAST):
        sys.exit("the restored tree does not pass: check git status")
    print(f"\n{len(list(chosen))} mutants, {len(survivors)} survived, {len(unbuilt)} did not build")
    for number, what in survivors + unbuilt:
        print(f"  {number:3} {what}")
    sys.exit(1 if survivors else 0)


if __name__ == "__main__":
    os.environ.setdefault("CARGO_INCREMENTAL", "0")
    main()
