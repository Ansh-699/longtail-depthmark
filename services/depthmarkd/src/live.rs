//! Every CoinGecko document the service decodes, read from the live API.
//! Ignored by default: they need `COINGECKO_API_KEY` (and `COINGECKO_PLAN`)
//! and spend about ten calls, plus one public Jupiter quote. They assert
//! that each field the service reads is present and has the shape it
//! expects, and store nothing.
//!
//! ```sh
//! set -a; . <file holding the key>; set +a
//! CG_MONTHLY_BUDGET=20 cargo test -p depthmarkd live -- --ignored --nocapture --test-threads=1
//! ```

use std::{collections::HashSet, sync::Arc, time::Duration};

use feed_kit::{budget::Budget, client::Client, plan::Plan};
use indexmath::depth::{self, Side};
use serde_json::Value;

use crate::{cg, jupiter::Jupiter, snapshot::MULTI, source::Source};

/// The sectors `docs/depth-audit.md` was run on.
pub const AUDIT_CATEGORIES: [&str; 3] = ["solana-meme-coins", "ai-agents", "xstocks-ecosystem"];

fn client() -> Client {
    let plan = Plan::from_env().expect("COINGECKO_API_KEY");
    let budget = Arc::new(Budget::from_env(plan.kind).expect("budget"));
    Client::new(plan, budget).expect("client")
}

fn live() -> Source {
    Source::live(client(), Duration::from_secs(600))
}

/// The attribute names of a resource, for the log: names only, no values.
fn keys(value: &Value) -> Vec<&str> {
    value
        .as_object()
        .map(|object| object.keys().map(String::as_str).collect())
        .unwrap_or_default()
}

#[tokio::test]
#[ignore = "needs COINGECKO_API_KEY; spends live calls"]
async fn a_sector_from_coins_to_candles() {
    let source = live();

    // coins/list with platforms, and one sector's markets.
    let list = source
        .get("coins/list", &[("include_platform", "true")])
        .await
        .expect("coins/list");
    let rows = list.as_array().expect("coins/list is an array");
    assert!(rows.len() > 1_000, "{} coins", rows.len());
    let with_solana = rows
        .iter()
        .filter(|coin| coin["id"].is_string() && coin["platforms"]["solana"].is_string())
        .count();
    assert!(with_solana > 100, "{with_solana} coins with a Solana mint");
    let markets = source
        .get(
            "coins/markets",
            &[
                ("vs_currency", "usd"),
                ("category", AUDIT_CATEGORIES[0]),
                ("order", "market_cap_desc"),
                ("per_page", "20"),
                ("page", "1"),
            ],
        )
        .await
        .expect("coins/markets");
    println!("coins/markets row: {:?}", keys(&markets[0]));
    let universe = cg::join_universe(&markets, &list).expect("the sector joins");
    assert!(universe.len() >= 5, "{} Solana coins", universe.len());
    let capped = universe
        .iter()
        .filter(|coin| coin.market_cap_usd.is_some() && !coin.symbol.is_empty())
        .count();
    assert!(
        capped * 10 >= universe.len() * 8,
        "{capped} of {} with a cap",
        universe.len()
    );

    // tokens/multi with top pools.
    let mints: Vec<&str> = universe
        .iter()
        .take(5)
        .map(|coin| coin.mint.as_str())
        .collect();
    let document = source
        .get(
            &format!(
                "onchain/networks/{}/tokens/multi/{}",
                cg::NETWORK,
                mints.join(",")
            ),
            &[("include", "top_pools")],
        )
        .await
        .expect("tokens/multi");
    println!(
        "token attributes: {:?}",
        keys(&document["data"][0]["attributes"])
    );
    let tokens = cg::tokens(&document).expect("tokens decode");
    assert_eq!(tokens.len(), mints.len(), "one row a mint");
    for token in &tokens {
        assert!(mints.contains(&token.address.as_str()));
        assert!(
            cg::positive(token.price_usd).is_some(),
            "{}: price",
            token.address
        );
        assert!(token.decimals.is_some(), "{}: decimals", token.address);
        assert!(!cg::symbol(token).is_empty(), "{}: symbol", token.address);
        assert!(!token.top_pools.is_empty(), "{}: top pools", token.address);
        assert!(
            cg::positive(token.fdv_usd)
                .or(cg::positive(token.market_cap_usd))
                .is_some(),
            "{}: a cap or an FDV",
            token.address
        );
    }

    // pools/multi with composition: every field the depth method reads.
    let wanted: Vec<&str> = tokens
        .iter()
        .flat_map(|token| token.top_pools.iter().take(2))
        .map(String::as_str)
        .take(MULTI)
        .collect();
    let document = source
        .get(
            &format!(
                "onchain/networks/{}/pools/multi/{}",
                cg::NETWORK,
                wanted.join(",")
            ),
            &[
                ("include", "base_token,quote_token,dex"),
                ("include_composition", "true"),
            ],
        )
        .await
        .expect("pools/multi");
    println!(
        "pool attributes: {:?}",
        keys(&document["data"][0]["attributes"])
    );
    let pools = cg::pools(&document).expect("pools decode");
    assert_eq!(pools.len(), wanted.len(), "every pool has both tokens");
    let mut dexes = HashSet::new();
    for pool in &pools {
        assert!(!pool.dex.is_empty(), "{}: dex", pool.address);
        assert!(
            pool.created_at.is_some(),
            "{}: pool_created_at",
            pool.address
        );
        assert!(
            pool.base_liquidity_usd.is_some() && pool.quote_liquidity_usd.is_some(),
            "{}: composition",
            pool.address
        );
        assert!(
            pool.base_price_usd.is_some() && pool.quote_price_usd.is_some(),
            "{}: prices",
            pool.address
        );
        assert!(
            tokens
                .iter()
                .any(|t| t.address == pool.base_mint || t.address == pool.quote_mint),
            "{}: holds one of the tokens",
            pool.address
        );
        dexes.insert(pool.dex.clone());
    }
    println!("dexes seen: {dexes:?}");

    // trades: the tape is newest first by block, and both sides decode.
    let pool = pools
        .iter()
        .find(|pool| depth::is_quote(&pool.quote_mint) && pool.volume_24h_usd > 1_000.0)
        .expect("a pool quoted in USDC, USDT or SOL with volume");
    let mint = &pool.base_mint;
    let document = source
        .get(
            &format!(
                "onchain/networks/{}/pools/{}/trades",
                cg::NETWORK,
                pool.address
            ),
            &[],
        )
        .await
        .expect("trades");
    println!(
        "trade attributes: {:?}",
        keys(&document["data"][0]["attributes"])
    );
    let blocks: Vec<u64> = document["data"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|row| row["attributes"]["block_number"].as_u64())
        .collect();
    assert!(
        blocks.windows(2).all(|pair| pair[0] >= pair[1]),
        "newest first"
    );
    let trades = cg::trades(&document, mint).expect("trades decode");
    assert!(
        trades.len() * 10 >= blocks.len() * 9,
        "{} of {} rows read",
        trades.len(),
        blocks.len()
    );
    assert!(trades.iter().all(|t| t.usd >= 0.0 && t.price_usd > 0.0));
    assert!(
        trades.iter().any(|t| t.side == Side::Sell) && trades.iter().any(|t| t.side == Side::Buy)
    );
    // Oldest first after decoding, so a sell is paired with the trade
    // before it.
    assert!(
        trades.windows(2).all(|pair| pair[0].time <= pair[1].time),
        "oldest first"
    );

    // A month of daily candles.
    let document = source
        .get(
            &format!(
                "onchain/networks/{}/pools/{}/ohlcv/day",
                cg::NETWORK,
                pool.address
            ),
            &[("aggregate", "1"), ("limit", "30"), ("currency", "usd")],
        )
        .await
        .expect("ohlcv");
    let closes = cg::closes(&document).expect("candles decode");
    assert!(
        !closes.is_empty() && closes.len() <= 30,
        "{} closes",
        closes.len()
    );
    assert!(
        closes.windows(2).all(|pair| pair[0].0 < pair[1].0),
        "oldest first"
    );
}

