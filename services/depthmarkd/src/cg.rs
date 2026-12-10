//! CoinGecko responses as Depthmark reads them.
//!
//! The onchain documents are decoded by feed-kit (`Token`, `Pool`, `Trade`,
//! `Candle` and `CoinMarket`, whose field names its live tests check
//! against the API); this module turns them into what the depth method and
//! the selection work on. Nothing here fetches. The documents come from
//! [`crate::source::Source`]: the live API through feed-kit's client, or a
//! directory of files in the same shape.
//!
//! Endpoints (all under the plan's base URL):
//!
//! | Path | Used for |
//! | --- | --- |
//! | `coins/markets?category=` | the coins of a sector with market cap and FDV |
//! | `coins/list?include_platform=true` | coin id to Solana mint |
//! | `onchain/networks/solana/tokens/multi/{mints}` | price, decimals, market cap and FDV |
//! | `onchain/networks/solana/tokens/{mint}/pools` | the pools each token trades in |
//! | `onchain/networks/solana/pools/multi/{pools}?include_composition=true` | quote side, age, volume, DEX |
//! | `onchain/networks/solana/pools/{pool}/trades` | the tape a concentrated pool's depth is measured from |
//! | `onchain/networks/solana/pools/{pool}/ohlcv/day` | closes for the backtest |

use std::collections::HashMap;

use anyhow::Result;
use feed_kit::client::{unix_from_rfc3339, Candle, CoinMarket, Pool, Token, Trade as Swap};
use indexmath::depth::{self, Side, Trade};
use serde_json::Value;

pub const NETWORK: &str = "solana";
pub const ATTRIBUTION: &str = "Data by CoinGecko API. On-chain data provided by GeckoTerminal.";

/// DEX ids whose pools are `x * y = k` over the whole price range. Any
/// other DEX is treated as concentrated: measured from its sells or not
/// counted.
///
/// The ids were checked against GeckoTerminal's list of Solana DEXes on 10
/// Dec 2026 (`live::the_constant_product_dex_ids_exist`): Raydium's
/// constant-product pools of both programs come as `raydium` (there is no
/// `raydium-cpmm`); its concentrated ones as `raydium-clmm`.
// ponytail: which of the listed DEXes are constant product is still
// judgement (the API does not say); a missing id only moves a pool to the
// measured path, never to a formula that does not fit it.
pub const CONSTANT_PRODUCT_DEXES: [&str; 3] = ["raydium", "pumpswap", "fluxbeam"];

pub fn is_constant_product(dex: &str) -> bool {
    CONSTANT_PRODUCT_DEXES.contains(&dex)
}

/// A dollar figure the API may send as zero or leave out: `None` unless
/// positive.
pub fn positive(value: Option<f64>) -> Option<f64> {
    value.filter(|n| *n > 0.0)
}

/// One coin of a sector.
#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub coin_id: String,
    pub symbol: String,
    pub name: String,
    pub mint: String,
    /// Market cap; FDV where CoinGecko has no circulating supply.
    pub market_cap_usd: Option<f64>,
    /// True when `market_cap_usd` is the FDV.
    pub fdv_as_cap: bool,
    pub fdv_usd: Option<f64>,
}

/// The coins of a `coins/markets` page that have a Solana mint in
/// `coins/list?include_platform=true`.
pub fn join_universe(markets: &Value, coins_list: &Value) -> Result<Vec<Listed>> {
    let mints: HashMap<&str, &str> = coins_list
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("coins/list is an array of coins"))?
        .iter()
        .filter_map(|coin| {
            let mint = coin["platforms"][NETWORK].as_str()?;
            (!mint.is_empty()).then_some((coin["id"].as_str()?, mint))
        })
        .collect();
    let rows: Vec<CoinMarket> = serde_json::from_value(markets.clone())?;
    Ok(rows
        .into_iter()
        .filter_map(|row| {
            let mint = mints.get(row.id.as_str())?;
            let fdv_usd = positive(row.fully_diluted_valuation);
            let cap = positive(row.market_cap);
            Some(Listed {
                symbol: row.symbol.to_uppercase(),
                mint: mint.to_string(),
                market_cap_usd: cap.or(fdv_usd),
                fdv_as_cap: cap.is_none() && fdv_usd.is_some(),
                fdv_usd,
                coin_id: row.id,
                name: row.name,
            })
        })
        .collect())
}

