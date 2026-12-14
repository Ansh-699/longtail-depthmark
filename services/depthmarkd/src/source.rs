//! Where CoinGecko documents and pool accounts come from: the live API and
//! a Solana RPC, or a directory of files in the same shapes. Everything
//! downstream is the same code.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{anyhow, Context, Result};
use feed_kit::{
    budget::BudgetStatus,
    cache::Cache,
    client::Client,
    rpc::Rpc,
    solana::{b58, Pubkey},
};
use futures_util::{stream, StreamExt, TryStreamExt};
use serde_json::{json, Value};

use crate::onchain::{self, Account};

/// Solana's public mainnet RPC: where pool accounts are read unless
/// `POOLS_RPC_URL` says otherwise. Reads only.
pub const PUBLIC_RPC: &str = "https://api.mainnet-beta.solana.com";

// A process holds one or two, for its whole life: the size is no matter.
#[allow(clippy::large_enum_variant)]
pub enum Source {
    /// The API through feed-kit's client (key in a header, call budget,
    /// retries), with responses kept in memory for `ttl`: never on disk and
    /// never longer than the 24 hours CoinGecko's terms allow. Pool
    /// accounts from `chain`, a mainnet RPC; without one none are read.
    Live {
        client: Client,
        cache: Cache<String, Value>,
        chain: Option<Rpc>,
    },
    /// Files named by [`fixture_name`], and `account.<address>.json`
    /// (`{"owner", "data"}`, base64) for pool accounts.
    Dir(PathBuf),
}

impl Source {
    pub fn live(client: Client, ttl: Duration) -> Self {
        Self::Live {
            client,
            cache: Cache::new(ttl),
            chain: None,
        }
    }

    /// Reads pool accounts from the RPC at `url`.
    pub fn with_chain(self, url: &str) -> Result<Self> {
        Ok(match self {
            Self::Live { client, cache, .. } => Self::Live {
                client,
                cache,
                chain: Some(Rpc::new(url)?),
            },
            dir => dir,
        })
    }

    /// The CoinGecko call budget the live client spends from; a fixture
    /// directory has none.
    pub fn budget(&self) -> Option<BudgetStatus> {
        match self {
            Self::Live { client, .. } => Some(client.budget().status()),
            Self::Dir(_) => None,
        }
    }

    /// The accounts at `keys`, `None` where there is none (or no chain to
    /// ask).
    pub async fn accounts(&self, keys: &[Pubkey]) -> Result<Vec<Option<Account>>> {
        match self {
            Self::Live { chain: None, .. } => Ok(vec![None; keys.len()]),
            Self::Live {
                chain: Some(rpc), ..
            } => onchain::fetch(rpc, keys).await,
            Self::Dir(dir) => keys
                .iter()
                .map(|key| {
                    match std::fs::read_to_string(dir.join(format!("account.{}.json", b58(key)))) {
                        Ok(text) => onchain::account(&serde_json::from_str(&text)?),
                        Err(_) => Ok(None),
                    }
                })
                .collect(),
        }
    }

    /// Keep independent reads in order and leave request pacing to feed-kit's shared budget.
    pub async fn get_many(&self, paths: Vec<String>, query: &[(&str, &str)]) -> Result<Vec<Value>> {
        stream::iter(paths)
            .map(|path| async move { self.get(&path, query).await })
            .buffered(4)
            .try_collect()
            .await
    }

    /// `GET path?query`, as JSON.
    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value> {
        match self {
            Self::Live { client, cache, .. } => {
                let key = format!("{path}?{query:?}");
                if let Some(hit) = cache.get(&key) {
                    return Ok(hit);
                }
                let value: Value = client.get(path, query).await?;
                cache.insert(key, value.clone());
                Ok(value)
            }
            Self::Dir(dir) => {
                let name =
                    fixture_name(path, query).ok_or_else(|| anyhow!("no fixture for {path}"))?;
                let file = dir.join(&name);
                match std::fs::read_to_string(&file) {
                    Ok(text) => {
                        serde_json::from_str(&text).with_context(|| format!("{name} is not JSON"))
                    }
                    // A pool nobody recorded trades or candles for has none.
                    Err(_) if name.starts_with("trades.") => Ok(json!({"data": []})),
                    Err(_) if name.starts_with("ohlcv.") => {
                        Ok(json!({"data": {"attributes": {"ohlcv_list": []}}}))
                    }
                    Err(error) => Err(anyhow!("{}: {error}", file.display())),
                }
            }
        }
    }
}

/// The file a request is answered from in a fixture directory. The `multi`
/// endpoints map to one file whatever addresses are asked for: the caller
/// picks its rows out of the answer, as it must with the live API too.
pub fn fixture_name(path: &str, query: &[(&str, &str)]) -> Option<String> {
    let parts: Vec<&str> = path.trim_matches('/').split('/').collect();
    let value = |name: &str| query.iter().find(|(key, _)| *key == name).map(|(_, v)| *v);
    Some(match parts.as_slice() {
        ["coins", "markets"] => format!("coins-markets.{}.sample.json", value("category")?),
        ["coins", "list"] => "coins-list.sample.json".to_string(),
        ["onchain", "networks", _, "tokens", "multi", _] => "tokens-multi.sample.json".to_string(),
        ["onchain", "networks", _, "tokens", mint, "pools"] => {
            format!("token-pools.{mint}.sample.json")
        }
        ["onchain", "networks", _, "pools", "multi", _] => "pools-multi.sample.json".to_string(),
        ["onchain", "networks", _, "pools", pool, "trades"] => format!("trades.{pool}.sample.json"),
        ["onchain", "networks", _, "pools", pool, "ohlcv", _] => {
            let side = if value("token") == Some("quote") {
                ".quote"
            } else {
                ""
            };
            format!("ohlcv.{pool}{side}.sample.json")
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_map_to_fixture_files() {
        let name = |path, query: &[(&str, &str)]| fixture_name(path, query);
        assert_eq!(
            name(
                "coins/markets",
                &[("vs_currency", "usd"), ("category", "solana-meme-coins")]
            )
            .as_deref(),
            Some("coins-markets.solana-meme-coins.sample.json")
        );
        assert_eq!(name("coins/markets", &[]), None);
        assert_eq!(
            name("coins/list", &[]).as_deref(),
            Some("coins-list.sample.json")
        );
        assert_eq!(
            name("onchain/networks/solana/tokens/multi/A,B", &[]).as_deref(),
            Some("tokens-multi.sample.json")
        );
        assert_eq!(
            name("onchain/networks/solana/tokens/M1/pools", &[("page", "1")]).as_deref(),
            Some("token-pools.M1.sample.json")
        );
        assert_eq!(
            name("onchain/networks/solana/pools/multi/P1,P2", &[]).as_deref(),
            Some("pools-multi.sample.json")
        );
        assert_eq!(
            name("onchain/networks/solana/pools/P1/trades", &[]).as_deref(),
            Some("trades.P1.sample.json")
        );
        assert_eq!(
            name("onchain/networks/solana/pools/P1/ohlcv/day", &[]).as_deref(),
            Some("ohlcv.P1.sample.json")
        );
        assert_eq!(
            name(
                "onchain/networks/solana/pools/P1/ohlcv/day",
                &[("token", "quote")]
            )
            .as_deref(),
            Some("ohlcv.P1.quote.sample.json")
        );
        assert_eq!(name("simple/price", &[]), None);
    }
}
