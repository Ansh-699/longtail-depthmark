//! Concentrated pools read from chain: what a pool's own liquidity pays a
//! seller before its spot price has fallen by the index's impact, walked
//! tick by tick (or bin by bin) from the current price.
//!
//! Orca Whirlpools and Raydium CLMM both follow Uniswap v3. Between two
//! initialized ticks a pool holds liquidity `L`; moving the square root of
//! its price (token 1 per token 0, in atoms) from `a` down to `b` pays out
//! `L (a - b)` atoms of token 1, and from `a` up to `b` pays out
//! `L (1/a - 1/b)` atoms of token 0. Crossing an initialized tick downwards
//! takes its `liquidity_net` out of `L`, upwards adds it. Fees are taken
//! from what the seller puts in, so they do not change what a move pays.
//!
//! Selling the token pushes its price in the quote token down by `impact`:
//! the pool price falls to `P (1 - impact)` when the token is token 0 and
//! rises to `P / (1 - impact)` when it is token 1. Inside one range this is
//! the constant-product formula exactly (`L sqrt(P)` is the quote reserve
//! the range trades like), so a walked pool and a constant-product pool
//! mean the same thing by sellable value.
//!
//! The layouts, read off mainnet accounts on 11 Dec 2026 (a Whirlpool and a
//! Raydium CLMM pool of SOL/USDC and a tick array of each: the mints, the
//! decimals, the tick against the price and each array's own pool and
//! start agreed):
//!
//! | Account | Bytes | Fields used (offset) |
//! | --- | --- | --- |
//! | Whirlpool | 653 | tick_spacing u16 (41), liquidity u128 (49), sqrt_price Q64.64 (65), tick_current i32 (81), mint_a (101), mint_b (181) |
//! | Whirlpool TickArray | 9,988 | start i32 (8), 88 ticks of 113 bytes from 12: initialized u8, liquidity_net i128; whirlpool (9,956) |
//! | Whirlpool DynamicTickArray | 148 to 10,004 | start i32 (8), whirlpool (12), bitmap u128 (44), then per tick a tag (0, or 1 and 112 bytes from liquidity_net i128) |
//! | Raydium PoolState | 1,544 | mint_0 (73), mint_1 (105), tick_spacing u16 (235), liquidity u128 (237), sqrt_price Q64.64 (253), tick_current i32 (269) |
//! | Raydium TickArrayState | 10,240 | pool (8), start i32 (40), 60 ticks of 168 bytes from 44: tick i32, liquidity_net i128, liquidity_gross u128 |
//!
//! Tick arrays are PDAs of `["tick_array", pool, start]` under the pool's
//! program, the start as decimal text (Whirlpool) or big-endian `i32`
//! (Raydium). An array that does not exist holds no initialized tick.
//! The dynamic Whirlpool array was not among the accounts checked; one is
//! decoded only when its bitmap and its length agree with its tags.
//!
//! Meteora DLMM keeps its liquidity in bins of one price each,
//! `(1 + bin_step / 10^4)^id` atoms of token Y per atom of token X. The
//! active bin holds both tokens, the bins below it only Y and those above
//! only X. A sale of X takes the Y of the active bin, then of each bin below
//! it at that bin's price; a sale of Y takes X from the active bin upwards.
//! So what a sale pays before the token's price has fallen by `impact` is
//! all of the other token in the active bin and in every bin whose price is
//! within the impact of it. Layouts, read off two mainnet SOL/USDC pairs (bin
//! steps 4 and 10) and their active bin arrays on 11 Dec 2026: the mints
//! agreed, each array named its pair and index, and every bin's stored
//! price was `(1 + bin_step / 10^4)^id` to 1e-12:
//!
//! | Account | Bytes | Fields used (offset) |
//! | --- | --- | --- |
//! | LbPair | 904 | active_id i32 (76), bin_step u16 (80), token_x_mint (88), token_y_mint (120) |
//! | BinArray | 10,136 | index i64 (8), lb_pair (24), 70 bins of 144 bytes from 56: amount_x u64, amount_y u64, price Q64.64 u128 |
//!
//! Bin arrays are PDAs of `["bin_array", pair, index]` (little-endian
//! `i64`) under the DLMM program, array `i` holding bins `70 i` to
//! `70 i + 69`. An array that does not exist holds no liquidity.

use std::{collections::HashMap, time::Duration};

use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use feed_kit::{
    rpc::Rpc,
    solana::{b58, find_program_address, pubkey, Pubkey},
};
use serde_json::{json, Value};

use crate::source::Source;

pub const WHIRLPOOL_PROGRAM: &str = "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc";
pub const RAYDIUM_CLMM_PROGRAM: &str = "CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK";
pub const DLMM_PROGRAM: &str = "LBUZKhRxPF3XUpBCjp4YzTKgLccjZhTSDM9YuVaPwxo";

// Anchor's account discriminators: sha256("account:<Name>")[..8].
const WHIRLPOOL: [u8; 8] = [0x3f, 0x95, 0xd1, 0x0c, 0xe1, 0x80, 0x63, 0x09];
const TICK_ARRAY: [u8; 8] = [0x45, 0x61, 0xbd, 0xbe, 0x6e, 0x07, 0x42, 0xbb];
const DYNAMIC_TICK_ARRAY: [u8; 8] = [0x11, 0xd8, 0xf6, 0x8e, 0xe1, 0xc7, 0xda, 0x38];
const POOL_STATE: [u8; 8] = [0xf7, 0xed, 0xe3, 0xf5, 0xd7, 0xc3, 0xde, 0x46];
const TICK_ARRAY_STATE: [u8; 8] = [0xc0, 0x9b, 0x55, 0xcd, 0x31, 0xf9, 0x81, 0x2a];
const LB_PAIR: [u8; 8] = [0x21, 0x0b, 0x31, 0x62, 0xb5, 0x65, 0xb1, 0x0d];
const BIN_ARRAY: [u8; 8] = [0x5c, 0x8e, 0x5c, 0xdc, 0x05, 0x94, 0x46, 0xb5];
/// Bins in a Meteora bin array.
const BINS_PER_ARRAY: i32 = 70;

/// An account as the chain returns it.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub owner: Pubkey,
    pub data: Vec<u8>,
}

/// An account in `getMultipleAccounts`' shape (`data` as `[base64,
/// "base64"]`) or a fixture's (`data` a base64 string); `null` is none.
pub fn account(value: &Value) -> Result<Option<Account>> {
    if value.is_null() {
        return Ok(None);
    }
    let data = value["data"]
        .as_str()
        .or_else(|| value["data"][0].as_str())
        .ok_or_else(|| anyhow!("an account without data"))?;
    let owner = value["owner"]
        .as_str()
        .ok_or_else(|| anyhow!("an account without an owner"))?;
    Ok(Some(Account {
        owner: pubkey(owner)?,
        data: B64.decode(data)?,
    }))
}

