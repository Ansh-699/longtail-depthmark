//! Where the service's log lines go: standard error, for the journal, and
//! the latest warning into `/status`, for whoever cannot read the journal.

use std::{
    fmt::Write as _,
    sync::{Arc, Mutex},
};

use serde::Serialize;
use tracing::{
    field::{Field, Visit},
    Event, Level, Subscriber,
};
use tracing_subscriber::{
    layer::{Context, SubscriberExt},
    registry::LookupSpan,
    util::SubscriberInitExt,
    EnvFilter, Layer,
};

/// The longest message `/status` repeats.
const MESSAGE_MAX: usize = 400;

/// The most recent warning or error.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Fault {
    /// Unix seconds.
    pub at: u64,
    /// The loop it happened in (`depth pass`, `price tick`, `reconcile`),
    /// or the module that logged it.
    #[serde(rename = "where")]
    pub place: String,
    /// The log line's own text: the message, then its fields.
    pub message: String,
}

pub type Faults = Arc<Mutex<Option<Fault>>>;

/// Keeps the latest warning or error in a [`Faults`] cell.
pub struct Capture(pub Faults);

/// A log line as the journal shows it: the message, then `name=value`.
#[derive(Default)]
struct Line {
    message: String,
    fields: String,
}

impl Visit for Line {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.message, "{value:?}");
        } else {
            let _ = write!(self.fields, " {}={value:?}", field.name());
        }
    }
}

impl<S: Subscriber + for<'a> LookupSpan<'a>> Layer<S> for Capture {
    fn on_event(&self, event: &Event<'_>, ctx: Context<'_, S>) {
        if *event.metadata().level() > Level::WARN {
            return;
        }
        let mut line = Line::default();
        event.record(&mut line);
        let mut message = line.message + &line.fields;
        if message.len() > MESSAGE_MAX {
            let cut = (0..=MESSAGE_MAX)
                .rev()
                .find(|at| message.is_char_boundary(*at))
                .unwrap_or(0);
            message.truncate(cut);
            message.push('…');
        }
        let place = ctx
            .event_span(event)
            .map_or_else(|| event.metadata().target(), |span| span.name())
            .to_string();
        *self.0.lock().expect("fault lock") = Some(Fault {
            at: feed_kit::now_s(),
            place,
            message,
        });
    }
}

/// Log lines to `writer`, plain (the journal is not a terminal), at the
/// level `filter` asks for; and every warning into `faults`, whatever that
/// level is.
fn subscriber<W>(faults: Faults, filter: EnvFilter, writer: W) -> impl Subscriber + Send + Sync
where
    W: for<'a> tracing_subscriber::fmt::MakeWriter<'a> + Send + Sync + 'static,
{
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(writer)
                .with_filter(filter),
        )
        .with(Capture(faults))
}

/// The level `RUST_LOG` asks for, or `info` where it is unset, blank (as
/// an environment file lists it: read as it stands, a blank one shows
/// errors only) or not a filter.
fn level(rust_log: Option<String>) -> EnvFilter {
    rust_log
        .filter(|text| !text.trim().is_empty())
        .and_then(|text| EnvFilter::try_new(text).ok())
        .unwrap_or_else(|| EnvFilter::new("info"))
}

/// The service's log: standard error, at `RUST_LOG`'s level or `info`.
pub fn install(faults: Faults) {
    let filter = level(std::env::var("RUST_LOG").ok());
    subscriber(faults, filter, std::io::stderr).init();
}

