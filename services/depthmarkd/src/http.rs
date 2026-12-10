//! The read API the web app and the Worker call. Everything it answers
//! with is held in memory and rebuilt from the chain and from CoinGecko by
//! the loops in `run`; nothing is stored.
//!
//! | Route | Answer |
//! | --- | --- |
//! | `GET /v1/indices` | one row an index: level, twin, gap, sellable share |
//! | `GET /v1/index/{id}` | the whole view: rule, constituents, pools, level |
//! | `GET /v1/index/{id}/history` | the 30-day backtest |
//! | `GET /v1/index/{id}/week` | the facts the weekly note is written from |
//! | `GET /v1/token/{mint}` | one token's exit ratio and pools |
//! | `POST /v1/preview` | a rule nobody has published yet, run once |
//! | `GET /status`, `/healthz` | status; health of the price reporter |

use std::{
    collections::BTreeMap,
    sync::{
        atomic::{AtomicU32, AtomicU64, Ordering},
        Arc, Mutex, RwLock,
    },
};

use axum::{
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
    Json, Router,
};
use depthmark::state::{LevelSlot, FLAG_DEGRADED, FLAG_HALTED, LEVEL_SCALE};
use indexmath::{rules::Rule, weights::level_spread};
use serde::Serialize;
use serde_json::{json, Value};

use crate::{
    cg::{self, ATTRIBUTION},
    history::{backtest, change, Point},
    snapshot::{self, Snapshot},
    source::Source,
};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LevelView {
    pub level: f64,
    pub cap_level: f64,
    /// Five-minute average.
    pub ema: f64,
    pub conf_bps: u16,
    pub stale_bps: u16,
    pub live: u8,
    pub n: u8,
    /// `live`, `degraded` or `halted`.
    pub state: &'static str,
    pub publish_time: i64,
    pub updated_at: i64,
    pub seq: u64,
}

/// A published level in index points. `None` for a slot never written.
pub fn level_view(slot: &LevelSlot) -> Option<LevelView> {
    if slot.index_id == 0 || slot.seq == 0 {
        return None;
    }
    let points = |atoms: u64| atoms as f64 / LEVEL_SCALE as f64;
    Some(LevelView {
        level: points(slot.level),
        cap_level: points(slot.cap_level),
        ema: points(slot.ema_level),
        conf_bps: slot.conf_bps,
        stale_bps: slot.stale_bps,
        live: slot.live,
        n: slot.n,
        state: if slot.flags & FLAG_HALTED != 0 {
            "halted"
        } else if slot.flags & FLAG_DEGRADED != 0 {
            "degraded"
        } else {
            "live"
        },
        publish_time: slot.publish_time,
        updated_at: slot.updated_at,
        seq: slot.seq,
    })
}

/// `ai-agents-3` for index 3 named "AI agents".
pub fn slug(name: &str, id: u32) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    format!("{}-{id}", out.trim_end_matches('-'))
        .trim_start_matches('-')
        .to_string()
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexView {
    pub id: u32,
    pub name: String,
    pub slug: String,
    /// `draft`, `active`, `suspended` or `retired`.
    pub status: &'static str,
    pub epoch: u32,
    pub creator: String,
    /// The IndexSpec account on Solana.
    pub spec: String,
    /// The rule exactly as published.
    pub rule: String,
    pub rebalanced_at: i64,
    pub level: Option<LevelView>,
    /// The latest depth pass.
    pub snapshot: Option<Snapshot>,
    pub history: Vec<Point>,
}

fn round(value: f64, places: i32) -> f64 {
    let scale = 10f64.powi(places);
    (value * scale).round() / scale
}

/// One row of the leaderboard.
pub fn summary(view: &IndexView) -> Value {
    let selection = view.snapshot.as_ref().map(|s| &s.selection);
    json!({
        "id": view.id,
        "name": view.name,
        "slug": view.slug,
        "status": view.status,
        "level": view.level.as_ref().map(|l| l.level),
        "capLevel": view.level.as_ref().map(|l| l.cap_level),
        "state": view.level.as_ref().map(|l| l.state),
        // How far the sellable-weighted level is from its twin.
        "gap": view.level.as_ref().and_then(|l| level_spread(l.level, l.cap_level)),
        "change7d": change(&view.history, 7),
        "sellableShare": selection.and_then(|s| s.sellable_share),
        "activeShare": selection.map(|s| s.active_share),
        "constituents": selection.map(|s| s.constituents.len()),
    })
}