/// The tokens of a `tokens/multi` document.
pub fn tokens(document: &Value) -> Result<Vec<Token>> {
    Token::list_from_json(document)
}

/// A token's symbol as the tables print it.
pub fn symbol(token: &Token) -> String {
    token.symbol.as_deref().unwrap_or_default().to_uppercase()
}

/// A pool of `pools/multi`, before it is looked at from one token's side.
#[derive(Clone, Debug, PartialEq)]
pub struct PoolInfo {
    pub address: String,
    pub dex: String,
    pub base_mint: String,
    pub quote_mint: String,
    pub created_at: Option<u64>,
    pub base_price_usd: Option<f64>,
    pub quote_price_usd: Option<f64>,
    /// Only with `include_composition=true`.
    pub base_liquidity_usd: Option<f64>,
    pub quote_liquidity_usd: Option<f64>,
    /// Both sides together.
    pub reserve_usd: Option<f64>,
    pub volume_24h_usd: f64,
}

/// The pools of a `pools/multi` document. A pool without both tokens is
/// dropped: it cannot be looked at from either side.
pub fn pools(document: &Value) -> Result<Vec<PoolInfo>> {
    Ok(Pool::list_from_json(document)?
        .into_iter()
        .filter_map(|pool| {
            Some(PoolInfo {
                dex: pool.dex.unwrap_or_default(),
                base_mint: pool.base_token?,
                quote_mint: pool.quote_token?,
                created_at: pool.created_at.as_deref().and_then(unix_from_rfc3339),
                base_price_usd: pool.base_price_usd,
                quote_price_usd: pool.quote_price_usd,
                base_liquidity_usd: pool.base_liquidity_usd,
                quote_liquidity_usd: pool.quote_liquidity_usd,
                reserve_usd: pool.reserve_usd,
                volume_24h_usd: pool.volume_usd_h24.unwrap_or(0.0),
                address: pool.address,
            })
        })
        .collect())
}

/// The trades of a pool that bought or sold `mint`, oldest first, with the
/// price of `mint` each executed at. A row that names neither side as
/// `mint`, or lacks a number, is dropped; a document that is not a list of
/// trades is an error.
///
/// The API lists the newest first, by block and within a block (the live
/// test checks the blocks). Timestamps are whole seconds and a busy pool
/// trades several times a second, so the order of the list is the only
/// record of which trade came just before a sell: it is reversed here, and
/// sorting by block keeps it within a block.
pub fn trades(document: &Value, mint: &str) -> Result<Vec<Trade>> {
    let mut swaps = Swap::list_from_json(document)?;
    swaps.reverse();
    swaps.sort_by_key(|swap| swap.block_number);
    Ok(swaps
        .iter()
        .filter_map(|swap| {
            let (side, price) = if swap.from_token.as_deref() == Some(mint) {
                (Side::Sell, swap.price_from_usd)
            } else if swap.to_token.as_deref() == Some(mint) {
                (Side::Buy, swap.price_to_usd)
            } else {
                return None;
            };
            Some(Trade {
                time: unix_from_rfc3339(swap.block_timestamp.as_deref()?)?,
                side,
                usd: swap.volume_usd?,
                price_usd: price?,
            })
        })
        .collect())
}

/// `pool` as the depth method sees it from the side of `mint`: the other
/// token is the quote. `None` when `mint` is not in the pool.
pub fn depth_pool(
    pool: &PoolInfo,
    mint: &str,
    trades: &[Trade],
    now_s: u64,
) -> Option<depth::Pool> {
    let (quote_mint, quote_usd) = if pool.base_mint == mint {
        (&pool.quote_mint, pool.quote_liquidity_usd)
    } else if pool.quote_mint == mint {
        (&pool.base_mint, pool.base_liquidity_usd)
    } else {
        return None;
    };
    Some(depth::Pool {
        address: pool.address.clone(),
        concentrated: !is_constant_product(&pool.dex),
        quote_mint: quote_mint.clone(),
        age_hours: pool
            .created_at
            .map(|created| now_s.saturating_sub(created) as f64 / 3_600.0),
        quote_usd,
        // No CoinGecko endpoint lists liquidity events: seasoning rests on
        // the pool's age alone until one does.
        recent_adds_usd: 0.0,
        volume_24h_usd: pool.volume_24h_usd,
        tape: trades.to_vec(),
        walked_depth_usd: None,
    })
}