/// The accounts at `keys` from `rpc`, 100 a call.
pub async fn fetch(rpc: &Rpc, keys: &[Pubkey]) -> Result<Vec<Option<Account>>> {
    let mut out = Vec::with_capacity(keys.len());
    for chunk in keys.chunks(100) {
        let keys: Vec<String> = chunk.iter().map(|key| b58(key)).collect();
        let params = json!([keys, { "encoding": "base64", "commitment": "confirmed" }]);
        // ponytail: three tries a second apart against a public RPC's 429s;
        // a paid endpoint would not need them.
        let mut tries = 0;
        let result = loop {
            match rpc.call("getMultipleAccounts", params.clone()).await {
                Ok(result) => break result,
                Err(error) if tries == 2 => return Err(error),
                Err(_) => tries += 1,
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        };
        let values = result["value"]
            .as_array()
            .ok_or_else(|| anyhow!("getMultipleAccounts: no value"))?;
        // One per key, in order, or the accounts land on the wrong keys.
        if values.len() != chunk.len() {
            return Err(anyhow!(
                "getMultipleAccounts: {} accounts for {} keys",
                values.len(),
                chunk.len()
            ));
        }
        for value in values {
            out.push(account(value)?);
        }
    }
    Ok(out)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Kind {
    Whirlpool,
    RaydiumClmm,
}

impl Kind {
    fn ticks_per_array(self) -> i32 {
        match self {
            Kind::Whirlpool => 88,
            Kind::RaydiumClmm => 60,
        }
    }
}

/// What the walk needs from a pool account.
#[derive(Clone, Debug, PartialEq)]
pub struct Clmm {
    pub kind: Kind,
    pub program: Pubkey,
    pub mint0: Pubkey,
    pub mint1: Pubkey,
    pub tick_spacing: u16,
    pub liquidity: u128,
    /// Q64.64.
    pub sqrt_price_x64: u128,
    pub tick: i32,
}

impl Clmm {
    pub fn sqrt_price(&self) -> f64 {
        self.sqrt_price_x64 as f64 / 2f64.powi(64)
    }
}

fn i32_at(data: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(data[at..at + 4].try_into().expect("4 bytes"))
}
fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(data[at..at + 2].try_into().expect("2 bytes"))
}
fn u64_at(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().expect("8 bytes"))
}
fn u128_at(data: &[u8], at: usize) -> u128 {
    u128::from_le_bytes(data[at..at + 16].try_into().expect("16 bytes"))
}
fn i64_at(data: &[u8], at: usize) -> i64 {
    i64::from_le_bytes(data[at..at + 8].try_into().expect("8 bytes"))
}
fn i128_at(data: &[u8], at: usize) -> i128 {
    i128::from_le_bytes(data[at..at + 16].try_into().expect("16 bytes"))
}
fn key_at(data: &[u8], at: usize) -> Pubkey {
    data[at..at + 32].try_into().expect("32 bytes")
}

/// The square root of the price at `tick`: `1.0001^(tick / 2)`.
pub fn sqrt_price_at(tick: i32) -> f64 {
    1.0001f64.powf(f64::from(tick) / 2.0)
}

/// The tick a square root of a price is in.
fn tick_of(sqrt_price: f64) -> i64 {
    (2.0 * sqrt_price.ln() / 1.0001f64.ln()).floor() as i64
}

/// A Whirlpool or a Raydium CLMM pool; `None` for any other account, or
/// one whose tick is not the one its price is in (a misread).
pub fn decode_pool(account: &Account) -> Option<Clmm> {
    let d = &account.data;
    let owner = b58(&account.owner);
    let pool = if owner == WHIRLPOOL_PROGRAM && d.len() == 653 && d[..8] == WHIRLPOOL {
        Clmm {
            kind: Kind::Whirlpool,
            program: account.owner,
            tick_spacing: u16_at(d, 41),
            liquidity: u128_at(d, 49),
            sqrt_price_x64: u128_at(d, 65),
            tick: i32_at(d, 81),
            mint0: key_at(d, 101),
            mint1: key_at(d, 181),
        }
    } else if owner == RAYDIUM_CLMM_PROGRAM && d.len() == 1_544 && d[..8] == POOL_STATE {
        Clmm {
            kind: Kind::RaydiumClmm,
            program: account.owner,
            mint0: key_at(d, 73),
            mint1: key_at(d, 105),
            tick_spacing: u16_at(d, 235),
            liquidity: u128_at(d, 237),
            sqrt_price_x64: u128_at(d, 253),
            tick: i32_at(d, 269),
        }
    } else {
        return None;
    };
    // Exactly on a tick the pool may name the one below (Uniswap's rule
    // after a fall), so one either way.
    let consistent = (tick_of(pool.sqrt_price()) - i64::from(pool.tick)).abs() <= 1;
    (pool.tick_spacing > 0 && pool.sqrt_price_x64 > 0 && consistent).then_some(pool)
}

/// The inclusive range of ticks a sale of token 0 (`token_is_0`) or token 1
/// can cross before the token's price has fallen by `impact_bps`.
pub fn tick_range(pool: &Clmm, token_is_0: bool, impact_bps: u16) -> (i32, i32) {
    let keep = 1.0 - f64::from(impact_bps.min(9_999)) / 10_000.0;
    let span = (-keep.ln() / 1.0001f64.ln()).ceil() as i32 + 1;
    if token_is_0 {
        (pool.tick.saturating_sub(span), pool.tick)
    } else {
        (pool.tick.saturating_add(1), pool.tick.saturating_add(span))
    }
}

/// The start ticks of the tick arrays that cover `lo..=hi`.
pub fn array_starts(pool: &Clmm, lo: i32, hi: i32) -> Vec<i32> {
    let size = i32::from(pool.tick_spacing) * pool.kind.ticks_per_array();
    let first = lo.div_euclid(size) * size;
    (first..=hi).step_by(size as usize).collect()
}

/// The tick array of `pool` (at `address`) that starts at `start`.
pub fn array_address(address: &Pubkey, pool: &Clmm, start: i32) -> Pubkey {
    match pool.kind {
        Kind::Whirlpool => find_program_address(
            &[b"tick_array", address, start.to_string().as_bytes()],
            &pool.program,
        ),
        Kind::RaydiumClmm => find_program_address(
            &[b"tick_array", address, &start.to_be_bytes()],
            &pool.program,
        ),
    }
}

/// The initialized ticks of the tick array of `pool` (at `address`) that
/// starts at `start`, as `(tick, liquidity_net)`. `None` when `account` is
/// not that array.
pub fn decode_ticks(
    address: &Pubkey,
    pool: &Clmm,
    start: i32,
    account: &Account,
) -> Option<Vec<(i32, i128)>> {
    if account.owner != pool.program {
        return None;
    }
    let d = &account.data;
    let spacing = i32::from(pool.tick_spacing);
    let tick_at = |k: usize| start + k as i32 * spacing;
    let mut ticks = vec![];
    match pool.kind {
        Kind::Whirlpool if d.len() == 9_988 && d[..8] == TICK_ARRAY => {
            if i32_at(d, 8) != start || key_at(d, 9_956) != *address {
                return None;
            }
            for k in 0..88 {
                let at = 12 + k * 113;
                if d[at] != 0 {
                    ticks.push((tick_at(k), i128_at(d, at + 1)));
                }
            }
        }
        Kind::Whirlpool if d.len() >= 148 && d[..8] == DYNAMIC_TICK_ARRAY => {
            if i32_at(d, 8) != start || key_at(d, 12) != *address {
                return None;
            }
            let bitmap = u128_at(d, 44);
            let mut at = 60;
            for k in 0..88 {
                match *d.get(at)? {
                    0 => at += 1,
                    1 => {
                        ticks.push((tick_at(k), i128_at(d.get(at + 1..at + 113)?, 0)));
                        at += 113;
                    }
                    _ => return None,
                }
            }
            if at != d.len() || bitmap.count_ones() as usize != ticks.len() {
                return None;
            }
        }
        Kind::RaydiumClmm if d.len() == 10_240 && d[..8] == TICK_ARRAY_STATE => {
            if key_at(d, 8) != *address || i32_at(d, 40) != start {
                return None;
            }
            for k in 0..60 {
                let at = 44 + k * 168;
                // Raydium has no flag: a tick with liquidity is initialized.
                if u128_at(d, at + 20) != 0 {
                    if i32_at(d, at) != tick_at(k) {
                        return None;
                    }
                    ticks.push((tick_at(k), i128_at(d, at + 4)));
                }
            }
        }
        _ => return None,
    }
    Some(ticks)
}

/// What a sale paid out of a pool.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Walk {
    /// Atoms of the other token.
    pub atoms: f64,
    /// Initialized ticks crossed.
    pub crossed: usize,
}

