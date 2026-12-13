// The Worker supplies a fixed market universe. Reuse the native service's
// selection and history calculations without bundling a fixture or an API key.
#![allow(dead_code)]
mod history;
mod rebalance;
mod reporter;
use indexmath::{
    depth::{self, Measure},
    rules::Rule,
};
use rebalance::Candidate;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

type Pubkey = [u8; 32];
fn pubkey(key: &str) -> Result<Pubkey, ()> {
    bs58::decode(key)
        .into_vec()
        .map_err(|_| ())?
        .try_into()
        .map_err(|_| ())
}

#[derive(Deserialize)]
struct Market {
    rule: String,
    category: String,
    as_of: u64,
    tokens: Vec<Token>,
    closes: HashMap<String, Vec<(u64, f64)>>,
}
#[derive(Deserialize)]
struct Token {
    mint: String,
    name: String,
    symbol: String,
    price: f64,
    cap: f64,
    fdv: Option<f64>,
    pools: Vec<Reserve>,
}
#[derive(Deserialize)]
struct Reserve {
    address: String,
    dex: String,
    quote: String,
    created: u64,
    liquidity: f64,
    volume: f64,
    price: f64,
}

fn evaluate(bytes: &[u8]) -> anyhow::Result<Value> {
    let market: Market = serde_json::from_slice(bytes)?;
    let rule = Rule::parse(&market.rule).map_err(|err| anyhow::anyhow!("Invalid rule: {err:?}"))?;
    if rule.universe.categories != [market.category]
        || !rule.universe.include.is_empty()
        || !rule.filter.checks.is_empty()
        || rule.universe.megafilter.is_some()
    {
        anyhow::bail!(
            "Choose one of the listed sectors. Custom mints and screening are unavailable."
        );
    }
    let mut candidates = vec![];
    let mut tokens = vec![];
    for token in market.tokens {
        let pools: Vec<_> = token
            .pools
            .iter()
            .map(|row| {
                let hours = market.as_of.saturating_sub(row.created) as f64 / 3600.;
                depth::Pool {
                    address: row.address.clone(),
                    quote_mint: row.quote.clone(),
                    age_hours: (hours >= rule.filter.pool_age_h_min as f64).then_some(hours),
                    quote_usd: Some(row.liquidity),
                    volume_24h_usd: row.volume,
                    concentrated: true,
                    recent_adds_usd: 0.,
                    walked_depth_usd: None,
                    tape: vec![],
                }
            })
            .collect();
        let sold = depth::sellable_value_with(&pools, rule.impact_bps, Measure::Composition);
        let mut prices = vec![];
        let mut rows = vec![];
        for row in &token.pools {
            let counted = sold.pools.iter().find(|p| p.address == row.address);
            if counted.is_some() {
                prices.push(row.price);
            }
            let method = sold
                .skipped
                .iter()
                .find(|p| p.0 == row.address)
                .map_or_else(
                    || "Reserve estimate".to_string(),
                    |p| format!("Excluded · {:?}", p.1),
                );
            rows.push(
                json!({"address":row.address,"dex":row.dex,"method":method,"trades":0,
                "seasonedUsd":counted.map_or(0., |p|p.seasoned_usd),
                "depthUsd":counted.map_or(0., |p|p.depth_usd),
                "sellableUsd":counted.map_or(0.,|p|p.usd)}),
            );
        }
        tokens.push(
            json!({"mint":token.mint,"symbol":token.symbol,"name":token.name,"priceUsd":token.price,
            "marketCapUsd":token.cap,"fdvAsCap":false,"sellableUsd":sold.usd,"pools":rows}),
        );
        candidates.push(Candidate {
            mint: token.mint,
            symbol: token.symbol,
            sellable_usd: sold.usd,
            market_cap_usd: Some(token.cap),
            fdv_usd: token.fdv,
            was_member: false,
            priceable: reporter::priceable(Some(token.price), reporter::dispersion_bps(&prices)),
        });
    }
    let selection = rebalance::select(&rule, &candidates);
    let weights: Vec<_> = selection
        .constituents
        .iter()
        .map(|c| (c.mint.clone(), c.w_sell_bps, c.w_cap_bps))
        .collect();
    let history = if selection.active {
        history::backtest(&weights, &market.closes)
    } else {
        vec![]
    };
    let p = rule.params();
    Ok(json!({"canonicalRule":rule.canonical(),
       "params":{"minN":p.min_n,"topN":p.top_n,"capBps":p.cap_bps,"impactBps":p.impact_bps},
       "snapshot":{"asOf":market.as_of,"impactBps":rule.impact_bps,"tokens":tokens,"selection":selection,
           "notes":["Constant-product reserve estimate. Concentrated liquidity, fees and private quotes may change execution."]},
       "change7d":history::change(&history,7).map(|change|change.0),"history":history,
       "attribution":"Data by CoinGecko API. On-chain data provided by GeckoTerminal."}))
}

const LIMIT: usize = 131072;
#[no_mangle]
pub fn input() -> *mut u8 {
    vec![0u8; LIMIT].leak().as_mut_ptr()
}
#[no_mangle]
pub unsafe fn preview(ptr: *mut u8, len: usize) -> u64 {
    let request = std::slice::from_raw_parts(ptr, len.min(LIMIT));
    let response = evaluate(request).unwrap_or_else(|e| json!({"error":e.to_string()}));
    let bytes = response.to_string().into_bytes().leak();
    ((bytes.len() as u64) << 32) | bytes.as_ptr() as u64
}
