//! The program as the service sees it: addresses, the instructions the
//! reporter signs, and account reads.
//!
//! Layouts, opcodes and seeds come from the program crate itself. The
//! instructions are checked byte for byte against
//! `clients/depthmark/fixtures/depthmark.json`, the same LiteSVM recording
//! the TypeScript client reproduces.

use depthmark::{level::crank_seed, opcode, state::*};
use feed_kit::solana::{find_program_address, AccountMeta, Instruction, Pubkey};
use rollup_kit::{account::Layout, magicblock, per::crank};

const SYSTEM: Pubkey = [0; 32];

fn meta(pubkey: Pubkey, is_signer: bool, is_writable: bool) -> AccountMeta {
    AccountMeta {
        pubkey,
        is_signer,
        is_writable,
    }
}
fn r(key: Pubkey) -> AccountMeta {
    meta(key, false, false)
}
fn w(key: Pubkey) -> AccountMeta {
    meta(key, false, true)
}
fn rs(key: Pubkey) -> AccountMeta {
    meta(key, true, false)
}
fn ws(key: Pubkey) -> AccountMeta {
    meta(key, true, true)
}

/// A `Layout` account from raw bytes, if they are one: long enough and
/// with the right discriminator and version.
pub fn read<T: Layout + Copy>(data: &[u8]) -> Option<T> {
    if data.len() < size_of::<T>() || data[..8] != T::DISC || data[8] != T::VERSION {
        return None;
    }
    // Account bytes from an RPC response are not aligned.
    Some(unsafe { std::ptr::read_unaligned(data.as_ptr() as *const T) })
}

/// One price post: `(slot, price in 1e-12 dollars, conf_bps, publish_time)`.
pub type Post = (u8, u64, u16, i64);
/// One weight: `(mint, sellable bps, cap bps)`.
pub type Weight = (Pubkey, u16, u16);

/// The deployed program.
#[derive(Clone, Copy, Debug)]
pub struct Program {
    pub id: Pubkey,
}

impl Program {
    fn pda(&self, seeds: &[&[u8]]) -> Pubkey {
        find_program_address(seeds, &self.id)
    }
    pub fn registry(&self) -> Pubkey {
        self.pda(&[REGISTRY_SEED])
    }
    pub fn payer(&self) -> Pubkey {
        self.pda(&[PAYER_SEED])
    }
    pub fn spec(&self, id: u32) -> Pubkey {
        self.pda(&[INDEX_SEED, &id.to_le_bytes()])
    }
    pub fn board(&self, page: u8) -> Pubkey {
        self.pda(&[BOARD_SEED, &[page]])
    }
    pub fn state(&self, id: u32) -> Pubkey {
        self.pda(&[STATE_SEED, &id.to_le_bytes()])
    }
    pub fn levels(&self, page: u16) -> Pubkey {
        self.pda(&[LEVELS_SEED, &page.to_le_bytes()])
    }
    /// The level page index `id` lives in.
    pub fn level_page(&self, id: u32) -> Pubkey {
        self.levels(page_of(id) as u16)
    }
    /// The Hydra crank `ScheduleCrank` creates for `(kind, id, nonce)`.
    pub fn crank(&self, kind: u8, id: u32, nonce: u32) -> Pubkey {
        find_program_address(
            &[b"crank", &self.payer(), &crank_seed(kind, id, nonce)],
            &crank::HYDRA_EPHEMERAL_PROGRAM_ID.to_bytes(),
        )
    }

