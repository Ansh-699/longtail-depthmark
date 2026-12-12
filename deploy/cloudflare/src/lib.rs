// The Worker instantiates one isolated module per preview. All responses
// use the synthetic sectors shipped with the offline Depthmark release.
#![allow(dead_code)]
mod cg;
mod client;
mod history;
mod rebalance;
mod reporter;
mod snapshot;
mod source;
use history::{backtest, Point};
use indexmath::rules::Rule;
use serde_json::{json, Value};
use snapshot::Snapshot;
use source::Source;
use std::{
    future::Future,
    task::{Context, Poll, Waker},
};

type Pubkey = [u8; 32];
fn pubkey(key: &str) -> Result<Pubkey, ()> {
    bs58::decode(key)
        .into_vec()
        .map_err(|_| ())?
        .try_into()
        .map_err(|_| ())
}
mod onchain {
    use super::*;
    pub struct Want {
        pub pool: String,
        pub mint: String,
        pub quote_mint: String,
    }
    pub struct Walk {
        pub quote: f64,
    }
    // No RPC calls. Just as in the Linux demo, the fixture directory has
    // no pool accounts, so the calculation uses the recorded trade tapes.
    pub async fn read(
        _: &Source,
        _: &[Want],
        _: u16,
    ) -> anyhow::Result<std::collections::HashMap<(String, String), Walk>> {
        Ok(Default::default())
    }
}
include!("build_history.rs");

async fn evaluate(bytes: &[u8]) -> anyhow::Result<Value> {
    let body: Value = serde_json::from_slice(bytes)?;
    let text = match &body["rule"] {
        Value::String(text) => text.clone(),
        Value::Object(_) => body["rule"].to_string(),
        _ => anyhow::bail!("rule: a JSON object or its text"),
    };
    let rule = Rule::parse(&text).map_err(|e| anyhow::anyhow!("rule: {e:?}"))?;
    if !rule.filter.checks.is_empty() || rule.universe.megafilter.is_some() {
        anyhow::bail!("This service cannot verify megafilter or token checks.")
    }
    let source = Source;
    let snapshot = snapshot::build(&source, &rule, &[], 1_796_817_600).await?;
    let history = history_of(&source, &snapshot).await.unwrap_or_default();
    let p = rule.params();
    Ok(json!({"canonicalRule":rule.canonical(),
              "params":{"minN":p.min_n,"topN":p.top_n,"capBps":p.cap_bps,"impactBps":p.impact_bps},
              "snapshot":snapshot,"history":history,"attribution":cg::ATTRIBUTION}))
}
#[no_mangle]
pub fn input() -> *mut u8 {
    vec![0u8; 16384].leak().as_mut_ptr()
}
#[no_mangle]
pub unsafe fn preview(ptr: *mut u8, len: usize) -> u64 {
    let request = std::slice::from_raw_parts(ptr, len.min(16384));
    let response =
        match std::pin::pin!(evaluate(request)).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(Ok(value)) => value,
            Poll::Ready(Err(error)) => json!({"error":error.to_string()}),
            Poll::Pending => json!({"error":"Sample unavailable."}),
        };
    let bytes = response.to_string().into_bytes().leak();
    ((bytes.len() as u64) << 32) | bytes.as_ptr() as u64
}
