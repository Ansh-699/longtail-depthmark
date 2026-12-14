//! Depthmark's service.
//!
//! ```sh
//! depthmarkd snapshot --rule rule.json --fixtures services/depthmarkd/fixtures
//! depthmarkd snapshot --rule rule.json             # live, needs COINGECKO_API_KEY
//! depthmarkd audit    --rule a.json [--rule b.json ...] (--quotes quotes.json | --jupiter)
//!                     [--fixtures dir] [--universe N] [--audit-tokens N] [--pools] [--control]
//! depthmarkd demo [--fixtures dir] [--bind 127.0.0.1:8788]   # sample data for the web app
//! depthmarkd run                                   # the service; see .env.example
//! ```
//! `snapshot` runs one pass of the method and prints the index it gives;
//! `audit` runs a pass for each rule, says how much of it the trades could
//! measure, and compares the estimates with an aggregator's quotes: from a
//! file, or Jupiter's public API at the matching impact (`--jupiter`).
//! `--control` also reads the trades of constant-product pools, whose depth
//! is known, to show how right each way of reading a tape is.
//! `--json` prints the whole result instead of the tables.
mod admit;
mod cg;
mod chain;
mod history;
mod http;
mod jupiter;
#[cfg(test)]
mod live;
mod log;
mod onchain;
mod rebalance;
mod reporter;
mod run;
mod snapshot;
mod source;

use std::{path::PathBuf, sync::Arc, time::Duration};

use anyhow::{anyhow, bail, Context, Result};
use feed_kit::{budget::Budget, client::Client, plan::Plan};
use indexmath::rules::Rule;
use source::Source;

struct Args(Vec<String>);

impl Args {
    fn value(&self, name: &str) -> Option<&str> {
        let at = self.0.iter().position(|arg| arg == name)?;
        self.0.get(at + 1).map(String::as_str)
    }
    fn values(&self, name: &str) -> Vec<&str> {
        self.0
            .windows(2)
            .filter(|pair| pair[0] == name)
            .map(|pair| pair[1].as_str())
            .collect()
    }
    fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|arg| arg == name)
    }
    fn number(&self, name: &str, default: usize) -> Result<usize> {
        self.value(name)
            .map_or(Ok(default), str::parse)
            .with_context(|| format!("{name} takes a whole number"))
    }
}

/// A fixture directory, or the live API with the plan and budget from the
/// environment and pool accounts from [`pools_rpc`].
fn source(args: &Args) -> Result<Source> {
    if let Some(dir) = args.value("--fixtures") {
        return Ok(Source::Dir(PathBuf::from(dir)));
    }
    let plan = Plan::from_env()?;
    let budget = Arc::new(Budget::from_env(plan.kind)?);
    Source::live(Client::new(plan, budget)?, Duration::from_secs(600)).with_chain(&pools_rpc())
}

/// Where concentrated pools are read from chain: `POOLS_RPC_URL`, else
/// Solana's public mainnet RPC. Reads only, and mainnet whatever cluster
/// the program is on: the pools are mainnet pools.
fn pools_rpc() -> String {
    std::env::var("POOLS_RPC_URL")
        .ok()
        .filter(|url| !url.is_empty())
        .unwrap_or_else(|| source::PUBLIC_RPC.to_string())
}

fn read_rule(path: &str) -> Result<Rule> {
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    Rule::parse(&text).map_err(|error| anyhow!("{path}: {error:?}"))
}

fn rule(args: &Args) -> Result<Rule> {
    read_rule(
        args.value("--rule")
            .ok_or_else(|| anyhow!("--rule <file> is required"))?,
    )
}

