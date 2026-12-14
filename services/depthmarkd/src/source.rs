//! Where CoinGecko documents and pool accounts come from: the live API and
//! a Solana RPC, or a directory of files in the same shapes. Everything
//! downstream is the same code.

use std::path::PathBuf;
use std::sync::Arc;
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

/// How long a preview may reuse a document that is not a price: a sector's
/// coins, a token's pools, a pool's composition, trades and candles. A
/// visitor moving a slider on one sector then spends about two calls a
/// preview after the first, not a depth pass's worth.
pub const PREVIEW_DOCUMENT_TTL: Duration = Duration::from_secs(900);

// A process holds one or two, for its whole life: the size is no matter.
#[allow(clippy::large_enum_variant)]
pub enum Source {
    /// The API through feed-kit's client (key in a header, call budget,
    /// retries), with responses kept in memory for `ttl`: never on disk and
    /// never longer than the 24 hours CoinGecko's terms allow. Pool
    /// accounts from `chain`, a mainnet RPC; without one none are read.
    ///
    /// Two lifetimes. Whatever sets weights or posts prices (a depth pass,
    /// a price tick) reads `cache`, the short one, and nothing older. A
    /// preview ([`Source::preview`]) also reads `documents`, which keeps
    /// everything but `tokens/multi` (the prices) for
    /// [`PREVIEW_DOCUMENT_TTL`].
    Live {
        client: Client,
        cache: Arc<Cache<String, Value>>,
        documents: Arc<Cache<String, Value>>,
        chain: Option<Rpc>,
        /// Whether this handle answers a preview.
        preview: bool,
    },
    /// Files named by [`fixture_name`], and `account.<address>.json`
    /// (`{"owner", "data"}`, base64) for pool accounts.
    Dir(PathBuf),
}

impl Source {
    pub fn live(client: Client, ttl: Duration) -> Self {
        Self::live_with(client, ttl, PREVIEW_DOCUMENT_TTL)
    }

    /// [`Source::live`] with another lifetime for a preview's documents.
    pub fn live_with(client: Client, ttl: Duration, documents: Duration) -> Self {
        Self::Live {
            client,
            cache: Arc::new(Cache::new(ttl)),
            documents: Arc::new(Cache::new(documents)),
            chain: None,
            preview: false,
        }
    }

    /// Reads pool accounts from the RPC at `url`.
    pub fn with_chain(self, url: &str) -> Result<Self> {
        Ok(match self {
            Self::Live {
                client,
                cache,
                documents,
                preview,
                ..
            } => Self::Live {
                client,
                cache,
                documents,
                chain: Some(Rpc::new(url)?),
                preview,
            },
            dir => dir,
        })
    }

    /// The same source for answering a preview: it shares the client, its
    /// budget and both caches, and may reuse a document for
    /// [`PREVIEW_DOCUMENT_TTL`]. Nothing read through it sets weights.
    pub fn preview(&self) -> Self {
        match self {
            Self::Live {
                client,
                cache,
                documents,
                chain,
                ..
            } => Self::Live {
                client: client.clone(),
                cache: cache.clone(),
                documents: documents.clone(),
                chain: chain.clone(),
                preview: true,
            },
            Self::Dir(dir) => Self::Dir(dir.clone()),
        }
    }

    /// CoinGecko calls made since the process started: what a preview is
    /// charged by. None over fixtures.
    pub fn calls(&self) -> u64 {
        self.budget().map_or(0, |budget| budget.used_total)
    }