/// The price of `mint` in a pool, in dollars.
pub fn pool_price(pool: &PoolInfo, mint: &str) -> Option<f64> {
    positive(if pool.base_mint == mint {
        pool.base_price_usd
    } else if pool.quote_mint == mint {
        pool.quote_price_usd
    } else {
        None
    })
}

/// Daily closes of a pool, oldest first: `(unix seconds, close)`.
pub fn closes(document: &Value) -> Result<Vec<(u64, f64)>> {
    let mut closes: Vec<(u64, f64)> = Candle::list_from_json(document)?
        .into_iter()
        .filter(|candle| candle.close > 0.0 && candle.close.is_finite())
        .map(|candle| (candle.time, candle.close))
        .collect();
    closes.sort_by_key(|(time, _)| *time);
    Ok(closes)
}

/// A number Jupiter sends as a string or a number.
fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(n) => n.as_f64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

/// One aggregator quote in Jupiter's quote shape: `outAmount` in the quote
/// token's atoms and `priceImpactPct` as a fraction in a string.
/// `out_usd_per_atom` turns the amount into dollars (1e-6 for USDC).
pub fn parse_jupiter_quote(quote: &Value, out_usd_per_atom: f64) -> Option<depth::Quote> {
    Some(depth::Quote {
        usd_out: number(&quote["outAmount"])? * out_usd_per_atom,
        execution_impact: number(&quote["priceImpactPct"])?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MINT: &str = "Thin111111111111111111111111111111111111111";

    fn pool_document() -> Value {
        json!({"data": [{
            "id": "solana_Pool1111111111111111111111111111111111111",
            "type": "pool",
            "attributes": {
                "base_token_price_usd": "0.0000213",
                "quote_token_price_usd": "61.64",
                "address": "Pool1111111111111111111111111111111111111",
                "name": "THIN / SOL",
                "pool_created_at": "2026-11-01T08:30:00Z",
                "volume_usd": {"h24": "4310.77"},
                "reserve_in_usd": "25480.12",
                "base_token_liquidity_usd": "12790.02",
                "quote_token_liquidity_usd": "12690.10"
            },
            "relationships": {
                "base_token": {"data": {"id": format!("solana_{MINT}"), "type": "token"}},
                "quote_token": {"data": {"id": format!("solana_{}", depth::WSOL), "type": "token"}},
                "dex": {"data": {"id": "raydium", "type": "dex"}}
            }
        }, {"id": "solana_broken", "attributes": {"address": "Broken"}, "relationships": {}}]})
    }

    #[test]
    fn a_pool_is_read_from_the_side_of_the_token() {
        let pools = pools(&pool_document()).unwrap();
        // The row without tokens is dropped.
        assert_eq!(pools.len(), 1);
        let created = unix_from_rfc3339("2026-11-01T08:30:00Z").unwrap();
        let seen = depth_pool(&pools[0], MINT, &[], created + 100 * 3_600).unwrap();
        assert_eq!(seen.quote_mint, depth::WSOL);
        assert_eq!(seen.quote_usd, Some(12_690.10));
        assert_eq!(seen.age_hours, Some(100.0));
        assert_eq!(seen.volume_24h_usd, 4_310.77);
        assert!(!seen.concentrated);
        assert_eq!(pool_price(&pools[0], MINT), Some(0.0000213));

        // From the other token's side the quote is THIN.
        let other = depth_pool(&pools[0], depth::WSOL, &[], created).unwrap();
        assert_eq!(
            (other.quote_mint.as_str(), other.quote_usd),
            (MINT, Some(12_790.02))
        );
        assert_eq!(pool_price(&pools[0], depth::WSOL), Some(61.64));
        // A token that is not in the pool has no side.
        assert!(depth_pool(&pools[0], depth::USDC, &[], created).is_none());
        assert_eq!(pool_price(&pools[0], depth::USDC), None);

        // Without a composition or a creation time the pool is ineligible
        // downstream, not guessed at.
        let mut bare = pools[0].clone();
        bare.quote_liquidity_usd = None;
        bare.created_at = None;
        let seen = depth_pool(&bare, MINT, &[], created).unwrap();
        assert_eq!((seen.quote_usd, seen.age_hours), (None, None));
    }

    #[test]
    fn only_known_constant_product_dexes_use_the_formula() {
        assert!(is_constant_product("raydium"));
        assert!(is_constant_product("pumpswap"));
        for dex in [
            "orca",
            "raydium-clmm",
            "meteora",
            "byreal",
            "",
            "something-new",
        ] {
            assert!(!is_constant_product(dex), "{dex}");
        }
    }

    #[test]
    fn trades_take_the_tokens_side_and_price() {
        let trade = |from: &str, to: &str, from_price: &str, to_price: &str, usd: Value| {
            json!({"attributes": {
                "from_token_address": from, "to_token_address": to,
                "price_from_in_usd": from_price, "price_to_in_usd": to_price,
                "volume_in_usd": usd, "block_timestamp": "2026-12-09T12:41:49Z", "kind": "sell"
            }})
        };
        // Newest first, as the API lists them: the buy came before the sell.
        let document = json!({"data": [
            trade(MINT, depth::WSOL, "0.5", "61.0", json!("120.5")),
            trade(depth::WSOL, MINT, "61.1", "0.51", json!(40)),
            // Another pair's trade, a missing number, a missing time.
            trade(depth::USDC, depth::WSOL, "1", "61", json!("5")),
            trade(MINT, depth::WSOL, "0.5", "61.0", Value::Null),
            json!({"attributes": {"from_token_address": MINT, "price_from_in_usd": "0.5", "volume_in_usd": "1"}}),
        ]});
        let time = unix_from_rfc3339("2026-12-09T12:41:49Z").unwrap();
        assert_eq!(
            trades(&document, MINT).unwrap(),
            [
                Trade {
                    time,
                    side: Side::Buy,
                    usd: 40.0,
                    price_usd: 0.51
                },
                Trade {
                    time,
                    side: Side::Sell,
                    usd: 120.5,
                    price_usd: 0.5
                },
            ]
        );
        // In the same second the list order decides which trade came
        // first, and the pairing follows it: the sell is measured against
        // the small buy before it, not the other way round.
        let tape = json!({"data": [
            trade(MINT, depth::WSOL, "0.5", "61.0", json!("120.5")),
            trade(depth::WSOL, MINT, "61.1", "0.51", json!(10)),
        ]});
        let sells = depth::sells_from_trades(&trades(&tape, MINT).unwrap());
        assert_eq!(sells.len(), 1);
        assert_eq!(
            (sells[0].price_before, sells[0].price_executed),
            (0.51, 0.5)
        );
        // Blocks order trades across seconds whatever the list says.
        let block = |row: Value, number: u64| {
            let mut row = row;
            row["attributes"]["block_number"] = json!(number);
            row
        };
        let shuffled = json!({"data": [
            block(trade(depth::WSOL, MINT, "61.1", "0.51", json!(40)), 7),
            block(trade(MINT, depth::WSOL, "0.5", "61.0", json!("120.5")), 9),
        ]});
        assert_eq!(
            trades(&shuffled, MINT)
                .unwrap()
                .iter()
                .map(|t| t.side)
                .collect::<Vec<_>>(),
            [Side::Buy, Side::Sell]
        );
        // An empty tape is empty; a document that is not a tape is an
        // error, not an empty tape.
        assert!(trades(&json!({"data": []}), MINT).unwrap().is_empty());
        assert!(trades(&json!({"data": null}), MINT).is_err());
        assert!(trades(&json!({"data": [{"id": "x"}]}), MINT).is_err());
    }

    #[test]
    fn a_sector_is_joined_to_solana_mints() {
        let markets = json!([
            {"id": "alpha", "symbol": "alp", "name": "Alpha", "market_cap": 4.0e8, "fully_diluted_valuation": 9.0e8},
            {"id": "beta", "symbol": "bet", "name": "Beta", "market_cap": 0, "fully_diluted_valuation": 3.0e7},
            {"id": "gamma", "symbol": "gam", "name": "Gamma", "market_cap": null, "fully_diluted_valuation": null},
            {"id": "on-ethereum", "symbol": "eth", "name": "Elsewhere", "market_cap": 1.0e9},
            {"id": "unlisted", "symbol": "unl", "name": "Unlisted", "market_cap": 1.0e9}
        ]);
        let list = json!([
            {"id": "alpha", "platforms": {"solana": "MintAlpha"}},
            {"id": "beta", "platforms": {"solana": "MintBeta", "ethereum": "0xbeta"}},
            {"id": "gamma", "platforms": {"solana": "MintGamma"}},
            {"id": "on-ethereum", "platforms": {"ethereum": "0xabc", "solana": ""}}
        ]);
        let universe = join_universe(&markets, &list).unwrap();
        let seen: Vec<(&str, &str, Option<f64>, bool)> = universe
            .iter()
            .map(|c| {
                (
                    c.symbol.as_str(),
                    c.mint.as_str(),
                    c.market_cap_usd,
                    c.fdv_as_cap,
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("ALP", "MintAlpha", Some(4.0e8), false),
                // No market cap: the FDV stands in and is flagged.
                ("BET", "MintBeta", Some(3.0e7), true),
                // Neither: kept without a cap, for the selection to drop.
                ("GAM", "MintGamma", None, false),
            ]
        );
        // A coins/list that is not a list, or markets that are not rows.
        assert!(join_universe(&markets, &json!({"error": "x"})).is_err());
        assert!(join_universe(&json!({"error": "x"}), &list).is_err());
    }

    #[test]
    fn tokens_closes_and_quotes_decode() {
        let tokens = tokens(&json!({"data": [{
            "attributes": {"address": MINT, "symbol": "thin", "price_usd": "0.0421", "fdv_usd": "21300", "market_cap_usd": null},
            "relationships": {"top_pools": {"data": [{"id": "solana_PoolA"}, {"id": "solana_PoolB"}]}}
        }, {"attributes": {"address": "NoPrice", "price_usd": null}, "relationships": {}}]}))
        .unwrap();
        assert_eq!(tokens[0].price_usd, Some(0.0421));
        assert_eq!(
            (
                symbol(&tokens[0]).as_str(),
                tokens[0].fdv_usd,
                tokens[0].market_cap_usd
            ),
            ("THIN", Some(21_300.0), None)
        );
        assert_eq!(tokens[0].top_pools, ["PoolA", "PoolB"]);
        assert_eq!((tokens[1].price_usd, tokens[1].top_pools.len()), (None, 0));
        assert_eq!(positive(Some(0.0)), None);
        assert_eq!(positive(Some(-1.0)), None);

        // Newest first, as the API sends candles; a zero close is dropped.
        let closes = closes(&json!({"data": {"attributes": {"ohlcv_list": [
            [1_700_172_800, 1.0, 1.2, 0.9, 1.1, 5000.0],
            [1_700_086_400, 1.0, 1.2, 0.9, 1.0, 5000.0],
            [1_700_000_000, 1.0, 1.2, 0.9, 0.0, 5000.0]
        ]}}}))
        .unwrap();
        assert_eq!(closes, [(1_700_086_400, 1.0), (1_700_172_800, 1.1)]);

        let quote = parse_jupiter_quote(
            &json!({"inAmount": "1000000000", "outAmount": "4020200000", "priceImpactPct": "0.01005"}),
            1e-6,
        )
        .unwrap();
        assert_eq!((quote.usd_out, quote.execution_impact), (4_020.2, 0.01005));
        assert!(parse_jupiter_quote(&json!({"outAmount": "1"}), 1e-6).is_none());
    }
}