/// The host of `url`, with its port if it names one: what a log line may
/// say of an RPC endpoint. Never the path or the query, where a keyed
/// endpoint carries its key, nor a user or password.
pub fn host(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tracing::Instrument;

    #[test]
    fn a_log_line_names_an_endpoint_by_its_host_alone() {
        for (url, expected) in [
            (
                "https://devnet-as.magicblock.app",
                "devnet-as.magicblock.app",
            ),
            ("https://rpc.magicblock.app/devnet", "rpc.magicblock.app"),
            ("https://rpc.example.com/?api-key=SECRET", "rpc.example.com"),
            ("https://rpc.example.com?api-key=SECRET", "rpc.example.com"),
            ("https://rpc.example.com/v2/SECRET#x", "rpc.example.com"),
            (
                "https://user:SECRET@rpc.example.com:8899/x",
                "rpc.example.com:8899",
            ),
            ("http://127.0.0.1:8899", "127.0.0.1:8899"),
            ("rpc.example.com/SECRET", "rpc.example.com"),
        ] {
            assert_eq!(host(url), expected, "{url}");
            assert!(!host(url).contains("SECRET"));
        }
    }

    /// Collects what the log writes.
    #[derive(Clone, Default)]
    struct Journal(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Journal {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The first hosted run wrote nothing: no subscriber was installed,
    /// and every warning was dropped.
    #[tokio::test]
    async fn the_journal_gets_plain_lines_from_info_up() {
        let (faults, journal) = (Faults::default(), Journal::default());
        let writer = journal.clone();
        // `RUST_LOG=` in an environment file is the default, not silence.
        let _guard = tracing::subscriber::set_default(subscriber(
            faults.clone(),
            level(Some(" ".into())),
            move || writer.clone(),
        ));
        async {
            tracing::debug!("not at this level");
            tracing::info!(index = 2, epoch = 1, "weights set");
            tracing::warn!(index = 3, error = %"0x7003", "Reseed failed");
        }
        .instrument(tracing::info_span!("reconcile"))
        .await;
        let text = String::from_utf8(journal.0.lock().unwrap().clone()).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "{text}");
        assert!(
            lines[0].contains(" INFO reconcile: ")
                && lines[0].ends_with("weights set index=2 epoch=1")
        );
        assert!(
            lines[1].contains(" WARN reconcile: ")
                && lines[1].ends_with("Reseed failed index=3 error=0x7003")
        );
        // No colour codes: the journal is not a terminal.
        assert!(!text.contains('\u{1b}'), "{text:?}");
        // `/status` repeats the warning's own text.
        let fault = faults.lock().unwrap().clone().unwrap();
        assert!(lines[1].ends_with(&fault.message));
        assert_eq!(fault.place, "reconcile");
    }

    #[test]
    fn a_warning_reaches_status_even_when_the_journal_is_turned_down() {
        let (faults, journal) = (Faults::default(), Journal::default());
        let writer = journal.clone();
        let _guard = tracing::subscriber::set_default(subscriber(
            faults.clone(),
            level(Some("error".into())),
            move || writer.clone(),
        ));
        tracing::warn!("price tick failed");
        assert!(journal.0.lock().unwrap().is_empty());
        assert_eq!(
            faults.lock().unwrap().clone().unwrap().message,
            "price tick failed"
        );
    }

    #[tokio::test]
    async fn the_latest_warning_is_kept_with_the_loop_it_came_from() {
        let faults = Faults::default();
        let _guard = tracing::subscriber::set_default(
            tracing_subscriber::registry().with(Capture(faults.clone())),
        );
        let latest = || faults.lock().unwrap().clone();
        // What succeeds leaves nothing.
        tracing::info!(index = 2, "weights set");
        assert_eq!(latest(), None);

        async {
            tracing::warn!(index = 2, error = %"custom program error: 0x7003", "SetWeights failed")
        }
        .instrument(tracing::info_span!("depth pass"))
        .await;
        let fault = latest().unwrap();
        assert_eq!(fault.place, "depth pass");
        assert_eq!(
            fault.message,
            "SetWeights failed index=2 error=custom program error: 0x7003"
        );
        assert!(fault.at >= feed_kit::now_s() - 1);
        assert_eq!(
            serde_json::to_value(&fault).unwrap(),
            serde_json::json!({"at": fault.at, "where": "depth pass", "message": fault.message})
        );

        // Outside a loop the module stands in, and the newest replaces it.
        tracing::error!("{}", "x".repeat(2 * MESSAGE_MAX));
        let fault = latest().unwrap();
        assert_eq!(fault.place, module_path!());
        assert_eq!(fault.message.chars().count(), MESSAGE_MAX + 1);
    }
}