#[tokio::main]
async fn main() -> Result<()> {
    let args = Args(std::env::args().skip(1).collect());
    let now = feed_kit::now_s();
    match args.0.first().map(String::as_str) {
        Some("snapshot") => {
            let snapshot = snapshot::build(&source(&args)?, &rule(&args)?, &[], now).await?;
            if args.flag("--json") {
                println!("{}", serde_json::to_string_pretty(&snapshot)?);
            } else {
                print!("{}", snapshot::render(&snapshot));
            }
        }
        Some("audit") => {
            let quotes: Option<serde_json::Value> = match args.value("--quotes") {
                Some(path) => Some(serde_json::from_str(
                    &std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?,
                )?),
                None => None,
            };
            let jupiter = if args.flag("--jupiter") {
                Some(jupiter::Jupiter::public()?)
            } else {
                None
            };
            if quotes.is_none() && jupiter.is_none() {
                bail!("audit needs --quotes <file> or --jupiter");
            }
            let rules = args.values("--rule");
            if rules.is_empty() {
                bail!("--rule <file> is required");
            }
            let universe = args.number("--universe", snapshot::UNIVERSE_MAX)?;
            let per_rule = args.number("--audit-tokens", 8)?;
            // One source for every rule: what they share is fetched once.
            let source = source(&args)?;
            let json = args.flag("--json");
            let mut all = vec![];
            for path in rules {
                let extra = snapshot::Extra {
                    control_tapes: args.flag("--control"),
                };
                // Progress on stderr: a live pass and its quotes take minutes.
                let started = std::time::Instant::now();
                let snapshot =
                    snapshot::build_with(&source, &read_rule(path)?, &[], now, universe, extra)
                        .await?;
                eprintln!(
                    "{path}: pass built in {:.0} s, {} CoinGecko calls",
                    started.elapsed().as_secs_f64(),
                    snapshot.calls
                );
                let rows = match (&jupiter, &quotes) {
                    (Some(jupiter), _) => jupiter::audit(jupiter, &snapshot, per_rule).await,
                    (None, Some(quotes)) => snapshot::audit(&snapshot, quotes),
                    (None, None) => unreachable!("checked above"),
                };
                if !json {
                    println!("== {path}");
                    print!("{}", snapshot::render(&snapshot));
                    print!("{}", snapshot::render_coverage(&snapshot));
                    if args.flag("--pools") {
                        print!("{}", snapshot::render_pools(&snapshot));
                    }
                    print!("{}", snapshot::render_audit(&rows));
                }
                all.extend(rows);
            }
            if json {
                println!("{}", serde_json::to_string_pretty(&all)?);
            } else {
                let passed = all.iter().filter(|row| row.within).count();
                println!("All rules: {passed} of {} within 2x of the aggregator.", all.len());
            }
            if all.iter().any(|row| !row.within) {
                std::process::exit(1);
            }
        }
        Some("demo") => {
            // The read API over sample sectors, under /api as the Worker
            // serves it: the web app with invented data, no key, no cluster.
            let dir = args.value("--fixtures").unwrap_or("services/depthmarkd/fixtures");
            let bind: std::net::SocketAddr = args
                .value("--bind")
                .unwrap_or("127.0.0.1:8788")
                .parse()
                .context("--bind")?;
            let app = http::App::new(Source::Dir(PathBuf::from(dir)), None);
            let rule = read_rule(&format!("{dir}/rule.sample.json"))?;
            // The samples were made for 9 Dec 2026, 12:00 UTC.
            http::load_demo(&app, &rule, 1_796_817_600, now as i64).await?;
            println!("sample data on http://{bind}/api, invented values. Data by CoinGecko API. On-chain data provided by GeckoTerminal.");
            feed_kit::status::serve(bind, axum::Router::new().nest("/api", http::routes(app))).await?;
        }
        Some("run") => {
            let plan = Plan::from_env()?;
            let budget = Arc::new(Budget::from_env(plan.kind)?);
            let source = Source::live(Client::new(plan, budget.clone())?, run::PRICE_CACHE)
                .with_chain(&pools_rpc())?;
            let token = std::env::var("SERVICE_TOKEN").ok();
            let app = http::App::new(source, token);
            // Before anything can warn: the journal, and `/status`.
            log::install(app.last_error.clone());
            run::run(run::Config::from_env()?, app, &budget).await?;
        }
        _ => bail!("usage: depthmarkd run | demo [--fixtures <dir>] [--bind <addr>] | snapshot --rule <file> [--fixtures <dir>] [--json] | audit --rule <file>... (--quotes <file> | --jupiter) [--fixtures <dir>] [--universe N] [--audit-tokens N] [--pools] [--control] [--json]"),
    }
    Ok(())
}