    /// Drops what has expired.
    pub fn purge(&self) {
        if let Self::Live {
            cache, documents, ..
        } = self
        {
            cache.purge();
            documents.purge();
        }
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
            Self::Live {
                client,
                cache,
                documents,
                preview,
                ..
            } => {
                let key = format!("{path}?{query:?}");
                if let Some(hit) = cache.get(&key) {
                    return Ok(hit);
                }
                // Prices are never older than the short cache, for anyone.
                let keeps = !path.contains("/tokens/multi/");
                if *preview && keeps {
                    if let Some(hit) = documents.get(&key) {
                        return Ok(hit);
                    }
                }
                let value: Value = client.get(path, query).await?;
                cache.insert(key.clone(), value.clone());
                if keeps {
                    // Fresh whoever asked: a later preview may reuse it.
                    documents.insert(key, value.clone());
                }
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
        ["coins", "categories", "list"] => "coins-categories.sample.json".to_string(),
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
pub(crate) mod tests {
    use super::*;
    use feed_kit::{budget::Budget, plan::Plan};
    use std::sync::Mutex;

    /// A stand-in for CoinGecko on a free local port: it answers every
    /// request from the fixture directory, as `Source::Dir` would, and
    /// records the paths it was asked for. Returns its base URL.
    pub async fn mock_coingecko() -> (String, Arc<Mutex<Vec<String>>>) {
        let asked = Arc::new(Mutex::new(vec![]));
        let record = asked.clone();
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri| {
            let record = record.clone();
            async move {
                let path = uri.path().trim_start_matches('/').to_string();
                let query: Vec<(&str, &str)> = uri
                    .query()
                    .unwrap_or_default()
                    .split('&')
                    .filter_map(|pair| pair.split_once('='))
                    .collect();
                record.lock().unwrap().push(path.clone());
                let fixtures = Source::Dir(concat!(env!("CARGO_MANIFEST_DIR"), "/fixtures").into());
                match fixtures.get(&path, &query).await {
                    Ok(document) => Ok(axum::Json(document)),
                    Err(_) => Err(axum::http::StatusCode::NOT_FOUND),
                }
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (url, asked)
    }

    /// The live source over [`mock_coingecko`] at `base`, with a budget
    /// that paces nothing, and the two cache lifetimes given.
    pub fn live_over(base: &str, ttl: Duration, documents: Duration) -> Source {
        let plan = Plan::from_vars(None, None).unwrap().with_base(base);
        let budget = Arc::new(Budget::new(600_000, 1_000_000));
        Source::live_with(Client::new(plan, budget).unwrap(), ttl, documents)
    }

    /// A depth pass and a price tick read nothing older than the short
    /// cache. A preview may reuse a sector's documents for longer, but
    /// never a price.
    #[tokio::test]
    async fn only_a_preview_reuses_a_document_and_never_a_price() {
        // What the service runs with: 900 s for a preview's documents.
        assert_eq!(PREVIEW_DOCUMENT_TTL, Duration::from_secs(900));
        assert_eq!(crate::run::PRICE_CACHE, Duration::from_secs(30));

        let (base, asked) = mock_coingecko().await;
        // The same split, in milliseconds.
        let (short, long) = (Duration::from_millis(40), Duration::from_millis(600));
        let service = live_over(&base, short, long);
        let preview = service.preview();
        let calls = || asked.lock().unwrap().len();
        let past = |ttl: Duration| tokio::time::sleep(ttl + Duration::from_millis(40));
        let pools =
            "onchain/networks/solana/tokens/4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi/pools";
        let prices =
            "onchain/networks/solana/tokens/multi/4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi";

        // Within the short lifetime everyone shares one answer.
        service.get(pools, &[]).await.unwrap();
        service.get(pools, &[]).await.unwrap();
        preview.get(pools, &[]).await.unwrap();
        assert_eq!(calls(), 1);
        // Past it, the service asks again...
        past(short).await;
        service.get(pools, &[]).await.unwrap();
        assert_eq!(calls(), 2);
        // ...and a preview does not: the document is under 900 s old.
        past(short).await;
        preview.get(pools, &[]).await.unwrap();
        assert_eq!(calls(), 2);
        // What a preview fetched itself is kept for the next preview too,
        // and still not for the service.
        let list = "coins/list";
        preview
            .get(list, &[("include_platform", "true")])
            .await
            .unwrap();
        past(short).await;
        preview
            .get(list, &[("include_platform", "true")])
            .await
            .unwrap();
        assert_eq!(calls(), 3);
        service
            .get(list, &[("include_platform", "true")])
            .await
            .unwrap();
        assert_eq!(calls(), 4);

        // A price is never older than the short lifetime, for a preview either.
        preview.get(prices, &[]).await.unwrap();
        preview.get(prices, &[]).await.unwrap();
        assert_eq!(calls(), 5);
        past(short).await;
        preview.get(prices, &[]).await.unwrap();
        assert_eq!(calls(), 6);

        // Past the long lifetime a preview asks again as well.
        past(long).await;
        preview.get(pools, &[]).await.unwrap();
        assert_eq!(calls(), 7);
        // Every call came out of the one budget.
        assert_eq!(service.calls(), 7);
        assert_eq!(preview.calls(), 7);
        // Fixtures have neither a cache nor a budget.
        let dir = Source::Dir("/nowhere".into());
        assert_eq!(dir.preview().calls(), 0);
    }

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
        assert_eq!(
            name("coins/categories/list", &[]).as_deref(),
            Some("coins-categories.sample.json")
        );
        assert_eq!(name("simple/price", &[]), None);
    }
}