/// What selling the pool's token 0 (`token_is_0`) or token 1 pays out
/// before the token's price has fallen by `impact_bps`, walking the
/// initialized `ticks` from the current price. `None` when the liquidity
/// would go negative: a tick array was missing or misread.
pub fn walk(pool: &Clmm, ticks: &[(i32, i128)], token_is_0: bool, impact_bps: u16) -> Option<Walk> {
    let keep = 1.0 - f64::from(impact_bps.min(9_999)) / 10_000.0;
    let mut liquidity = i128::try_from(pool.liquidity).ok()?;
    let mut sqrt = pool.sqrt_price();
    let (mut atoms, mut crossed) = (0.0, 0);
    if token_is_0 {
        let end = sqrt * keep.sqrt();
        let mut below: Vec<(i32, i128)> = ticks
            .iter()
            .copied()
            .filter(|(tick, _)| *tick <= pool.tick)
            .collect();
        below.sort_by_key(|(tick, _)| std::cmp::Reverse(*tick));
        for (tick, net) in below {
            let at = sqrt_price_at(tick);
            if at <= end {
                break;
            }
            atoms += liquidity as f64 * (sqrt - at).max(0.0);
            liquidity = liquidity.checked_sub(net).filter(|l| *l >= 0)?;
            sqrt = sqrt.min(at);
            crossed += 1;
        }
        atoms += liquidity as f64 * (sqrt - end).max(0.0);
    } else {
        let end = sqrt / keep.sqrt();
        let mut above: Vec<(i32, i128)> = ticks
            .iter()
            .copied()
            .filter(|(tick, _)| *tick > pool.tick)
            .collect();
        above.sort_by_key(|(tick, _)| *tick);
        for (tick, net) in above {
            let at = sqrt_price_at(tick);
            if at >= end {
                break;
            }
            atoms += liquidity as f64 * (1.0 / sqrt - 1.0 / at).max(0.0);
            liquidity = liquidity.checked_add(net).filter(|l| *l >= 0)?;
            sqrt = sqrt.max(at);
            crossed += 1;
        }
        atoms += liquidity as f64 * (1.0 / sqrt - 1.0 / end).max(0.0);
    }
    Some(Walk { atoms, crossed })
}

/// A Meteora DLMM pair: what the bin walk needs from its account.
#[derive(Clone, Debug, PartialEq)]
pub struct Dlmm {
    pub mint_x: Pubkey,
    pub mint_y: Pubkey,
    pub bin_step: u16,
    pub active_id: i32,
}

/// A Meteora DLMM pair; `None` for any other account.
pub fn decode_pair(account: &Account) -> Option<Dlmm> {
    let d = &account.data;
    if b58(&account.owner) != DLMM_PROGRAM || d.len() != 904 || d[..8] != LB_PAIR {
        return None;
    }
    let pair = Dlmm {
        active_id: i32_at(d, 76),
        bin_step: u16_at(d, 80),
        mint_x: key_at(d, 88),
        mint_y: key_at(d, 120),
    };
    (pair.bin_step > 0).then_some(pair)
}

/// The bins a sale of token X (`sells_x`) or token Y empties before the
/// token's price has fallen by `impact_bps`: the active bin and every bin
/// whose price is within the impact of it, below it for X, above for Y.
pub fn bin_range(pair: &Dlmm, sells_x: bool, impact_bps: u16) -> (i32, i32) {
    let keep = 1.0 - f64::from(impact_bps.min(9_999)) / 10_000.0;
    let step = 1.0 + f64::from(pair.bin_step) / 10_000.0;
    let n = (-keep.ln() / step.ln()).floor() as i32;
    if sells_x {
        (pair.active_id.saturating_sub(n), pair.active_id)
    } else {
        (pair.active_id, pair.active_id.saturating_add(n))
    }
}

/// The indices of the bin arrays that hold bins `lo..=hi`.
pub fn bin_arrays(lo: i32, hi: i32) -> Vec<i64> {
    (i64::from(lo.div_euclid(BINS_PER_ARRAY))..=i64::from(hi.div_euclid(BINS_PER_ARRAY))).collect()
}

/// The bin array of the pair at `address` with index `index`.
pub fn bin_array_address(address: &Pubkey, index: i64) -> Pubkey {
    let program = pubkey(DLMM_PROGRAM).expect("the DLMM program id");
    find_program_address(&[b"bin_array", address, &index.to_le_bytes()], &program)
}

/// The bins of the array of `pair` (at `address`) with index `index`, as
/// `(id, amount_x, amount_y)`. `None` when `account` is not that array, or
/// a bin's stored price is not `(1 + bin_step / 10^4)^id` (a misread). A
/// bin never used stores no price.
pub fn decode_bins(
    address: &Pubkey,
    pair: &Dlmm,
    index: i64,
    account: &Account,
) -> Option<Vec<(i32, u64, u64)>> {
    let d = &account.data;
    if b58(&account.owner) != DLMM_PROGRAM
        || d.len() != 10_136
        || d[..8] != BIN_ARRAY
        || i64_at(d, 8) != index
        || key_at(d, 24) != *address
    {
        return None;
    }
    let step = 1.0 + f64::from(pair.bin_step) / 10_000.0;
    let mut bins = vec![];
    for k in 0..BINS_PER_ARRAY {
        let at = 56 + k as usize * 144;
        let id = i32::try_from(index * i64::from(BINS_PER_ARRAY) + i64::from(k)).ok()?;
        let price = u128_at(d, at + 16) as f64 / 2f64.powi(64);
        let expected = step.powi(id);
        // The program's fixed point agrees to about 1e-12; the slack is
        // for prices too small for Q64.64 to hold to that.
        if price > 0.0 && (price - expected).abs() > expected * 1e-6 + 1e-15 {
            return None;
        }
        bins.push((id, u64_at(d, at), u64_at(d, at + 8)));
    }
    Some(bins)
}

/// What selling token X (`sells_x`) or token Y pays out of `bins` before
/// its price has fallen by `impact_bps`: all of the other token in the bins
/// of [`bin_range`]. `crossed` counts the bins past the active one that
/// paid.
pub fn walk_bins(pair: &Dlmm, bins: &[(i32, u64, u64)], sells_x: bool, impact_bps: u16) -> Walk {
    let (lo, hi) = bin_range(pair, sells_x, impact_bps);
    let (mut atoms, mut crossed) = (0.0, 0);
    for &(id, x, y) in bins {
        let paid = if sells_x { y } else { x };
        if (lo..=hi).contains(&id) && paid > 0 {
            atoms += paid as f64;
            crossed += usize::from(id != pair.active_id);
        }
    }
    Walk { atoms, crossed }
}

/// Decimals of the quote tokens a pool may be priced in.
pub fn quote_decimals(mint: &str) -> Option<i32> {
    use indexmath::depth::{USDC, USDT, WSOL};
    match mint {
        USDC | USDT => Some(6),
        WSOL => Some(9),
        _ => None,
    }
}

/// A pool to walk: its address, the token sold and the quote token.
#[derive(Clone, Debug, PartialEq)]
pub struct Want {
    pub pool: String,
    pub mint: String,
    pub quote_mint: String,
}

/// A pool's walk, in whole quote tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Walked {
    pub quote: f64,
    pub crossed: usize,
}

/// A pool [`read`] can walk: the ticks of a Whirlpool or a Raydium CLMM
/// pool, or the bins of a Meteora DLMM pair.
enum Book {
    Ticks(Clmm),
    Bins(Dlmm),
}

