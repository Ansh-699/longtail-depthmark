//! Depthmark's service.
//!
//! ```sh
//! depthmarkd snapshot --rule rule.json --fixtures services/depthmarkd/fixtures
//! depthmarkd snapshot --rule rule.json             # live, needs COINGECKO_API_KEY
//! depthmarkd audit    --rule rule.json --quotes quotes.json [--fixtures dir]
//! depthmarkd run                                   # the service; see .env.example
//! ```
//! `snapshot` runs one pass of the method and prints the index it gives;
//! `audit` compares that pass with an aggregator's quotes. `--json` prints
//! the whole result instead of the table.
mod cg;
mod chain;
mod history;
mod http;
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
    fn flag(&self, name: &str) -> bool {
        self.0.iter().any(|arg| arg == name)
    }
}

/// A fixture directory, or the live API with the plan and budget from the
/// environment.
fn source(args: &Args) -> Result<Source> {
    if let Some(dir) = args.value("--fixtures") {
        return Ok(Source::Dir(PathBuf::from(dir)));
    }
    let plan = Plan::from_env()?;
    let budget = Arc::new(Budget::from_env(plan.kind)?);
    Ok(Source::live(
        Client::new(plan, budget)?,
        Duration::from_secs(600),
    ))
}

fn rule(args: &Args) -> Result<Rule> {
    let path = args
        .value("--rule")
        .ok_or_else(|| anyhow!("--rule <file> is required"))?;
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    Rule::parse(&text).map_err(|error| anyhow!("{path}: {error:?}"))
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
            let quotes = args.value("--quotes").ok_or_else(|| anyhow!("--quotes <file> is required"))?;
            let quotes = serde_json::from_str(&std::fs::read_to_string(quotes).with_context(|| format!("reading {quotes}"))?)?;
            let snapshot = snapshot::build(&source(&args)?, &rule(&args)?, &[], now).await?;
            let rows = snapshot::audit(&snapshot, &quotes);
            if args.flag("--json") {
                println!("{}", serde_json::to_string_pretty(&rows)?);
            } else {
                print!("{}", snapshot::render_audit(&rows));
            }
            if rows.iter().any(|row| !row.within) {
                std::process::exit(1);
            }
        }
        Some("run") => {
            let plan = Plan::from_env()?;
            let budget = Arc::new(Budget::from_env(plan.kind)?);
            let source = Source::live(Client::new(plan, budget.clone())?, Duration::from_secs(30));
            let token = std::env::var("SERVICE_TOKEN").ok();
            run::run(run::Config::from_env()?, http::App::new(source, token), &budget).await?;
        }
        _ => bail!("usage: depthmarkd run | snapshot|audit --rule <file> [--fixtures <dir>] [--quotes <file>] [--json]"),
    }
    Ok(())
}