#[tokio::test]
#[ignore = "needs COINGECKO_API_KEY; spends live calls"]
async fn the_constant_product_dex_ids_exist() {
    let client = client();
    let mut ids = vec![];
    for page in 1..=5u32 {
        let document: Value = client
            .get(
                &format!("onchain/networks/{}/dexes", cg::NETWORK),
                &[("page", &page.to_string())],
            )
            .await
            .expect("dexes");
        let rows = document["data"].as_array().expect("a list of dexes");
        ids.extend(rows.iter().filter_map(|row| {
            Some((
                row["id"].as_str()?.to_string(),
                row["attributes"]["name"].as_str()?.to_string(),
            ))
        }));
        if rows.len() < 100 {
            break;
        }
    }
    println!("{} Solana dexes: {ids:?}", ids.len());
    for dex in cg::CONSTANT_PRODUCT_DEXES {
        assert!(
            ids.iter().any(|(id, _)| id == dex),
            "{dex} is not a GeckoTerminal dex id"
        );
    }
}

#[tokio::test]
#[ignore = "needs COINGECKO_API_KEY; spends live calls"]
async fn the_audited_categories_exist() {
    let document: Value = client()
        .get("coins/categories/list", &[])
        .await
        .expect("categories");
    let ids: Vec<&str> = document
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|row| row["category_id"].as_str())
        .collect();
    assert!(ids.len() > 100, "{} categories", ids.len());
    let near: Vec<&&str> = ids
        .iter()
        .filter(|id| {
            ["solana-meme", "ai-agent", "xstock"]
                .iter()
                .any(|part| id.contains(part))
        })
        .collect();
    println!("nearby category ids: {near:?}");
    for category in AUDIT_CATEGORIES {
        assert!(ids.contains(&category), "no category {category}");
    }
}

#[tokio::test]
#[ignore = "spends one call on Jupiter's public quote API"]
async fn a_jupiter_quote_has_the_fields_the_audit_reads() {
    // A dollar or two of BONK into USDC.
    let quote = Jupiter::public()
        .expect("client")
        .quote(
            "DezXAZ8z7PnrnRJjz3wXBoRgixCa6xjnB7YaB1pPB263",
            100_000_000_000,
        )
        .await
        .expect("a quote");
    println!("quote fields: {:?}", keys(&quote));
    assert_eq!(quote["inAmount"], "100000000000");
    assert_eq!(quote["outputMint"], depth::USDC);
    assert!(quote["outAmount"]
        .as_str()
        .and_then(|n| n.parse::<u64>().ok())
        .is_some_and(|n| n > 0));
    assert!(quote["priceImpactPct"]
        .as_str()
        .and_then(|n| n.parse::<f64>().ok())
        .is_some());
    assert!(quote["routePlan"]
        .as_array()
        .is_some_and(|route| !route.is_empty()));
    assert!(cg::parse_jupiter_quote(&quote, 1e-6).is_some());
}