/// Every pool of `wants` the chain answers for, walked to `impact_bps`:
/// two batched reads, the pools and then the tick or bin arrays their walks
/// can touch. A pool of another program, of other mints or with an array
/// that does not decode is left out (its depth is read some other way).
pub async fn read(
    source: &Source,
    wants: &[Want],
    impact_bps: u16,
) -> Result<HashMap<(String, String), Walked>> {
    let keys: Vec<Pubkey> = wants
        .iter()
        .map(|want| pubkey(&want.pool))
        .collect::<Result<_>>()?;
    let accounts = source.accounts(&keys).await?;
    let mut plans = vec![];
    let mut arrays: Vec<Pubkey> = vec![];
    for ((want, key), account) in wants.iter().zip(&keys).zip(accounts) {
        let Some(account) = account else {
            continue;
        };
        let book = match (decode_pool(&account), decode_pair(&account)) {
            (Some(pool), _) => Book::Ticks(pool),
            (None, Some(pair)) => Book::Bins(pair),
            (None, None) => continue,
        };
        let (first_mint, second_mint) = match &book {
            Book::Ticks(pool) => (pool.mint0, pool.mint1),
            Book::Bins(pair) => (pair.mint_x, pair.mint_y),
        };
        let (mint, quote) = (pubkey(&want.mint)?, pubkey(&want.quote_mint)?);
        let sells_first = match (first_mint == mint, second_mint == mint) {
            (true, false) if second_mint == quote => true,
            (false, true) if first_mint == quote => false,
            _ => continue,
        };
        let Some(decimals) = quote_decimals(&want.quote_mint) else {
            continue;
        };
        // The arrays the sale can reach: tick arrays by their first tick,
        // bin arrays by their index.
        let starts: Vec<i64> = match &book {
            Book::Ticks(pool) => {
                let (lo, hi) = tick_range(pool, sells_first, impact_bps);
                array_starts(pool, lo, hi)
                    .into_iter()
                    .map(i64::from)
                    .collect()
            }
            Book::Bins(pair) => {
                let (lo, hi) = bin_range(pair, sells_first, impact_bps);
                bin_arrays(lo, hi)
            }
        };
        let first = arrays.len();
        arrays.extend(starts.iter().map(|start| match &book {
            Book::Ticks(pool) => array_address(key, pool, *start as i32),
            Book::Bins(_) => bin_array_address(key, *start),
        }));
        plans.push((want, *key, book, sells_first, decimals, starts, first));
    }
    let found = source.accounts(&arrays).await?;
    let mut out = HashMap::new();
    'pools: for (want, key, book, sells_first, decimals, starts, first) in plans {
        let present = starts
            .iter()
            .zip(&found[first..first + starts.len()])
            .filter_map(|(start, account)| Some((*start, account.as_ref()?)));
        let walked = match &book {
            Book::Ticks(pool) => {
                let mut ticks = vec![];
                for (start, account) in present {
                    match decode_ticks(&key, pool, start as i32, account) {
                        Some(more) => ticks.extend(more),
                        None => continue 'pools,
                    }
                }
                walk(pool, &ticks, sells_first, impact_bps)
            }
            Book::Bins(pair) => {
                let mut bins = vec![];
                for (index, account) in present {
                    match decode_bins(&key, pair, index, account) {
                        Some(more) => bins.extend(more),
                        None => continue 'pools,
                    }
                }
                Some(walk_bins(pair, &bins, sells_first, impact_bps))
            }
        };
        if let Some(walk) = walked {
            out.insert(
                // Both sides of SOL/USDC can be constituents. A walk
                // pays different amounts in different quote currencies.
                (want.pool.clone(), want.mint.clone()),
                Walked {
                    quote: walk.atoms / 10f64.powi(decimals),
                    crossed: walk.crossed,
                },
            );
        }
    }
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use indexmath::depth::{impact_fraction, USDC, WSOL};

    pub const Q64: f64 = 18_446_744_073_709_551_616.0;

    pub fn key(text: &str) -> Pubkey {
        pubkey(text).unwrap()
    }

    /// A Whirlpool account with these fields at their real offsets; every
    /// other byte invented.
    pub fn whirlpool(
        spacing: u16,
        liquidity: u128,
        sqrt_x64: u128,
        tick: i32,
        a: &str,
        b: &str,
    ) -> Account {
        let mut d = vec![0x5a; 653];
        d[..8].copy_from_slice(&WHIRLPOOL);
        d[41..43].copy_from_slice(&spacing.to_le_bytes());
        d[49..65].copy_from_slice(&liquidity.to_le_bytes());
        d[65..81].copy_from_slice(&sqrt_x64.to_le_bytes());
        d[81..85].copy_from_slice(&tick.to_le_bytes());
        d[101..133].copy_from_slice(&key(a));
        d[181..213].copy_from_slice(&key(b));
        Account {
            owner: key(WHIRLPOOL_PROGRAM),
            data: d,
        }
    }

    /// A fixed Whirlpool tick array of `pool` from `start`, with `(index in
    /// the array, liquidity_net)` initialized.
    pub fn whirlpool_ticks(pool: &str, start: i32, set: &[(usize, i128)]) -> Account {
        let mut d = vec![0; 9_988];
        d[..8].copy_from_slice(&TICK_ARRAY);
        d[8..12].copy_from_slice(&start.to_le_bytes());
        for (k, net) in set {
            let at = 12 + k * 113;
            d[at] = 1;
            d[at + 1..at + 17].copy_from_slice(&net.to_le_bytes());
            // liquidity_gross and the fee and reward fields: invented.
            d[at + 17..at + 113].fill(0x33);
        }
        d[9_956..9_988].copy_from_slice(&key(pool));
        Account {
            owner: key(WHIRLPOOL_PROGRAM),
            data: d,
        }
    }

    pub fn raydium(
        spacing: u16,
        liquidity: u128,
        sqrt_x64: u128,
        tick: i32,
        m0: &str,
        m1: &str,
    ) -> Account {
        let mut d = vec![0x5a; 1_544];
        d[..8].copy_from_slice(&POOL_STATE);
        d[73..105].copy_from_slice(&key(m0));
        d[105..137].copy_from_slice(&key(m1));
        d[233] = 9;
        d[234] = 6;
        d[235..237].copy_from_slice(&spacing.to_le_bytes());
        d[237..253].copy_from_slice(&liquidity.to_le_bytes());
        d[253..269].copy_from_slice(&sqrt_x64.to_le_bytes());
        d[269..273].copy_from_slice(&tick.to_le_bytes());
        Account {
            owner: key(RAYDIUM_CLMM_PROGRAM),
            data: d,
        }
    }

    pub fn raydium_ticks(pool: &str, start: i32, spacing: i32, set: &[(usize, i128)]) -> Account {
        let mut d = vec![0; 10_240];
        d[..8].copy_from_slice(&TICK_ARRAY_STATE);
        d[8..40].copy_from_slice(&key(pool));
        d[40..44].copy_from_slice(&start.to_le_bytes());
        for (k, net) in set {
            let at = 44 + k * 168;
            d[at..at + 4].copy_from_slice(&(start + *k as i32 * spacing).to_le_bytes());
            d[at + 4..at + 20].copy_from_slice(&net.to_le_bytes());
            d[at + 20..at + 36].copy_from_slice(&net.unsigned_abs().to_le_bytes());
        }
        d[44 + 60 * 168] = set.len() as u8;
        Account {
            owner: key(RAYDIUM_CLMM_PROGRAM),
            data: d,
        }
    }

    /// A Meteora DLMM pair with these fields at their real offsets; every
    /// other byte invented.
    pub fn lb_pair(bin_step: u16, active_id: i32, x: &str, y: &str) -> Account {
        let mut d = vec![0x5a; 904];
        d[..8].copy_from_slice(&LB_PAIR);
        d[76..80].copy_from_slice(&active_id.to_le_bytes());
        d[80..82].copy_from_slice(&bin_step.to_le_bytes());
        d[88..120].copy_from_slice(&key(x));
        d[120..152].copy_from_slice(&key(y));
        Account {
            owner: key(DLMM_PROGRAM),
            data: d,
        }
    }

    /// The bin array of `pair` with index `index`, with `(id, amount_x,
    /// amount_y)` set and each of those bins' price stored as the program
    /// stores it; the other fields of a bin invented.
    pub fn bin_array(pair: &str, bin_step: u16, index: i64, set: &[(i32, u64, u64)]) -> Account {
        let mut d = vec![0; 10_136];
        d[..8].copy_from_slice(&BIN_ARRAY);
        d[8..16].copy_from_slice(&index.to_le_bytes());
        d[16] = 2;
        d[24..56].copy_from_slice(&key(pair));
        for &(id, x, y) in set {
            let k = usize::try_from(i64::from(id) - index * 70).unwrap();
            assert!(k < 70, "bin {id} is not in array {index}");
            let at = 56 + k * 144;
            d[at..at + 8].copy_from_slice(&x.to_le_bytes());
            d[at + 8..at + 16].copy_from_slice(&y.to_le_bytes());
            let price = (1.0 + f64::from(bin_step) / 1e4).powi(id) * Q64;
            d[at + 16..at + 32].copy_from_slice(&(price as u128).to_le_bytes());
            d[at + 32..at + 144].fill(0x33);
        }
        Account {
            owner: key(DLMM_PROGRAM),
            data: d,
        }
    }

    /// Writes `account` at `address` into a fixture directory.
    fn write_account(dir: &std::path::Path, address: &str, account: &Account) {
        let json =
            serde_json::json!({"owner": b58(&account.owner), "data": B64.encode(&account.data)});
        std::fs::write(
            dir.join(format!("account.{address}.json")),
            json.to_string(),
        )
        .unwrap();
    }

    const POOL: &str = "Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE";
    const TOKEN: &str = "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi";
    const ONE_X64: u128 = 1 << 64;

    fn close(a: f64, b: f64, tolerance: f64) -> bool {
        ((a - b) / b).abs() <= tolerance
    }

    #[test]
    fn the_real_layouts_decode() {
        // Price 1 at tick 0, invented liquidity.
        let pool = decode_pool(&whirlpool(4, 7_000, ONE_X64, 0, TOKEN, USDC)).unwrap();
        assert_eq!(
            (pool.kind, pool.tick_spacing, pool.liquidity, pool.tick),
            (Kind::Whirlpool, 4, 7_000, 0)
        );
        assert_eq!((pool.mint0, pool.mint1), (key(TOKEN), key(USDC)));
        assert_eq!(pool.sqrt_price(), 1.0);
        let pool = decode_pool(&raydium(10, 9_000, ONE_X64, 0, WSOL, TOKEN)).unwrap();
        assert_eq!(
            (pool.kind, pool.tick_spacing, pool.liquidity),
            (Kind::RaydiumClmm, 10, 9_000)
        );
        assert_eq!((pool.mint0, pool.mint1), (key(WSOL), key(TOKEN)));

        // Another program, another account type, a short account, a tick
        // that is not the price's: not a pool.
        let mut other = whirlpool(4, 7_000, ONE_X64, 0, TOKEN, USDC);
        other.owner = key(RAYDIUM_CLMM_PROGRAM);
        assert_eq!(decode_pool(&other), None);
        let mut other = whirlpool(4, 7_000, ONE_X64, 0, TOKEN, USDC);
        other.data[..8].copy_from_slice(&TICK_ARRAY);
        assert_eq!(decode_pool(&other), None);
        let mut other = whirlpool(4, 7_000, ONE_X64, 0, TOKEN, USDC);
        other.data.pop();
        assert_eq!(decode_pool(&other), None);
        assert_eq!(
            decode_pool(&whirlpool(4, 7_000, ONE_X64, 500, TOKEN, USDC)),
            None
        );
        assert_eq!(
            decode_pool(&whirlpool(0, 7_000, ONE_X64, 0, TOKEN, USDC)),
            None
        );
    }

    #[test]
    fn tick_arrays_are_found_where_the_programs_put_them() {
        // Two real arrays (11 Dec 2026), derived by `solana
        // find-program-address`: Orca's SOL/USDC pool at tick spacing 4 and
        // Raydium's SOL/USDC CLMM pool at 10.
        let orca = decode_pool(&whirlpool(4, 1, ONE_X64, 0, WSOL, USDC)).unwrap();
        assert_eq!(
            b58(&array_address(&key(POOL), &orca, -28_512)),
            "EvB8nX85gU3pmm8Ltc4eHyoooXd6XRsKKPZBA4SYH5av"
        );
        let ray = decode_pool(&raydium(10, 1, ONE_X64, 0, WSOL, USDC)).unwrap();
        assert_eq!(
            b58(&array_address(
                &key("2QdhepnKRTLjjSqPL1PtKNwqrUkoLee5Gqs8bvZhRdMv"),
                &ray,
                -28_800
            )),
            "BBG3DNdnJZXSxURzXSYZ7f8tW42EEDzsTt3Wj9AT1BBH"
        );
        // Arrays of 88 ticks of 4 (352) from a negative tick: floor, not
        // truncation.
        let at = |tick| Clmm {
            tick,
            ..orca.clone()
        };
        assert_eq!(array_starts(&at(-28_239), -28_239, -28_239), [-28_512]);
        assert_eq!(array_starts(&at(0), -1, 352), [-352, 0, 352]);
        // A 2% sale of token 0 needs ticks down to about 203 below.
        let (lo, hi) = tick_range(&at(-28_239), true, 200);
        assert_eq!((lo, hi), (-28_239 - 204, -28_239));
        assert_eq!(array_starts(&at(-28_239), lo, hi), [-28_512]);
        let (lo, hi) = tick_range(&at(-28_239), false, 200);
        assert_eq!((lo, hi), (-28_238, -28_239 + 204));
        assert_eq!(array_starts(&at(-28_239), lo, hi), [-28_512, -28_160]);
    }

    #[test]
    fn tick_arrays_decode_only_for_their_pool_and_start() {
        let pool = decode_pool(&whirlpool(4, 1, ONE_X64, 0, TOKEN, USDC)).unwrap();
        let array = whirlpool_ticks(POOL, -352, &[(0, 5), (87, -7)]);
        assert_eq!(
            decode_ticks(&key(POOL), &pool, -352, &array),
            Some(vec![(-352, 5), (-4, -7)])
        );
        assert_eq!(decode_ticks(&key(POOL), &pool, 0, &array), None);
        assert_eq!(decode_ticks(&key(TOKEN), &pool, -352, &array), None);
        let mut moved = array.clone();
        moved.owner = key(RAYDIUM_CLMM_PROGRAM);
        assert_eq!(decode_ticks(&key(POOL), &pool, -352, &moved), None);

        let ray = decode_pool(&raydium(10, 1, ONE_X64, 0, TOKEN, USDC)).unwrap();
        let array = raydium_ticks(POOL, -600, 10, &[(3, 11), (59, -2)]);
        assert_eq!(
            decode_ticks(&key(POOL), &ray, -600, &array),
            Some(vec![(-570, 11), (-10, -2)])
        );
        assert_eq!(decode_ticks(&key(POOL), &ray, 0, &array), None);
        assert_eq!(decode_ticks(&key(TOKEN), &ray, -600, &array), None);
        // A tick whose own index disagrees with its place is a misread.
        let mut wrong = array.clone();
        wrong.data[44 + 3 * 168..44 + 3 * 168 + 4].copy_from_slice(&7i32.to_le_bytes());
        assert_eq!(decode_ticks(&key(POOL), &ray, -600, &wrong), None);

        // The dynamic form: a tag per tick, 112 more bytes when set.
        let mut d = DYNAMIC_TICK_ARRAY.to_vec();
        d.extend((-352i32).to_le_bytes());
        d.extend(key(POOL));
        d.extend(0b101u128.to_le_bytes());
        for k in 0..88 {
            if k == 0 || k == 2 {
                d.push(1);
                d.extend((100 + k as i128).to_le_bytes());
                d.extend([0x33; 96]);
            } else {
                d.push(0);
            }
        }
        let dynamic = Account {
            owner: key(WHIRLPOOL_PROGRAM),
            data: d.clone(),
        };
        assert_eq!(
            decode_ticks(&key(POOL), &pool, -352, &dynamic),
            Some(vec![(-352, 100), (-344, 102)])
        );
        // The bitmap or the length disagreeing with the tags: not read.
        let mut bad = dynamic.clone();
        bad.data[44] = 0b111;
        assert_eq!(decode_ticks(&key(POOL), &pool, -352, &bad), None);
        let mut bad = dynamic.clone();
        bad.data.push(0);
        assert_eq!(decode_ticks(&key(POOL), &pool, -352, &bad), None);
    }

    #[test]
    fn one_range_is_the_constant_product_formula() {
        // L sqrt(P) is the quote reserve a range trades like: with no tick
        // in the way, a 2% sale pays that times 1 - sqrt(0.98), either way
        // round, at any price.
        for (sqrt, liquidity) in [(1.0, 1e12), (0.2437, 3.3e11), (41.5, 7.0e9)] {
            let tick = tick_of(sqrt) as i32;
            let pool = Clmm {
                kind: Kind::Whirlpool,
                program: key(WHIRLPOOL_PROGRAM),
                mint0: key(TOKEN),
                mint1: key(USDC),
                tick_spacing: 4,
                liquidity: liquidity as u128,
                sqrt_price_x64: (sqrt * Q64) as u128,
                tick,
            };
            let down = walk(&pool, &[], true, 200).unwrap();
            assert!(close(
                down.atoms,
                liquidity * sqrt * impact_fraction(200),
                1e-9
            ));
            // Token 1 sold: the quote is token 0, its reserve L / sqrt(P).
            let up = walk(&pool, &[], false, 200).unwrap();
            assert!(close(
                up.atoms,
                liquidity / sqrt * impact_fraction(200),
                1e-9
            ));
            assert_eq!((down.crossed, up.crossed), (0, 0));
        }
    }

    #[test]
    fn a_walk_down_matches_the_hand_calculation() {
        // Token 0 sold into a pool at price 1 (tick 0) with L = 1e12. An
        // initialized tick at -100 carries liquidity_net +4e11: crossing it
        // downwards leaves L = 6e11. Another at -300 lies past a 2% fall
        // (tick -202) and must not count.
        //
        // By hand:
        //   sqrt(P) at tick -100    = 1.0001^-50 = 0.99501272793
        //   sqrt(P) after a 2% fall = sqrt(0.98) = 0.98994949366
        //   1e12 x (1 - 0.99501272793)             = 4,987,272,071
        //   6e11 x (0.99501272793 - 0.98994949366) = 3,037,940,561
        //   total                                  = 8,025,212,632 atoms
        //   = $8,025.21 of USDC (6 decimals).
        let pool = decode_pool(&whirlpool(4, 1_000_000_000_000, ONE_X64, 0, TOKEN, USDC)).unwrap();
        let array = whirlpool_ticks(
            POOL,
            -352,
            &[(63, 400_000_000_000), (13, 9_000_000_000_000)],
        );
        // Slots 63 and 13 of the array from -352 are ticks -100 and -300.
        let ticks = decode_ticks(&key(POOL), &pool, -352, &array).unwrap();
        assert_eq!(ticks, [(-300, 9_000_000_000_000), (-100, 400_000_000_000)]);
        let sold = walk(&pool, &ticks, true, 200).unwrap();
        assert_eq!(sold.crossed, 1);
        assert!(close(sold.atoms, 8_025_212_632.0, 1e-9), "{}", sold.atoms);
        // The tick at -300 would have removed more liquidity than there is:
        // a walk that reached it would be refused.
        assert_eq!(walk(&pool, &ticks, true, 500), None);
    }

    #[test]
    fn a_walk_up_matches_the_hand_calculation() {
        // Token 1 sold into a Raydium pool at price 1 (tick 0), L = 1e12;
        // an initialized tick at +60 adds 5e11 when crossed upwards. The
        // pool's price rises to 1 / 0.98 for the token's to fall 2%.
        //
        // By hand:
        //   1 / sqrt(P) at tick 60     = 1.0001^-30 = 0.99700464504
        //   1 / sqrt(P) after the sale = sqrt(0.98) = 0.98994949366
        //   1e12   x (1 - 0.99700464504)             =  2,995,354,956
        //   1.5e12 x (0.99700464504 - 0.98994949366) = 10,582,727,074
        //   total                                    = 13,578,082,030 atoms
        let pool = decode_pool(&raydium(10, 1_000_000_000_000, ONE_X64, 0, USDC, TOKEN)).unwrap();
        let array = raydium_ticks(POOL, 0, 10, &[(6, 500_000_000_000)]);
        let ticks = decode_ticks(&key(POOL), &pool, 0, &array).unwrap();
        assert_eq!(ticks, [(60, 500_000_000_000)]);
        let sold = walk(&pool, &ticks, false, 200).unwrap();
        assert_eq!(sold.crossed, 1);
        assert!(close(sold.atoms, 13_578_082_030.0, 1e-9), "{}", sold.atoms);
        // Ticks at or below the current one are behind a rising price.
        let behind = [(0, 1), (-10, 1)];
        assert_eq!(walk(&pool, &behind, false, 200).unwrap().crossed, 0);
    }

    #[tokio::test]
    async fn read_walks_only_pools_of_the_token_and_its_quote() {
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
        // A fixture directory with one Raydium pool of TOKEN against SOL.
        let dir = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/test-fixtures/onchain-read"
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = raydium(10, 1_000_000_000_000, ONE_X64, 0, TOKEN, WSOL);
        let json = serde_json::json!({"owner": b58(&pool.owner), "data": B64.encode(&pool.data)});
        std::fs::write(dir.join(format!("account.{POOL}.json")), json.to_string()).unwrap();
        let source = Source::Dir(dir);
        let want = |mint: &str, quote: &str| Want {
            pool: POOL.into(),
            mint: mint.into(),
            quote_mint: quote.into(),
        };
        // No tick arrays: one range, SOL's 9 decimals.
        let walked = read(&source, &[want(TOKEN, WSOL)], 200).await.unwrap();
        let sol = 1e12 * impact_fraction(200) / 1e9;
        assert!(close(walked[&(POOL.into(), TOKEN.into())].quote, sol, 1e-9));
        assert_eq!(walked[&(POOL.into(), TOKEN.into())].crossed, 0);
        // Priced in USDC by the caller, or for another token: not this pool.
        for wrong in [want(TOKEN, USDC), want(USDC, WSOL), want(WSOL, TOKEN)] {
            assert!(
                read(&source, std::slice::from_ref(&wrong), 200)
                    .await
                    .unwrap()
                    .is_empty(),
                "{wrong:?}"
            );
        }
        // A pool nobody holds an account for is left out, not an error.
        let missing = Want {
            pool: TOKEN.into(),
            ..want(TOKEN, WSOL)
        };
        assert!(read(&source, &[missing], 200).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn one_market_supports_both_sale_directions_without_crossing_currencies() {
        let dir = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/test-fixtures/both-sides"
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let pool = raydium(10, 1_000_000_000_000, ONE_X64, 0, WSOL, USDC);
        write_account(&dir, POOL, &pool);
        let want = |mint: &str, quote: &str| Want {
            pool: POOL.into(),
            mint: mint.into(),
            quote_mint: quote.into(),
        };
        let walks = read(
            &Source::Dir(dir),
            &[want(WSOL, USDC), want(USDC, WSOL)],
            200,
        )
        .await
        .unwrap();
        assert_eq!(walks.len(), 2);
        let paid_atoms = 1e12 * impact_fraction(200);
        assert!(close(
            walks[&(POOL.into(), WSOL.into())].quote,
            paid_atoms / 1e6,
            1e-9
        ));
        assert!(close(
            walks[&(POOL.into(), USDC.into())].quote,
            paid_atoms / 1e9,
            1e-9
        ));
    }

    /// Orca's and Raydium's SOL/USDC pools as mainnet holds them now: each
    /// decodes, its tick arrays are where the program put them and name it,
    /// and a 2% sale of SOL pays a positive number of USDC. Reads only.
    #[tokio::test]
    #[ignore = "reads Solana's public mainnet RPC"]
    async fn the_sol_usdc_pools_read_from_mainnet() {
        let rpc = Rpc::new(crate::source::PUBLIC_RPC).unwrap();
        let keys = [
            key(POOL),
            key("2QdhepnKRTLjjSqPL1PtKNwqrUkoLee5Gqs8bvZhRdMv"),
        ];
        let accounts = fetch(&rpc, &keys).await.unwrap();
        for (address, account) in keys.iter().zip(accounts) {
            let pool = decode_pool(&account.expect("the pool exists")).expect("a pool");
            assert_eq!((pool.mint0, pool.mint1), (key(WSOL), key(USDC)));
            let (lo, hi) = tick_range(&pool, true, 200);
            let starts = array_starts(&pool, lo, hi);
            let arrays: Vec<Pubkey> = starts
                .iter()
                .map(|start| array_address(address, &pool, *start))
                .collect();
            let mut ticks = vec![];
            for (start, array) in starts.iter().zip(fetch(&rpc, &arrays).await.unwrap()) {
                if let Some(array) = array {
                    ticks.extend(
                        decode_ticks(address, &pool, *start, &array).expect("its own array"),
                    );
                }
            }
            let sold = walk(&pool, &ticks, true, 200).expect("a walk");
            println!(
                "{:?}: {} initialized ticks in range, {} crossed",
                pool.kind,
                ticks.len(),
                sold.crossed
            );
            assert!(sold.atoms > 0.0);
        }
    }

    #[test]
    fn the_real_dlmm_layouts_decode() {
        let pair = decode_pair(&lb_pair(25, -7_145, WSOL, USDC)).unwrap();
        assert_eq!(
            pair,
            Dlmm {
                mint_x: key(WSOL),
                mint_y: key(USDC),
                bin_step: 25,
                active_id: -7_145
            }
        );
        // Another program, a short account, another type, no bin step: not
        // a pair. Nor is a pool of the tick programs, nor a pair a pool.
        let mut other = lb_pair(25, 0, WSOL, USDC);
        other.owner = key(WHIRLPOOL_PROGRAM);
        assert_eq!(decode_pair(&other), None);
        let mut other = lb_pair(25, 0, WSOL, USDC);
        other.data.pop();
        assert_eq!(decode_pair(&other), None);
        let mut other = lb_pair(25, 0, WSOL, USDC);
        other.data.push(0);
        assert_eq!(decode_pair(&other), None);
        let mut other = lb_pair(25, 0, WSOL, USDC);
        other.data[..8].copy_from_slice(&BIN_ARRAY);
        assert_eq!(decode_pair(&other), None);
        assert_eq!(decode_pair(&lb_pair(0, 0, WSOL, USDC)), None);
        assert_eq!(decode_pair(&whirlpool(4, 1, ONE_X64, 0, WSOL, USDC)), None);
        assert_eq!(decode_pool(&lb_pair(25, 0, WSOL, USDC)), None);
    }

    #[test]
    fn bin_arrays_are_found_where_the_program_puts_them() {
        // Two real arrays (11 Dec 2026): the active bins of Meteora's
        // SOL/USDC pairs at bin steps 4 (bin -7,145) and 10 (bin -2,858).
        assert_eq!(
            b58(&bin_array_address(
                &key("5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6"),
                -103
            )),
            "DNjZq2BSciHvkHNY7WSijwpYSLKBcKRNFz5G1Gjm3aY7"
        );
        assert_eq!(
            b58(&bin_array_address(
                &key("BGm1tav58oGcsQJehL9WXBFXF7D27vZsKefj4xJKD5Y"),
                -41
            )),
            "2QCcp5NpkXzUk8Ch9GTtWEUorviJDnDPG9FFPkQY8S4n"
        );
        // Seventy bins an array, counted from zero by floor.
        assert_eq!(bin_arrays(-7_145, -7_145), [-103]);
        assert_eq!(bin_arrays(-2_858, -2_858), [-41]);
        assert_eq!(bin_arrays(-71, -70), [-2, -1]);
        assert_eq!(bin_arrays(-70, 69), [-1, 0]);
        assert_eq!(bin_arrays(0, 70), [0, 1]);
        // At bin step 4 a 2% fall is 50 bins: 1.0004^-50 = 0.98020, but
        // 1.0004^-51 = 0.97981.
        let pair = decode_pair(&lb_pair(4, -7_145, WSOL, USDC)).unwrap();
        assert_eq!(bin_range(&pair, true, 200), (-7_195, -7_145));
        assert_eq!(bin_range(&pair, false, 200), (-7_145, -7_095));
        assert_eq!(bin_arrays(-7_195, -7_145), [-103]);
        assert_eq!(bin_arrays(-7_145, -7_095), [-103, -102]);
    }

    #[test]
    fn bin_arrays_decode_only_for_their_pair_and_index() {
        let pair = decode_pair(&lb_pair(100, 0, TOKEN, USDC)).unwrap();
        let array = bin_array(POOL, 100, -1, &[(-1, 0, 2_000), (-70, 0, 7)]);
        let bins = decode_bins(&key(POOL), &pair, -1, &array).unwrap();
        assert_eq!(bins.len(), 70);
        assert_eq!((bins[0], bins[69]), ((-70, 0, 7), (-1, 0, 2_000)));
        assert_eq!(decode_bins(&key(POOL), &pair, 0, &array), None);
        assert_eq!(decode_bins(&key(TOKEN), &pair, -1, &array), None);
        // An array of unused bins (no prices) is still that index's only.
        let unused = bin_array(POOL, 100, -1, &[]);
        assert!(decode_bins(&key(POOL), &pair, -1, &unused).is_some());
        assert_eq!(decode_bins(&key(POOL), &pair, 0, &unused), None);
        let mut moved = array.clone();
        moved.owner = key(WHIRLPOOL_PROGRAM);
        assert_eq!(decode_bins(&key(POOL), &pair, -1, &moved), None);
        let mut short = array.clone();
        short.data.pop();
        assert_eq!(decode_bins(&key(POOL), &pair, -1, &short), None);
        // A stored price that is not its bin's: the pair read with another
        // bin step, as a misread would.
        let other = decode_pair(&lb_pair(25, 0, TOKEN, USDC)).unwrap();
        assert_eq!(decode_bins(&key(POOL), &other, -1, &array), None);
    }

    #[test]
    fn a_bin_walk_matches_the_hand_calculation() {
        // Bin step 100 (1%), active bin 0. Selling X, its price falls 2% by
        // bin -2 (1.01^-2 = 0.98030) but not -3 (0.97059): by hand, the Y of
        // bins 0, -1 and -2 is 1,000 + 2,000 + 3,000 = 6,000 atoms, and bin
        // -3's 9,000 lies past the impact. Selling Y, the X of bins 0, 1 and
        // 2: 500 + 700 + 900 = 2,100; bin 3's 5,000 lies past it.
        let pair = decode_pair(&lb_pair(100, 0, TOKEN, USDC)).unwrap();
        assert_eq!(bin_range(&pair, true, 200), (-2, 0));
        assert_eq!(bin_range(&pair, false, 200), (0, 2));
        let bins = [
            (-3, 0, 9_000),
            (-2, 0, 3_000),
            (-1, 0, 2_000),
            (0, 500, 1_000),
            (1, 700, 0),
            (2, 900, 0),
            (3, 5_000, 0),
        ];
        let sold = walk_bins(&pair, &bins, true, 200);
        assert_eq!((sold.atoms, sold.crossed), (6_000.0, 2));
        let sold = walk_bins(&pair, &bins, false, 200);
        assert_eq!((sold.atoms, sold.crossed), (2_100.0, 2));
        // At 3% bin -3 is within reach (1.01^-3 = 0.97059 >= 0.97).
        assert_eq!(walk_bins(&pair, &bins, true, 300).atoms, 15_000.0);
        // An empty bin in the way is crossed for nothing.
        let gap = [(0, 0, 1_000), (-1, 0, 0), (-2, 0, 3_000)];
        let sold = walk_bins(&pair, &gap, true, 200);
        assert_eq!((sold.atoms, sold.crossed), (4_000.0, 1));
    }

    #[tokio::test]
    async fn read_walks_a_dlmm_pair_of_the_token_and_its_quote() {
        // A fixture directory with one pair, TOKEN (X) against USDC (Y) at
        // bin step 100 with bin 0 active, and its arrays -1 and 0.
        let dir = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../target/test-fixtures/onchain-dlmm"
        ));
        std::fs::create_dir_all(&dir).unwrap();
        write_account(&dir, POOL, &lb_pair(100, 0, TOKEN, USDC));
        let below = bin_array(
            POOL,
            100,
            -1,
            &[(-3, 0, 9_000), (-2, 0, 3_000), (-1, 0, 2_000)],
        );
        let above = bin_array(POOL, 100, 0, &[(0, 500, 1_000), (1, 700, 0), (2, 900, 0)]);
        let pool = key(POOL);
        write_account(&dir, &b58(&bin_array_address(&pool, -1)), &below);
        write_account(&dir, &b58(&bin_array_address(&pool, 0)), &above);
        let source = Source::Dir(dir.clone());
        let want = |mint: &str, quote: &str| Want {
            pool: POOL.into(),
            mint: mint.into(),
            quote_mint: quote.into(),
        };
        // The hand calculation's 6,000 atoms of USDC.
        let walked = read(&source, &[want(TOKEN, USDC)], 200).await.unwrap();
        assert!(close(
            walked[&(POOL.into(), TOKEN.into())].quote,
            6_000.0 / 1e6,
            1e-12
        ));
        assert_eq!(walked[&(POOL.into(), TOKEN.into())].crossed, 2);
        // Priced in SOL by the caller, or for another token: not this pair.
        for wrong in [want(TOKEN, WSOL), want(WSOL, USDC)] {
            assert!(
                read(&source, std::slice::from_ref(&wrong), 200)
                    .await
                    .unwrap()
                    .is_empty(),
                "{wrong:?}"
            );
        }
        // An array that is not the pair's leaves the pair unwalked.
        let stranger = bin_array(TOKEN, 100, 0, &[(0, 500, 1_000)]);
        write_account(&dir, &b58(&bin_array_address(&pool, 0)), &stranger);
        assert!(read(&source, &[want(TOKEN, USDC)], 200)
            .await
            .unwrap()
            .is_empty());
    }

    /// Meteora's SOL/USDC pairs at bin steps 4 and 10 as mainnet holds them
    /// now: each decodes, its arrays are where the program put them and name
    /// it, every stored price is its bin's, and a 2% sale of SOL pays a
    /// positive number of USDC. Reads only.
    #[tokio::test]
    #[ignore = "reads Solana's public mainnet RPC"]
    async fn the_sol_usdc_dlmm_pairs_read_from_mainnet() {
        let rpc = Rpc::new(crate::source::PUBLIC_RPC).unwrap();
        let keys = [
            key("5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6"),
            key("BGm1tav58oGcsQJehL9WXBFXF7D27vZsKefj4xJKD5Y"),
        ];
        let accounts = fetch(&rpc, &keys).await.unwrap();
        for (address, account) in keys.iter().zip(accounts) {
            let pair = decode_pair(&account.expect("the pair exists")).expect("a pair");
            assert_eq!((pair.mint_x, pair.mint_y), (key(WSOL), key(USDC)));
            let (lo, hi) = bin_range(&pair, true, 200);
            let indexes = bin_arrays(lo, hi);
            let arrays: Vec<Pubkey> = indexes
                .iter()
                .map(|index| bin_array_address(address, *index))
                .collect();
            let mut bins = vec![];
            for (index, array) in indexes.iter().zip(fetch(&rpc, &arrays).await.unwrap()) {
                if let Some(array) = array {
                    bins.extend(
                        decode_bins(address, &pair, *index, &array).expect("its own array"),
                    );
                }
            }
            let sold = walk_bins(&pair, &bins, true, 200);
            println!(
                "bin step {}: {} arrays, {} bins past the active one paid",
                pair.bin_step,
                indexes.len(),
                sold.crossed
            );
            assert!(sold.atoms > 0.0);
        }
    }

    /// The pools RPC is someone else's server. An answer with fewer
    /// accounts than were asked for must be an error, which a pass notes
    /// before it falls back to the tapes: a panic in a depth pass ends the
    /// whole service (`run` returns on the depth task's end).
    #[tokio::test]
    async fn an_rpc_answer_short_of_the_keys_asked_is_an_error() {
        use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
        use feed_kit::{budget::Budget, client::Client, plan::Plan};
        // The pool comes back; of the two tick arrays its sale reaches
        // (tick 0 down, spacing 4), one is left out.
        let pool = whirlpool(4, 1_000_000_000_000, ONE_X64, 0, TOKEN, USDC);
        let clmm = decode_pool(&pool).unwrap();
        let (lo, hi) = tick_range(&clmm, true, 200);
        assert_eq!(array_starts(&clmm, lo, hi).len(), 2);
        let found = json!({"data": [B64.encode(&pool.data), "base64"], "owner": WHIRLPOOL_PROGRAM, "lamports": 1, "executable": false, "rentEpoch": 0});
        let app = axum::Router::new().route(
            "/",
            axum::routing::post(move |axum::Json(body): axum::Json<Value>| {
                let found = found.clone();
                async move {
                    let asked = body["params"][0].as_array().unwrap().len();
                    let value = if asked == 1 {
                        vec![found]
                    } else {
                        vec![Value::Null; asked - 1]
                    };
                    axum::Json(json!({"jsonrpc": "2.0", "id": body["id"], "result": {"context": {"slot": 1}, "value": value}}))
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = Client::new(
            Plan::from_vars(None, None).unwrap(),
            std::sync::Arc::new(Budget::new(30, 10_000)),
        )
        .unwrap();
        let source = Source::live(client, Duration::from_secs(1))
            .with_chain(&url)
            .unwrap();
        let want = Want {
            pool: POOL.into(),
            mint: TOKEN.into(),
            quote_mint: USDC.into(),
        };
        assert!(read(&source, &[want], 200).await.is_err());
    }

    #[test]
    fn a_tick_exactly_at_the_price_is_crossed_first_going_down() {
        // The pool sits exactly on tick 0, whose liquidity it holds: going
        // down, tick 0 is crossed at once and leaves L - net.
        let pool = decode_pool(&whirlpool(1, 1_000, ONE_X64, 0, TOKEN, USDC)).unwrap();
        let sold = walk(&pool, &[(0, 400)], true, 200).unwrap();
        assert_eq!(sold.crossed, 1);
        assert!(close(sold.atoms, 600.0 * (1.0 - 0.98f64.sqrt()), 1e-9));
    }
}