    fn ix(&self, data: Vec<u8>, accounts: Vec<AccountMeta>) -> Instruction {
        Instruction {
            program_id: self.id,
            accounts,
            data,
        }
    }
    fn boards(&self, pages: &[u8], writable: bool) -> impl Iterator<Item = AccountMeta> + '_ {
        let pages = pages.to_vec();
        pages
            .into_iter()
            .map(move |page| meta(self.board(page), false, writable))
    }

    /// 5 `SetWeights` (Solana). `weights` sorted by mint.
    pub fn set_weights(
        &self,
        reporter: &Pubkey,
        id: u32,
        epoch: u32,
        emergency: bool,
        weights: &[Weight],
    ) -> Instruction {
        let mut data = vec![opcode::SET_WEIGHTS];
        data.extend_from_slice(&epoch.to_le_bytes());
        data.push(u8::from(emergency));
        data.push(weights.len() as u8);
        for (mint, sell, cap) in weights {
            data.extend_from_slice(mint);
            data.extend_from_slice(&sell.to_le_bytes());
            data.extend_from_slice(&cap.to_le_bytes());
        }
        self.ix(
            data,
            vec![rs(*reporter), r(self.registry()), w(self.spec(id))],
        )
    }

    /// 8 `InitPage`: `kind` from `page_kind`, `index` the page number or
    /// the index id.
    pub fn init_page(&self, reporter: &Pubkey, kind: u8, index: u32) -> Instruction {
        let target = match kind {
            page_kind::TOKEN_BOARD => self.board(index as u8),
            page_kind::LEVEL_BOARD => self.levels(index as u16),
            _ => self.state(index),
        };
        let mut data = vec![opcode::INIT_PAGE, kind];
        data.extend_from_slice(&index.to_le_bytes());
        self.ix(
            data,
            vec![
                ws(*reporter),
                r(self.registry()),
                w(self.payer()),
                w(target),
                r(SYSTEM),
                w(magicblock::EPHEMERAL_VAULT_ID.to_bytes()),
                r(magicblock::MAGIC_PROGRAM_ID.to_bytes()),
            ],
        )
    }

    /// 9 `SetToken`; the zero mint retires the slot.
    pub fn set_token(&self, reporter: &Pubkey, page: u8, slot: u8, mint: &Pubkey) -> Instruction {
        let mut data = vec![opcode::SET_TOKEN, slot];
        data.extend_from_slice(mint);
        self.ix(
            data,
            vec![rs(*reporter), r(self.registry()), w(self.board(page))],
        )
    }

    /// 10 `PostPrices`: 1 to 40 posts for one page.
    pub fn post_prices(&self, reporter: &Pubkey, page: u8, posts: &[Post]) -> Instruction {
        let mut data = vec![opcode::POST_PRICES, posts.len() as u8];
        for (slot, price, conf_bps, publish_time) in posts {
            data.push(*slot);
            data.extend_from_slice(&price.to_le_bytes());
            data.extend_from_slice(&conf_bps.to_le_bytes());
            data.extend_from_slice(&publish_time.to_le_bytes());
        }
        self.ix(
            data,
            vec![rs(*reporter), r(self.registry()), w(self.board(page))],
        )
    }

    /// 11 `Reseed`: `refs[i]` is the board `(page, slot)` of the spec's
    /// i-th constituent; `pages` the board pages of the new constituents
    /// and, at a rebalance, of the old ones.
    pub fn reseed(
        &self,
        reporter: &Pubkey,
        id: u32,
        resume: (u64, u64),
        max_age_s: u16,
        refs: &[(u8, u8)],
        pages: &[u8],
    ) -> Instruction {
        let mut data = vec![opcode::RESEED];
        data.extend_from_slice(&resume.0.to_le_bytes());
        data.extend_from_slice(&resume.1.to_le_bytes());
        data.extend_from_slice(&max_age_s.to_le_bytes());
        data.push(refs.len() as u8);
        for (page, slot) in refs {
            data.extend_from_slice(&[*page, *slot]);
        }
        let mut accounts = vec![
            rs(*reporter),
            r(self.registry()),
            r(self.spec(id)),
            w(self.state(id)),
            w(self.level_page(id)),
        ];
        accounts.extend(self.boards(pages, true));
        self.ix(data, accounts)
    }

    /// 12 `UpdateLevel`: no signer but the fee payer.
    pub fn update_level(&self, id: u32, pages: &[u8]) -> Instruction {
        let mut accounts = vec![r(self.spec(id)), r(self.state(id)), w(self.level_page(id))];
        accounts.extend(self.boards(pages, false));
        self.ix(vec![opcode::UPDATE_LEVEL], accounts)
    }

    /// 13 `Roll`. A crank sends it; the service only builds it in tests.
    #[allow(dead_code)]
    pub fn roll(&self, id: u32, pages: &[u8]) -> Instruction {
        let mut accounts = vec![r(self.spec(id)), w(self.state(id)), w(self.level_page(id))];
        accounts.extend(self.boards(pages, false));
        self.ix(vec![opcode::ROLL], accounts)
    }

    /// 14 `ScheduleCrank`: `kind` from `crank_kind`; `remaining` 0 is
    /// forever.
    #[allow(clippy::too_many_arguments)]
    pub fn schedule_crank(
        &self,
        reporter: &Pubkey,
        id: u32,
        kind: u8,
        interval_slots: u64,
        remaining: u64,
        nonce: u32,
        pages: &[u8],
    ) -> Instruction {
        let mut data = vec![opcode::SCHEDULE_CRANK, kind];
        data.extend_from_slice(&interval_slots.to_le_bytes());
        data.extend_from_slice(&remaining.to_le_bytes());
        data.extend_from_slice(&nonce.to_le_bytes());
        let mut accounts = vec![
            rs(*reporter),
            r(self.registry()),
            r(self.spec(id)),
            r(self.state(id)),
            r(self.level_page(id)),
            w(self.payer()),
            w(self.crank(kind, id, nonce)),
            w(magicblock::EPHEMERAL_VAULT_ID.to_bytes()),
            r(magicblock::MAGIC_PROGRAM_ID.to_bytes()),
            r(crank::HYDRA_EPHEMERAL_PROGRAM_ID.to_bytes()),
        ];
        accounts.extend(self.boards(pages, false));
        self.ix(data, accounts)
    }

    /// 16 `CancelCrank`: ends the crank `schedule_crank` made for
    /// `(kind, id, nonce)`; its rent goes back to the payer.
    pub fn cancel_crank(&self, reporter: &Pubkey, kind: u8, id: u32, nonce: u32) -> Instruction {
        let accounts = vec![
            rs(*reporter),
            r(self.registry()),
            w(self.payer()),
            w(self.crank(kind, id, nonce)),
            w(magicblock::EPHEMERAL_VAULT_ID.to_bytes()),
            r(magicblock::MAGIC_PROGRAM_ID.to_bytes()),
            r(crank::HYDRA_EPHEMERAL_PROGRAM_ID.to_bytes()),
        ];
        self.ix(vec![opcode::CANCEL_CRANK], accounts)
    }

    /// 15 `CloseState`. Not sent by any loop yet: closing a retired
    /// index's state is an operator step.
    #[allow(dead_code)]
    pub fn close_state(&self, reporter: &Pubkey, id: u32, pages: &[u8]) -> Instruction {
        let mut accounts = vec![
            ws(*reporter),
            r(self.registry()),
            r(self.spec(id)),
            w(self.state(id)),
            w(self.level_page(id)),
            w(self.payer()),
            w(magicblock::EPHEMERAL_VAULT_ID.to_bytes()),
            r(magicblock::MAGIC_PROGRAM_ID.to_bytes()),
        ];
        accounts.extend(self.boards(pages, true));
        self.ix(vec![opcode::CLOSE_STATE], accounts)
    }
}