/// The facts the weekly note is written from. Every number a note may
/// cite is in here, already rounded the way it is to be printed: the
/// Worker rejects a note that contains any number this does not.
pub fn week_facts(view: &IndexView) -> Value {
    let selection = view.snapshot.as_ref().map(|s| &s.selection);
    let mut by_gap: Vec<Value> = selection
        .map(|s| {
            let mut rows: Vec<_> = s.constituents.iter().collect();
            rows.sort_by_key(|c| -(i32::from(c.w_sell_bps) - i32::from(c.w_cap_bps)).abs());
            rows.into_iter()
                .take(5)
                .map(|c| {
                    json!({
                        "symbol": c.symbol,
                        "sellableWeightPct": round(f64::from(c.w_sell_bps) / 100.0, 2),
                        "capWeightPct": round(f64::from(c.w_cap_bps) / 100.0, 2),
                        "exitRatioPct": round(c.exit_ratio * 100.0, 4),
                        "sellableUsd": round(c.sellable_usd, 0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    by_gap.truncate(5);
    let cap_change = (view.history.len() > 7).then(|| {
        let (last, then) = (
            view.history[view.history.len() - 1],
            view.history[view.history.len() - 8],
        );
        last.cap_level / then.cap_level - 1.0
    });
    json!({
        "index": view.name,
        "id": view.id,
        "status": view.status,
        "level": view.level.as_ref().map(|l| round(l.level, 2)),
        "capWeightedLevel": view.level.as_ref().map(|l| round(l.cap_level, 2)),
        "gapPct": view.level.as_ref().and_then(|l| level_spread(l.level, l.cap_level)).map(|g| round(g * 100.0, 2)),
        "change7dPct": change(&view.history, 7).map(|c| round(c * 100.0, 2)),
        "capWeightedChange7dPct": cap_change.map(|c| round(c * 100.0, 2)),
        "constituents": selection.map(|s| s.constituents.len()),
        "sellableUsd": selection.map(|s| round(s.sellable_usd, 0)),
        "marketCapUsd": selection.map(|s| round(s.market_cap_usd, 0)),
        "sellableSharePct": selection.and_then(|s| s.sellable_share).map(|s| round(s * 100.0, 4)),
        "activeSharePct": selection.map(|s| round(s.active_share * 100.0, 1)),
        "impactPct": view.snapshot.as_ref().map(|s| round(f64::from(s.impact_bps) / 100.0, 1)),
        "largestWeightGaps": by_gap,
        "leftOut": selection.map(|s| s.dropped.iter().map(|d| json!({"symbol": d.symbol, "reason": d.reason})).collect::<Vec<_>>()),
        "source": ATTRIBUTION,
    })
}

pub struct App {
    pub indices: RwLock<BTreeMap<u32, IndexView>>,
    pub source: Source,
    /// `SERVICE_TOKEN`: when set, a preview is run only for a caller that
    /// presents it (the Worker, after it has verified a signed-in user).
    /// Every preview spends CoinGecko calls.
    pub token: Option<String>,
    /// Unix time of the last price post seen on the board.
    pub last_landed: AtomicU64,
    /// Previews run in one hour at most, whoever asks: each spends up to a
    /// depth pass's worth of CoinGecko calls from the budget the prices
    /// live on. `run` sets it from the budget; unlimited otherwise.
    pub previews_per_hour: AtomicU32,
    /// `(hour, previews run in it)`.
    previews: Mutex<(u64, u32)>,
    /// The program's delegated payer; `None` until the service knows it.
    pub payer: RwLock<Option<PayerStatus>>,
}

impl App {
    pub fn new(source: Source, token: Option<String>) -> Arc<Self> {
        Arc::new(Self {
            indices: RwLock::new(BTreeMap::new()),
            source,
            token: token.filter(|token| !token.is_empty()),
            last_landed: AtomicU64::new(0),
            previews_per_hour: AtomicU32::new(u32::MAX),
            previews: Mutex::new((0, 0)),
            payer: RwLock::new(None),
        })
    }
}

/// The program's delegated payer as `/status` shows it. It sponsors every
/// rollup-only page and crank, so it must not run dry: the service tops it
/// up from the reporter's key below `min_lamports` (`run`).
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PayerStatus {
    pub address: String,
    /// Its balance in the rollup at the last read; `None` before the first.
    pub rollup_lamports: Option<u64>,
    /// Below this the top-up job sends more. Zero in local mode, where the
    /// payer is an ordinary account and nothing tops it up.
    pub min_lamports: u64,
    /// Unix time of the last read.
    pub read_at: u64,
}

impl PayerStatus {
    /// Read and below the minimum.
    pub fn low(&self) -> bool {
        self.rollup_lamports
            .is_some_and(|lamports| lamports < self.min_lamports)
    }

    fn json(&self) -> Value {
        let mut value = serde_json::to_value(self).expect("plain fields");
        value["low"] = json!(self.low());
        value
    }
}

type Refusal = (StatusCode, Json<Value>);

fn refuse(status: StatusCode, message: impl Into<String>) -> Refusal {
    (status, Json(json!({"error": message.into()})))
}

fn with_index<T>(app: &App, id: u32, read: impl FnOnce(&IndexView) -> T) -> Result<T, Refusal> {
    let indices = app.indices.read().expect("index lock");
    indices
        .get(&id)
        .map(read)
        .ok_or_else(|| refuse(StatusCode::NOT_FOUND, format!("no index {id}")))
}

/// The backtest of a snapshot's weights over freshly fetched daily closes
/// of each constituent's deepest counted pool.
pub async fn history_of(source: &Source, snapshot: &Snapshot) -> anyhow::Result<Vec<Point>> {
    let mut weights = vec![];
    let mut closes = std::collections::HashMap::new();
    for chosen in &snapshot.selection.constituents {
        let pool = snapshot
            .tokens
            .iter()
            .find(|token| token.mint == chosen.mint)
            .and_then(|token| {
                token
                    .pools
                    .iter()
                    .max_by(|a, b| a.sellable_usd.total_cmp(&b.sellable_usd))
            });
        let Some(pool) = pool else { return Ok(vec![]) };
        let path = format!(
            "onchain/networks/{}/pools/{}/ohlcv/day",
            cg::NETWORK,
            pool.address
        );
        let document = source
            .get(
                &path,
                &[("aggregate", "1"), ("limit", "30"), ("currency", "usd")],
            )
            .await?;
        closes.insert(chosen.mint.clone(), cg::closes(&document)?);
        weights.push((chosen.mint.clone(), chosen.w_sell_bps, chosen.w_cap_bps));
    }
    Ok(backtest(&weights, &closes))
}

/// Whether `presented` (an `Authorization` header) is `Bearer <expected>`.
/// Compared without stopping at the first difference.
fn authorized(expected: &str, presented: Option<&str>) -> bool {
    let Some(presented) = presented.and_then(|header| header.strip_prefix("Bearer ")) else {
        return false;
    };
    presented.len() == expected.len()
        && presented
            .bytes()
            .zip(expected.bytes())
            .fold(0u8, |diff, (a, b)| diff | (a ^ b))
            == 0
}

/// Counts a preview against the hour's allowance; false once it is spent.
fn take_preview(app: &App, now: u64) -> bool {
    let mut window = app.previews.lock().expect("preview lock");
    if window.0 != now / 3_600 {
        *window = (now / 3_600, 0);
    }
    let allowed = window.1 < app.previews_per_hour.load(Ordering::Relaxed);
    window.1 += u32::from(allowed);
    allowed
}

async fn preview(
    State(app): State<Arc<App>>,
    headers: axum::http::HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, Refusal> {
    if let Some(expected) = &app.token {
        let presented = headers
            .get(axum::http::header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok());
        if !authorized(expected, presented) {
            return Err(refuse(
                StatusCode::UNAUTHORIZED,
                "previews are run for the Worker only",
            ));
        }
    }
    let text = match &body["rule"] {
        Value::String(text) => text.clone(),
        Value::Object(_) => body["rule"].to_string(),
        _ => {
            return Err(refuse(
                StatusCode::UNPROCESSABLE_ENTITY,
                "rule: a JSON object or its text",
            ))
        }
    };
    let rule = Rule::parse(&text)
        .map_err(|error| refuse(StatusCode::UNPROCESSABLE_ENTITY, format!("rule: {error:?}")))?;
    if !take_preview(&app, feed_kit::now_s()) {
        return Err(refuse(
            StatusCode::TOO_MANY_REQUESTS,
            "previews are rationed: each spends CoinGecko calls the prices need; try again next hour",
        ));
    }
    let unavailable = |error: anyhow::Error| refuse(StatusCode::BAD_GATEWAY, error.to_string());
    let snapshot = snapshot::build(&app.source, &rule, &[], feed_kit::now_s())
        .await
        .map_err(unavailable)?;
    let history = history_of(&app.source, &snapshot)
        .await
        .map_err(unavailable)?;
    Ok(Json(json!({
        "canonicalRule": rule.canonical(),
        "params": {"minN": rule.params().min_n, "topN": rule.params().top_n, "capBps": rule.params().cap_bps, "impactBps": rule.params().impact_bps},
        "snapshot": snapshot,
        "history": history,
        "attribution": ATTRIBUTION,
    })))
}

/// The sample sector as index 1, what `depthmarkd demo` serves: the web
/// app pointed at invented data, for building and looking at it without a
/// cluster or a key. `as_of` is the samples' own time; the level is the
/// backtest's last close, published `now`.
pub async fn load_demo(app: &App, rule: &Rule, as_of: u64, now: i64) -> anyhow::Result<()> {
    let snapshot = snapshot::build(&app.source, rule, &[], as_of).await?;
    let history = history_of(&app.source, &snapshot).await?;
    let n = snapshot.selection.constituents.len() as u8;
    let level = history.last().map(|last| LevelView {
        level: last.level,
        cap_level: last.cap_level,
        ema: last.level,
        conf_bps: 12,
        stale_bps: 0,
        live: n,
        n,
        state: "live",
        publish_time: now,
        updated_at: now,
        seq: 1,
    });
    let name = "AI agents (sample data)";
    let view = IndexView {
        id: 1,
        name: name.into(),
        slug: slug(name, 1),
        status: "active",
        epoch: 1,
        creator: "SampLe1111111111111111111111111111111111111".into(),
        spec: "SampLe1111111111111111111111111111111111111".into(),
        rule: rule.canonical(),
        rebalanced_at: now - 86_400,
        level,
        snapshot: Some(snapshot),
        history,
    };
    app.indices.write().expect("index lock").insert(1, view);
    Ok(())
}

/// The read API without its prefix: the service serves it under `/v1`,
/// the Worker's `/api` proxies to that, and `depthmarkd demo` serves it
/// under `/api` itself.
pub fn routes(app: Arc<App>) -> Router {
    Router::new()
        .route(
            "/indices",
            get(|State(app): State<Arc<App>>| async move {
                let indices = app.indices.read().expect("index lock");
                Json(json!({"indices": indices.values().map(summary).collect::<Vec<_>>(), "attribution": ATTRIBUTION}))
            }),
        )
        .route(
            "/index/{id}",
            get(|State(app): State<Arc<App>>, Path(id): Path<u32>| async move {
                with_index(&app, id, |view| Json(json!({"index": view, "attribution": ATTRIBUTION})))
            }),
        )
        .route(
            "/index/{id}/history",
            get(|State(app): State<Arc<App>>, Path(id): Path<u32>| async move {
                with_index(&app, id, |view| Json(json!({"id": id, "points": view.history, "kind": "backtest of the current weights", "attribution": ATTRIBUTION})))
            }),
        )
        .route(
            "/index/{id}/week",
            get(|State(app): State<Arc<App>>, Path(id): Path<u32>| async move { with_index(&app, id, |view| Json(week_facts(view))) }),
        )
        .route(
            "/token/{mint}",
            get(|State(app): State<Arc<App>>, Path(mint): Path<String>| async move {
                let indices = app.indices.read().expect("index lock");
                let found = indices.values().find_map(|view| {
                    let snapshot = view.snapshot.as_ref()?;
                    let token = snapshot.tokens.iter().find(|token| token.mint == mint)?;
                    Some(json!({"token": token, "impactBps": snapshot.impact_bps, "asOf": snapshot.as_of, "attribution": ATTRIBUTION}))
                });
                found.map(Json).ok_or_else(|| refuse(StatusCode::NOT_FOUND, "no index holds that token"))
            }),
        )
        .route("/preview", post(preview))
        .with_state(app)
}

/// The read API under `/v1`, `/status`, and `/healthz`, which answers 503
/// once no price post has landed for `max_silence_s` (counted from the
/// start before the first). feed-kit's `status::router` fixes that at 30 s,
/// half of Depthmark's price interval, so it went 503 for about half of
/// every minute: pass the price age the indices accept
/// (`Config::price_max_age_s`), after which their prices are stale anyway.
pub fn router(app: Arc<App>, max_silence_s: u64) -> Router {
    let started = feed_kit::now_s();
    let (for_status, for_health) = (app.clone(), app.clone());
    Router::new()
        .nest("/v1", routes(app))
        .route(
            "/status",
            get(move || async move {
                let indices = for_status.indices.read().expect("index lock").len();
                let payer = for_status.payer.read().expect("payer lock").clone();
                Json(json!({
                    "indices": indices,
                    "lastLanded": for_status.last_landed.load(Ordering::Relaxed),
                    "payer": payer.as_ref().map(PayerStatus::json),
                }))
            }),
        )
        .route(
            "/healthz",
            get(move || async move {
                let last =
                    Some(for_health.last_landed.load(Ordering::Relaxed)).filter(|at| *at > 0);
                let silent = feed_kit::now_s().saturating_sub(last.unwrap_or(started));
                if silent <= max_silence_s {
                    (StatusCode::OK, "ok".to_string())
                } else {
                    (
                        StatusCode::SERVICE_UNAVAILABLE,
                        format!("no price post landed for {silent} s"),
                    )
                }
            }),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::Request;
    use std::path::PathBuf;
    use tower::ServiceExt;

    const NOW: u64 = 1_796_817_600;
    /// The limit the service gives `/healthz` at its default price interval.
    const MAX_SILENCE_S: u64 = 120;
    const RULE: &str = r#"{"v":1,"universe":{"categories":["artificial-intelligence"]},"filter":{"sellable_min":5000,"pool_age_h_min":72},"select":{"by":"sellable","top":20},"weight":{"by":"sellable","cap_bps":2500},"impact_bps":200}"#;

    fn fixtures() -> Source {
        Source::Dir(PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/fixtures"
        )))
    }

    fn slot(flags: u8) -> LevelSlot {
        LevelSlot {
            index_id: 3,
            epoch: 2,
            level: 1_042_500_000,
            cap_level: 1_010_000_000,
            ema_level: 1_040_000_000,
            publish_time: 900,
            updated_at: 901,
            seq: 17,
            conf_bps: 12,
            stale_bps: 0,
            live: 7,
            n: 7,
            flags,
            _pad: [0; 9],
        }
    }

    /// Index 3 over the sample sector, with a level and its backtest.
    async fn app() -> Arc<App> {
        let app = App::new(fixtures(), None);
        let snapshot = snapshot::build(&app.source, &Rule::parse(RULE).unwrap(), &[], NOW)
            .await
            .unwrap();
        let history = history_of(&app.source, &snapshot).await.unwrap();
        assert_eq!(history.len(), 30);
        let view = IndexView {
            id: 3,
            name: "AI agents".into(),
            slug: slug("AI agents", 3),
            status: "active",
            epoch: 2,
            rule: RULE.into(),
            level: level_view(&slot(0)),
            snapshot: Some(snapshot),
            history,
            ..IndexView::default()
        };
        app.indices.write().unwrap().insert(3, view);
        app
    }

    async fn call(app: &Arc<App>, request: Request<Body>) -> (StatusCode, Value) {
        let response = router(app.clone(), MAX_SILENCE_S)
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 1 << 22).await.unwrap();
        (
            status,
            serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        )
    }

    async fn get_(app: &Arc<App>, path: &str) -> (StatusCode, Value) {
        call(app, Request::get(path).body(Body::empty()).unwrap()).await
    }

    #[test]
    fn a_level_is_shown_in_index_points_with_its_state() {
        let view = level_view(&slot(0)).unwrap();
        assert_eq!(
            (view.level, view.cap_level, view.ema, view.state),
            (1_042.5, 1_010.0, 1_040.0, "live")
        );
        assert_eq!(level_view(&slot(FLAG_DEGRADED)).unwrap().state, "degraded");
        assert_eq!(
            level_view(&slot(FLAG_DEGRADED | FLAG_HALTED))
                .unwrap()
                .state,
            "halted"
        );
        // A slot never written has no level.
        assert_eq!(level_view(&LevelSlot::default()), None);
        assert_eq!(level_view(&LevelSlot { seq: 0, ..slot(0) }), None);
    }

    #[test]
    fn slugs_are_url_safe() {
        assert_eq!(slug("AI agents", 3), "ai-agents-3");
        assert_eq!(
            slug("  Solana   Meme / Coins!! ", 12),
            "solana-meme-coins-12"
        );
        assert_eq!(slug("xStocks", 1), "xstocks-1");
        assert_eq!(slug("???", 9), "9");
    }

    #[tokio::test]
    async fn the_leaderboard_and_the_index_page_read_the_same_view() {
        let app = app().await;
        let (status, list) = get_(&app, "/v1/indices").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            list["attribution"],
            "Data by CoinGecko API. On-chain data provided by GeckoTerminal."
        );
        let row = &list["indices"][0];
        assert_eq!(
            (
                row["id"].as_u64(),
                row["slug"].as_str(),
                row["constituents"].as_u64()
            ),
            (Some(3), Some("ai-agents-3"), Some(7))
        );
        assert_eq!(row["level"], 1_042.5);
        // 1042.5 against a twin at 1010: +3.2%.
        assert!((row["gap"].as_f64().unwrap() - (1_042.5 / 1_010.0 - 1.0)).abs() < 1e-12);
        assert!(row["sellableShare"].as_f64().unwrap() < 0.000_2);
        assert!(row["change7d"].is_number());

        let (status, one) = get_(&app, "/v1/index/3").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(one["index"]["rule"], RULE);
        assert_eq!(
            one["index"]["snapshot"]["selection"]["constituents"]
                .as_array()
                .unwrap()
                .len(),
            7
        );
        assert_eq!(one["index"]["level"]["state"], "live");
        assert_eq!(
            one["attribution"],
            "Data by CoinGecko API. On-chain data provided by GeckoTerminal."
        );

        let (_, history) = get_(&app, "/v1/index/3/history").await;
        assert_eq!(history["points"].as_array().unwrap().len(), 30);
        assert_eq!(history["points"][0]["level"], 1_000.0);

        // Unknown ids and malformed ones are refused, not answered empty.
        assert_eq!(get_(&app, "/v1/index/4").await.0, StatusCode::NOT_FOUND);
        assert_eq!(
            get_(&app, "/v1/index/4/week").await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(get_(&app, "/v1/index/abc").await.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn a_token_card_and_the_weeks_facts() {
        let app = app().await;
        let mint = {
            let indices = app.indices.read().unwrap();
            indices[&3]
                .snapshot
                .as_ref()
                .unwrap()
                .tokens
                .iter()
                .find(|t| t.symbol == "HHH")
                .unwrap()
                .mint
                .clone()
        };
        let (status, card) = get_(&app, &format!("/v1/token/{mint}")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(card["token"]["symbol"], "HHH");
        assert_eq!(card["impactBps"], 200);
        assert_eq!(
            get_(&app, "/v1/token/nobody").await.0,
            StatusCode::NOT_FOUND
        );

        let (status, facts) = get_(&app, "/v1/index/3/week").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(facts["index"], "AI agents");
        assert_eq!(facts["level"], 1_042.5);
        assert_eq!(facts["capWeightedLevel"], 1_010.0);
        assert_eq!(facts["gapPct"], 3.22);
        assert_eq!(facts["constituents"], 7);
        assert_eq!(facts["marketCapUsd"], 874_000_000.0);
        assert_eq!(facts["impactPct"], 2.0);
        assert_eq!(
            facts["source"],
            "Data by CoinGecko API. On-chain data provided by GeckoTerminal."
        );
        let gaps = facts["largestWeightGaps"].as_array().unwrap();
        assert_eq!(gaps.len(), 5);
        // The widest gap first: CCC holds 25% by cap and about 15% by
        // sellable value, a wider gap than HHH's.
        assert_eq!(gaps[0]["symbol"], "CCC");
        assert_eq!(facts["leftOut"].as_array().unwrap().len(), 2);
        // Rounded the way a note prints them.
        assert_eq!(gaps[0]["capWeightPct"], 25.0);
        let printed = gaps[0]["sellableWeightPct"].to_string();
        assert!(
            printed
                .split('.')
                .nth(1)
                .is_none_or(|decimals| decimals.len() <= 2),
            "{printed}"
        );
    }

    #[tokio::test]
    async fn a_preview_runs_a_rule_nobody_published() {
        let app = app().await;
        let post_ = |body: Value| {
            Request::post("/v1/preview")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        // As text or as an object, with keys in any order.
        let spaced = RULE.replace(",", ", ");
        for rule in [
            json!(RULE),
            serde_json::from_str::<Value>(RULE).unwrap(),
            json!(spaced),
        ] {
            let (status, preview) = call(&app, post_(json!({"rule": rule}))).await;
            assert_eq!(status, StatusCode::OK, "{preview}");
            assert_eq!(preview["canonicalRule"], RULE);
            assert_eq!(
                preview["params"],
                json!({"minN": 5, "topN": 20, "capBps": 2500, "impactBps": 200})
            );
            assert_eq!(
                preview["snapshot"]["selection"]["constituents"]
                    .as_array()
                    .unwrap()
                    .len(),
                7
            );
            assert_eq!(preview["history"].as_array().unwrap().len(), 30);
            assert_eq!(
                preview["attribution"],
                "Data by CoinGecko API. On-chain data provided by GeckoTerminal."
            );
        }
        // A rule outside its bounds, and something that is not a rule.
        let (status, refusal) = call(
            &app,
            post_(json!({"rule": RULE.replace("\"impact_bps\":200", "\"impact_bps\":900")})),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            refusal["error"].as_str().unwrap().contains("Impact"),
            "{refusal}"
        );
        assert_eq!(
            call(&app, post_(json!({"rule": 7}))).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            call(&app, post_(json!({}))).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        // A sector the source cannot answer for is the source's failure.
        let missing = RULE.replace("artificial-intelligence", "no-such-category");
        assert_eq!(
            call(&app, post_(json!({"rule": missing}))).await.0,
            StatusCode::BAD_GATEWAY
        );
    }

    #[tokio::test]
    async fn previews_stop_when_the_hours_allowance_is_spent() {
        let app = App::new(fixtures(), None);
        app.previews_per_hour.store(2, Ordering::Relaxed);
        let post_ = |body: Value| {
            Request::post("/v1/preview")
                .header("content-type", "application/json")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        // A rule that does not parse costs nothing and counts for nothing.
        let bad = json!({"rule": 7});
        assert_eq!(
            call(&app, post_(bad)).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        for _ in 0..2 {
            assert_eq!(
                call(&app, post_(json!({"rule": RULE}))).await.0,
                StatusCode::OK
            );
        }
        let (status, refusal) = call(&app, post_(json!({"rule": RULE}))).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "{refusal}");
        // The next hour has its own.
        let next = (feed_kit::now_s() / 3_600 + 1) * 3_600;
        assert!(take_preview(&app, next) && take_preview(&app, next + 1));
        assert!(!take_preview(&app, next + 2));
        // None at all when the polling leaves nothing.
        app.previews_per_hour.store(0, Ordering::Relaxed);
        assert!(!take_preview(&app, next + 3_600));
    }

    #[tokio::test]
    async fn with_a_service_token_only_its_holder_gets_a_preview() {
        let app = App::new(fixtures(), Some("s3cret".into()));
        let post_ = |auth: Option<&str>| {
            let mut request =
                Request::post("/v1/preview").header("content-type", "application/json");
            if let Some(auth) = auth {
                request = request.header("authorization", auth);
            }
            request
                .body(Body::from(json!({"rule": RULE}).to_string()))
                .unwrap()
        };
        assert_eq!(
            call(&app, post_(Some("Bearer s3cret"))).await.0,
            StatusCode::OK
        );
        for auth in [
            None,
            Some("Bearer wrong!"),
            Some("Bearer s3cre"),
            Some("Bearer s3cret1"),
            Some("s3cret"),
            Some("Basic s3cret"),
            Some("Bearer "),
        ] {
            assert_eq!(
                call(&app, post_(auth)).await.0,
                StatusCode::UNAUTHORIZED,
                "{auth:?}"
            );
        }
        // Reads stay open: they cost nothing.
        assert_eq!(get_(&app, "/v1/indices").await.0, StatusCode::OK);
        // An empty token is no token: a service started without one is open.
        let open = App::new(fixtures(), Some(String::new()));
        assert_eq!(call(&open, post_(None)).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn the_demo_serves_the_sample_sector_under_api() {
        let app = App::new(fixtures(), None);
        load_demo(&app, &Rule::parse(RULE).unwrap(), NOW, 1_800_000_000)
            .await
            .unwrap();
        let demo = Router::new().nest("/api", routes(app.clone()));
        let call = |path: &str| {
            let demo = demo.clone();
            let request = Request::get(path).body(Body::empty()).unwrap();
            async move {
                let response = demo.oneshot(request).await.unwrap();
                let status = response.status();
                let bytes = to_bytes(response.into_body(), 1 << 22).await.unwrap();
                (
                    status,
                    serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
                )
            }
        };
        let (status, list) = call("/api/indices").await;
        assert_eq!(status, StatusCode::OK);
        let row = &list["indices"][0];
        assert_eq!(row["slug"], "ai-agents-sample-data-1");
        assert_eq!(row["constituents"], 7);
        // The level is the backtest's last close, published now.
        let (_, one) = call("/api/index/1").await;
        let history = one["index"]["history"].as_array().unwrap();
        assert_eq!(history.len(), 30);
        assert_eq!(one["index"]["level"]["level"], history[29]["level"]);
        assert_eq!(one["index"]["level"]["publishTime"], 1_800_000_000);
        // Under /api only: the service's /v1 is not the demo's.
        assert_eq!(call("/v1/indices").await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn health_follows_the_last_landed_post() {
        let app = app().await;
        // Just started, nothing landed yet: healthy for the first 120 s.
        assert_eq!(
            router(app.clone(), MAX_SILENCE_S)
                .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        app.last_landed
            .store(feed_kit::now_s() - MAX_SILENCE_S - 1, Ordering::Relaxed);
        assert_eq!(
            router(app.clone(), MAX_SILENCE_S)
                .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status(),
            StatusCode::SERVICE_UNAVAILABLE
        );
        app.last_landed.store(feed_kit::now_s(), Ordering::Relaxed);
        assert_eq!(
            router(app.clone(), MAX_SILENCE_S)
                .oneshot(Request::get("/healthz").body(Body::empty()).unwrap())
                .await
                .unwrap()
                .status(),
            StatusCode::OK
        );
        let (_, status) = get_(&app, "/status").await;
        assert_eq!(status["indices"], 1);
        assert_eq!(status["payer"], Value::Null, "not known yet");
    }

    #[tokio::test]
    async fn the_status_shows_the_payers_rollup_balance() {
        let app = app().await;
        let payer = |lamports| PayerStatus {
            address: "Payer1111111111111111111111111111111111111".into(),
            rollup_lamports: lamports,
            min_lamports: 50_000_000,
            read_at: 1_700_000_000,
        };
        *app.payer.write().unwrap() = Some(payer(Some(49_999_999)));
        let (_, status) = get_(&app, "/status").await;
        assert_eq!(
            status["payer"],
            json!({
                "address": "Payer1111111111111111111111111111111111111",
                "rollupLamports": 49_999_999u64,
                "minLamports": 50_000_000u64,
                "readAt": 1_700_000_000u64,
                "low": true,
            })
        );
        // At the minimum it is not low; before the first read it is not
        // called low either, only unknown.
        *app.payer.write().unwrap() = Some(payer(Some(50_000_000)));
        assert_eq!(get_(&app, "/status").await.1["payer"]["low"], false);
        *app.payer.write().unwrap() = Some(payer(None));
        let (_, status) = get_(&app, "/status").await;
        assert_eq!(
            (&status["payer"]["low"], &status["payer"]["rollupLamports"]),
            (&json!(false), &Value::Null)
        );
    }
}