/// The board pages a state draws its constituents from, in first-seen
/// order: what `UpdateLevel`, `Roll` and `ScheduleCrank` must be given.
pub fn pages_of(state: &IndexState) -> Vec<u8> {
    let mut pages = vec![];
    for constituent in &state.c[..usize::from(state.n).min(MAX_CONSTITUENTS)] {
        if !pages.contains(&constituent.page) {
            pages.push(constituent.page);
        }
    }
    pages
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use feed_kit::solana::{b58, pubkey};
    use serde_json::Value;

    pub fn fixture() -> Value {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../clients/depthmark/fixtures/depthmark.json"
        );
        serde_json::from_str(&std::fs::read_to_string(path).expect("the client fixture"))
            .expect("the fixture is JSON")
    }

    pub fn unhex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
            .collect()
    }

    fn key(value: &Value) -> Pubkey {
        pubkey(value.as_str().unwrap()).unwrap()
    }

    /// The instruction in the fixture's form.
    fn plain(ix: &Instruction) -> (Vec<u8>, Vec<(String, bool, bool)>) {
        (
            ix.data.clone(),
            ix.accounts
                .iter()
                .map(|m| (b58(&m.pubkey), m.is_signer, m.is_writable))
                .collect(),
        )
    }

    fn recorded(fixture: &Value, name: &str) -> (Vec<u8>, Vec<(String, bool, bool)>) {
        let ix = fixture["instructions"]
            .as_array()
            .unwrap()
            .iter()
            .find(|ix| ix["name"] == name)
            .unwrap_or_else(|| panic!("no recorded {name}"));
        let accounts = ix["accounts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                (
                    a[0].as_str().unwrap().to_string(),
                    a[1].as_bool().unwrap(),
                    a[2].as_bool().unwrap(),
                )
            })
            .collect();
        (unhex(ix["data"].as_str().unwrap()), accounts)
    }

    #[test]
    fn addresses_are_the_programs() {
        let f = fixture();
        let program = Program {
            id: key(&f["programId"]),
        };
        assert_eq!(program.id, depthmark::ID.to_bytes());
        let id = f["inputs"]["indexId"].as_u64().unwrap() as u32;
        let pdas = &f["pdas"];
        for (name, address) in [
            ("registry", program.registry()),
            ("payer", program.payer()),
            ("spec", program.spec(id)),
            ("board0", program.board(0)),
            ("board1", program.board(1)),
            ("board255", program.board(255)),
            ("state", program.state(id)),
            ("levels0", program.levels(0)),
            ("levels300", program.levels(300)),
            ("levelPageOf40000", program.level_page(40_000)),
            ("crank", program.crank(crank_kind::UPDATE_LEVEL, id, 7)),
        ] {
            assert_eq!(b58(&address), pdas[name].as_str().unwrap(), "{name}");
        }
    }

    #[test]
    fn instructions_match_the_recorded_run_byte_for_byte() {
        let f = fixture();
        let input = &f["inputs"];
        let program = Program {
            id: key(&f["programId"]),
        };
        let reporter = key(&input["reporter"]);
        let id = input["indexId"].as_u64().unwrap() as u32;
        let weights: Vec<Weight> = input["weights"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| {
                (
                    key(&w[0]),
                    w[1].as_u64().unwrap() as u16,
                    w[2].as_u64().unwrap() as u16,
                )
            })
            .collect();
        let posts: Vec<Post> = input["posts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                (
                    p[0].as_u64().unwrap() as u8,
                    p[1].as_str().unwrap().parse().unwrap(),
                    p[2].as_u64().unwrap() as u16,
                    p[3].as_str().unwrap().parse().unwrap(),
                )
            })
            .collect();
        let refs: Vec<(u8, u8)> = input["reseed"]["refs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| (r[0].as_u64().unwrap() as u8, r[1].as_u64().unwrap() as u8))
            .collect();
        let pages = [0u8, 1];
        let built = [
            (
                "setWeights",
                program.set_weights(&reporter, id, 1, false, &weights),
            ),
            (
                "initPageBoard",
                program.init_page(&reporter, page_kind::TOKEN_BOARD, 0),
            ),
            (
                "initPageLevels",
                program.init_page(&reporter, page_kind::LEVEL_BOARD, 0),
            ),
            (
                "initPageState",
                program.init_page(&reporter, page_kind::INDEX_STATE, id),
            ),
            (
                "setToken",
                program.set_token(&reporter, 0, 0, &key(&input["setToken"]["mint"])),
            ),
            ("postPrices", program.post_prices(&reporter, 0, &posts)),
            (
                "reseed",
                program.reseed(&reporter, id, (0, 0), 45, &refs, &pages),
            ),
            ("updateLevel", program.update_level(id, &pages)),
            (
                "scheduleCrank",
                program.schedule_crank(&reporter, id, crank_kind::UPDATE_LEVEL, 40, 0, 7, &pages),
            ),
            (
                "cancelCrank",
                program.cancel_crank(&reporter, crank_kind::UPDATE_LEVEL, id, 7),
            ),
            ("roll", program.roll(id, &pages)),
            ("closeState", program.close_state(&reporter, id, &pages)),
        ];
        for (name, ix) in &built {
            assert_eq!(ix.program_id, program.id);
            assert_eq!(plain(ix), recorded(&f, name), "{name}");
        }
    }

    #[test]
    fn accounts_are_read_with_the_programs_own_layouts() {
        let f = fixture();
        let samples = &f["samples"];
        let bytes = |name: &str| unhex(samples[name]["hex"].as_str().unwrap());

        let spec: IndexSpec = read(&bytes("spec")).unwrap();
        let values = &samples["spec"]["values"];
        assert_eq!(u64::from(spec.epoch), values["epoch"].as_u64().unwrap());
        assert_eq!(spec.status, status::ACTIVE);
        assert_eq!(
            b58(&spec.constituents[0].mint),
            values["constituents"][0]["mint"].as_str().unwrap()
        );
        assert_eq!(
            &spec.rule[..usize::from(spec.rule_len)],
            values["rule"].as_str().unwrap().as_bytes()
        );

        let state: IndexState = read(&bytes("state")).unwrap();
        assert_eq!(pages_of(&state), [0, 1]);
        let board: TokenBoard = read(&bytes("board")).unwrap();
        assert_eq!(
            board.slots[0].price.to_string(),
            samples["board"]["values"]["slots"][0]["price"]
                .as_str()
                .unwrap()
        );
        let levels: LevelBoard = read(&bytes("levels")).unwrap();
        let level = &levels.slots[slot_of(state.id)];
        assert_eq!(
            level.level.to_string(),
            samples["levels"]["values"]["level"]["level"]
                .as_str()
                .unwrap()
        );

        // Bytes of another account, or too few of them, are not read.
        assert!(read::<IndexSpec>(&bytes("state")).is_none());
        assert!(read::<TokenBoard>(&bytes("levels")).is_none());
        assert!(read::<IndexState>(&bytes("state")[..1_000]).is_none());
        let mut wrong_version = bytes("spec");
        wrong_version[8] ^= 0xFF;
        assert!(read::<IndexSpec>(&wrong_version).is_none());
    }
}
