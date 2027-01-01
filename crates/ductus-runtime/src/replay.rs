//! `ductus replay` (0.6.6.4): a period's originals run again through this version's code, every
//! destination, sending nothing; what each destination's code decides (sent and what, filtered,
//! quarantined) is compared with what was recorded, with kept outputs, and with another version run
//! beside it (`report.rs`). The evidence a change board asks for before an upgrade or a code change.
//!
//! Both versions run alike: one call at a time, interfaces by name, messages in arrival order,
//! destinations in their config's order; the clock pinned to each message's arrival and
//! `Math.random` seeded per message (`Isolate::pin_clock`). Nothing leaves: no destination is
//! connected, routes aren't stored, Postgres sessions are read-only, and writes (`db().execute`,
//! `fetch()` other than GET or HEAD) aren't made: the message is reported "not comparable".
//!
//! Messages past their retention come from the archive (1.3.7b, `originals.rs`) when another
//! version runs beside this one. The archive keeps messages, not what each destination did with
//! them, so without another version there is nothing to hold them against: they're counted and said.

mod originals;
mod report;

pub use report::{Other, OtherSide, OutputKind, Report};

use crate::services::{EngineServices, SharedServices};
use crate::worker::{self, Outcome};
use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use ductus_core::{Environment, InterfaceConfig};
use ductus_script::{BoxFuture, FetchRequest, FetchResponse, Isolate, Keep, Services};
use ductus_store::{MessageRef, Recorded, Store};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use tokio::sync::mpsc;

/// Set for the version run beside: replay the archive too, with the cold tier's stores of the
/// project this names (`Options::archive`). In the environment, not an option: a version from before
/// 1.3.7b would refuse an option it doesn't know, and this way answers without the archive instead
/// (`Event::Start`'s `archive`).
pub const ARCHIVE_ENV: &str = "DUCTUS_REPLAY_ARCHIVE";

/// Messages read per statement.
const PAGE: i64 = 500;

pub struct Options {
    pub root: PathBuf,
    pub env: String,
    pub database_url: String,
    /// The period: messages received in `[from, to)`.
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// Only these interfaces (all when empty).
    pub interfaces: Vec<String>,
    /// At most this many messages per interface, the first ones in the period.
    pub limit: Option<u64>,
    /// Replay what only the archive has too: the project whose ductus.yaml names the cold tier's
    /// stores (the one asking: a baseline from last year may not know them). None: counted only.
    pub archive: Option<PathBuf>,
}

/// What a destination's code decided for one message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum Decision {
    Sent {
        output: String,
    },
    Filtered {
        reason: Option<String>,
    },
    Quarantined {
        reason: String,
    },
    /// Couldn't be decided as the engine would: a write the replay doesn't make, a temporary
    /// failure (a lookup's database down).
    NotComparable {
        why: String,
    },
}

/// One message through one destination's code.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Row {
    pub interface: String,
    pub id: i64,
    pub destination: String,
    #[serde(flatten)]
    pub decision: Decision,
    /// The code looked something up (`db().query`, a GET): a difference from the record or a kept
    /// output may be the data, not the code.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub looked_up: bool,
    /// From the archive, which has no record of what the destination did (as `recorded`: read by
    /// the side that compares).
    #[serde(skip)]
    pub archived: bool,
    /// What the destination recorded then (read by the side that compares; never emitted).
    #[serde(skip)]
    pub recorded: Option<Recorded>,
}

impl Row {
    /// What rows are compared by, in the order both sides produce them.
    pub fn key(&self) -> (&str, i64, &str) {
        (&self.interface, self.id, &self.destination)
    }
}

/// What a replay produces, in order; `ductus replay --emit` writes each as a JSON line.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// First: who replays.
    Start {
        version: String,
        /// It replays the archive's messages too, as it was asked. False from a version before 1.3.7b.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        archive: bool,
    },
    /// Before an interface's rows. `skipped`: why it isn't replayed. `outputs`: each destination's
    /// output format (how differences are shown).
    Interface {
        interface: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        skipped: Option<String>,
        #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
        outputs: BTreeMap<String, OutputKind>,
        /// The code version replayed (64 hex characters, `code`); none from a version before 0.7.3.2.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        code_version: Option<String>,
    },
    Row(Row),
    /// After an interface's rows: how many messages, how long.
    Done {
        interface: String,
        messages: u64,
        seconds: f64,
        /// Of `messages`, those read from the archive (1.3.7b).
        #[serde(default, skip_serializing_if = "none")]
        archived: u64,
        /// Only in the archive and not replayed: no other version to compare them with.
        #[serde(default, skip_serializing_if = "none")]
        archived_left: u64,
        /// Only in the archive, their payloads past its window.
        #[serde(default, skip_serializing_if = "none")]
        archived_gone: u64,
    },
}

fn none(n: &u64) -> bool {
    *n == 0
}

/// Start replaying; the events arrive on the receiver (an error ends them). Also returns the
/// interfaces it replays, by name. Must be called on a multi-threaded tokio runtime: database
/// calls run on it, the code on a thread of its own.
pub async fn start(options: Options) -> Result<(Vec<String>, mpsc::Receiver<Result<Event>>)> {
    let env = Environment::load(&options.root, &options.env)?;
    let mut configs = crate::load_interfaces(&options.root, &env)?;
    if !options.interfaces.is_empty() {
        for name in &options.interfaces {
            if !configs.iter().any(|c| &c.name == name) {
                bail!("no interface named `{name}` in {}", options.root.join("interfaces").display());
            }
        }
        configs.retain(|c| options.interfaces.contains(&c.name));
    }
    let resources = ductus_core::Resources::load(&options.root, &env)?;
    let missing = resources.missing_references(&configs);
    if !missing.is_empty() {
        bail!("{}", missing.join("\n"));
    }
    let settings = ductus_core::settings::Settings::load(&options.root)?;
    let heap_mb = settings.isolates.heap_mb;
    let certificates = crate::tls::Certificates::load(&resources.certificates)?;
    let shared = Arc::new(
        SharedServices::read_only(env, &resources, &certificates)?
            .fetch_allow(settings.fetch_destinations()?)
            .lookups_of(&settings.lookups),
    );
    let store = Store::connect_read_only(&options.database_url).await?;
    let names: Vec<String> = configs.iter().map(|c| c.name.clone()).collect();
    let archives = store.archives_of(&names).await?;
    if let Some(root) = &options.archive
        && archives.iter().any(|a| a.cold)
    {
        open_cold(&store, root, &options.env)?;
    }
    let archives =
        archives.into_iter().map(|a| (a.interface, a.first_month.and_time(chrono::NaiveTime::MIN).and_utc())).collect();

    let (events, received) = mpsc::channel(1024);
    let io = tokio::runtime::Handle::current();
    std::thread::Builder::new()
        .name("replay".into())
        .spawn(move || {
            let runtime =
                tokio::runtime::Builder::new_current_thread().enable_all().build().expect("building replay runtime");
            let local = tokio::task::LocalSet::new();
            local.block_on(&runtime, async move {
                let replay = Replay { store, io, events: events.clone(), options, archives };
                if let Err(e) = replay.run(configs, shared, heap_mb).await {
                    let _ = events.send(Err(e)).await;
                }
            });
        })
        .context("starting the replay thread")?;
    Ok((names, received))
}

/// Let `store` read the cold tier: the stores `root`'s ductus.yaml names. Nothing to do in a build
/// without one (reading a cold segment then says which build does).
fn open_cold(store: &Store, root: &std::path::Path, env: &str) -> Result<()> {
    let Some(tier) = &crate::extensions::get().cold else { return Ok(()) };
    let env = Environment::load(root, env)?;
    let stores = ductus_core::settings::Settings::load(root)?.cold_stores(&env)?;
    if !stores.is_empty() {
        store.set_cold(tier.open(&stores).context("opening the cold tier's stores (`cold_stores` in ductus.yaml)")?);
    }
    Ok(())
}

struct Replay {
    store: Store,
    /// The main runtime: database calls run there (see `Worker::db`).
    io: tokio::runtime::Handle,
    events: mpsc::Sender<Result<Event>>,
    options: Options,
    /// The interfaces that have an archive: the start of its first month.
    archives: HashMap<String, DateTime<Utc>>,
}

impl Replay {
    async fn send(&self, event: Event) -> Result<()> {
        self.events.send(Ok(event)).await.map_err(|_| anyhow!("the replay's reader stopped"))
    }

    async fn db<T: Send + 'static>(&self, call: impl Future<Output = Result<T>> + Send + 'static) -> Result<T> {
        self.io.spawn(call).await.context("database task failed")?
    }

    async fn run(self, configs: Vec<InterfaceConfig>, shared: Arc<SharedServices>, heap_mb: usize) -> Result<()> {
        let calls = Rc::new(RefCell::new(Calls::default()));
        let services = ReplayServices { inner: EngineServices::new(shared, Default::default()), calls: calls.clone() };
        let consoles = services.inner.consoles();
        let mut isolate = Isolate::new(Some(Rc::new(services)), heap_mb);
        // Never on stdout, which is `--json`'s or `--emit`'s (`ductus replay` logs nothing by default).
        isolate.console_to_log(&self.options.root, consoles);
        isolate.pin_clock()?;
        // Top-level code of the interfaces' modules runs as the period starts.
        isolate.set_clock(self.options.from.timestamp_millis() as f64, 0)?;
        let archive = self.options.archive.is_some();
        self.send(Event::Start { version: env!("CARGO_PKG_VERSION").into(), archive }).await?;
        for config in &configs {
            let started = std::time::Instant::now();
            let outputs = config
                .destinations()
                .map(|(name, d)| (name.to_string(), OutputKind::of(config.output_for(d))))
                .collect::<BTreeMap<_, _>>();
            let interface = config.name.clone();
            if config.responds() {
                let skipped = Some("it answers HTTP requests and keeps none: nothing to replay".to_string());
                let outputs = BTreeMap::new();
                self.send(Event::Interface { interface, skipped, outputs, code_version: None }).await?;
                continue;
            }
            let functions = config.functions();
            let (functions, files) = match functions.iter().any(Option::is_some) {
                false => (None, Ok(Vec::new())),
                true => match isolate.add_functions(&ductus_script::Function::all(&functions), config.timeout).await {
                    Ok((_, ids)) => (Some(ids), isolate.code_files(&config.modules())),
                    Err(e) => {
                        let skipped = Some(format!("its code doesn't load: {e:#}"));
                        self.send(Event::Interface { interface, skipped, outputs, code_version: None }).await?;
                        continue;
                    }
                },
            };
            let code_version = version_of(&self.options.root, config, files);
            let started_interface =
                Event::Interface { interface: interface.clone(), skipped: None, outputs, code_version };
            self.send(started_interface).await?;
            let destinations: Vec<&str> = config.destinations().map(|(name, _)| name).collect();
            // Each destination's `when:`, as its worker checks it before its code.
            let whens = config.whens();
            let mut originals = originals::Originals::new(
                self.store.clone(),
                interface.clone(),
                (self.options.from, self.options.to),
                self.options.limit,
                self.archives.get(&interface).copied(),
                archive,
            );
            let mut count = 0u64;
            loop {
                let (store, name) = (self.store.clone(), interface.clone());
                let (next, page, recorded) = self
                    .db(async move {
                        let page = originals.next().await?;
                        let hot: Vec<_> = page.iter().filter(|m| !m.archived).map(|m| &m.original).collect();
                        let recorded = store.recorded(&name, &hot).await?;
                        Ok((originals, page, recorded))
                    })
                    .await?;
                originals = next;
                if page.is_empty() {
                    break;
                }
                count += page.len() as u64;
                let mut recorded: HashMap<(i64, String), Recorded> =
                    recorded.into_iter().map(|r| ((r.id, r.destination.clone()), r)).collect();
                for originals::Read { original: message, archived } in page {
                    let input = String::from_utf8_lossy(&message.payload);
                    let reference = MessageRef { id: message.id, received_at: message.received_at };
                    let mut rows = Vec::with_capacity(destinations.len());
                    // In the config's order, as the engine's workers are made: module state a
                    // function keeps sees the same sequence in both versions.
                    for (i, destination) in destinations.iter().enumerate() {
                        let refused = whens[i].as_ref().and_then(|w| w.refuses_text(&config.format, &input));
                        let (decision, looked_up) = match functions.as_ref().and_then(|ids| ids[i]) {
                            _ if refused.is_some() => (Decision::Filtered { reason: refused }, false),
                            None => (Decision::Sent { output: input.to_string() }, false),
                            Some(id) => {
                                isolate
                                    .set_clock(message.received_at.timestamp_millis() as f64, seed(message.id, i))?;
                                *calls.borrow_mut() = Calls::default();
                                let meta = worker::meta(reference, destination, message.origin);
                                let result = isolate.call_function(id, &input, Some(&meta)).await;
                                let calls = std::mem::take(&mut *calls.borrow_mut());
                                decide(&input, result, calls, config.project_root())
                            }
                        };
                        rows.push(Row {
                            interface: interface.clone(),
                            id: message.id,
                            destination: destination.to_string(),
                            decision,
                            looked_up,
                            archived,
                            recorded: recorded.remove(&(message.id, destination.to_string())),
                        });
                    }
                    rows.sort_by(|a, b| a.destination.cmp(&b.destination));
                    for row in rows {
                        self.send(Event::Row(row)).await?;
                    }
                }
            }
            let seconds = started.elapsed().as_secs_f64();
            let c = originals.counts;
            self.send(Event::Done {
                interface,
                messages: count,
                seconds,
                archived: c.archived,
                archived_left: c.left,
                archived_gone: c.gone,
            })
            .await?;
        }
        Ok(())
    }
}

/// `config`'s code version as a start computes it (`code::Version`), in hex, from the files its code
/// loaded (`Isolate::code_files`; none without `script:`); None when it can't be computed. What
/// `try` and the replay hold against the version a record names.
pub(crate) fn version_of(
    root: &std::path::Path,
    config: &InterfaceConfig,
    files: Result<Vec<ductus_script::CodeFile>>,
) -> Option<String> {
    let root = ductus_script::loaded_path(root).ok()?;
    let version = crate::code::Version::of(&root, config, &files.ok()?).ok()?;
    Some(crate::code::hex(&version.hash))
}

/// `Math.random`'s seed for one message and destination: the same in every version.
pub(crate) fn seed(id: i64, destination: usize) -> u32 {
    let mixed =
        (id as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ (destination as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    (mixed ^ (mixed >> 32)) as u32
}

/// What the code's result stands for, as the engine decides (`Outcome::of`); a write the replay
/// refused makes it not comparable, even when the code caught the error and went on.
pub(crate) fn decide(
    input: &str,
    result: Result<Option<String>>,
    calls: Calls,
    root: &std::path::Path,
) -> (Decision, bool) {
    let looked_up = calls.lookups > 0;
    if let Some(write) = calls.write {
        return (Decision::NotComparable { why: format!("writes {write}: not made in a replay") }, looked_up);
    }
    let decision = match Outcome::of(input, Some(result), root) {
        Outcome::Deliver(output) => Decision::Sent { output },
        Outcome::Filter(reason) => Decision::Filtered { reason },
        Outcome::Quarantine(fault) => Decision::Quarantined { reason: fault.full().to_string() },
        Outcome::Runaway(runaway) => Decision::Quarantined { reason: format!("transform {runaway}") },
        Outcome::Retry(fault) => Decision::NotComparable { why: format!("a temporary failure: {}", fault.full()) },
    };
    (decision, looked_up)
}

/// What one call of interface code asked of the engine.
#[derive(Default)]
pub(crate) struct Calls {
    /// The first write it tried (refused), in words.
    write: Option<String>,
    lookups: u32,
}

/// The engine's services, except that nothing is written: `db().execute` and `fetch()` other than
/// GET or HEAD fail (and mark the call), lookups are counted.
pub(crate) struct ReplayServices {
    pub(crate) inner: EngineServices,
    pub(crate) calls: Rc<RefCell<Calls>>,
}

impl ReplayServices {
    fn refuse<T: 'static>(&self, write: String) -> BoxFuture<T> {
        let error = anyhow!("not made in a replay: {write}");
        self.calls.borrow_mut().write.get_or_insert(write);
        Box::pin(async move { Err(error) })
    }
}

impl Services for ReplayServices {
    fn db_query(&self, resource: &str, sql: &str, params: Vec<serde_json::Value>) -> BoxFuture<Vec<serde_json::Value>> {
        self.calls.borrow_mut().lookups += 1;
        self.inner.db_query(resource, sql, params)
    }

    fn db_kept(&self, resource: &str, sql: &str, params: Vec<serde_json::Value>, keep: Keep) -> BoxFuture<String> {
        self.calls.borrow_mut().lookups += 1;
        self.inner.db_kept(resource, sql, params, keep)
    }

    fn db_execute(&self, resource: &str, _sql: &str, _params: Vec<serde_json::Value>) -> BoxFuture<u64> {
        self.refuse(format!("to database `{resource}`"))
    }

    fn fetch(&self, request: FetchRequest) -> BoxFuture<FetchResponse> {
        let method = request.method.to_ascii_uppercase();
        if method == "GET" || method == "HEAD" {
            self.calls.borrow_mut().lookups += 1;
            return self.inner.fetch(request);
        }
        let to = match &request.api {
            Some(api) => format!("api `{api}`"),
            None => reqwest::Url::parse(&request.url)
                .map(|u| format!("{}://{}", u.scheme(), u.host_str().unwrap_or("")))
                .unwrap_or_else(|_| request.url.clone()),
        };
        self.refuse(format!("({method} to {to})"))
    }

    fn variable(&self, name: &str) -> Option<String> {
        self.inner.variable(name)
    }

    fn secret(&self, name: &str) -> Result<Option<String>> {
        self.inner.secret(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn seeds_differ_by_message_and_destination_and_never_by_run() {
        assert_eq!(seed(42, 0), seed(42, 0));
        assert_ne!(seed(42, 0), seed(43, 0));
        assert_ne!(seed(42, 0), seed(42, 1));
    }

    #[test]
    fn a_refused_write_makes_the_call_not_comparable_even_when_the_code_went_on() {
        let calls = Calls { write: Some("to database `billing`".into()), lookups: 1 };
        let (decision, looked_up) = decide("in", Ok(Some("out".into())), calls, Path::new("."));
        assert_eq!(
            decision,
            Decision::NotComparable { why: "writes to database `billing`: not made in a replay".into() }
        );
        assert!(looked_up);
        let (decision, _) = decide("in", Ok(None), Calls::default(), Path::new("."));
        assert_eq!(decision, Decision::Filtered { reason: None });
        let error = anyhow!("{} database unavailable: refused", ductus_script::TRANSIENT);
        let (decision, _) = decide("in", Err(error), Calls::default(), Path::new("."));
        assert!(
            matches!(decision, Decision::NotComparable { why } if why.starts_with("a temporary failure: transform failed: database unavailable"))
        );
    }

    #[test]
    fn events_go_through_json_as_emitted() {
        let row = Row {
            interface: "adt".into(),
            id: 7,
            destination: "lab".into(),
            decision: Decision::Sent { output: "MSH|^~\\&|".into() },
            looked_up: false,
            archived: true,
            recorded: None,
        };
        let line = serde_json::to_string(&Event::Row(row)).unwrap();
        assert_eq!(
            line,
            r#"{"event":"row","interface":"adt","id":7,"destination":"lab","decision":"sent","output":"MSH|^~\\&|"}"#
        );
        let Event::Row(back) = serde_json::from_str(&line).unwrap() else { panic!("a row") };
        assert_eq!(back.key(), ("adt", 7, "lab"));
        assert_eq!(back.decision, Decision::Sent { output: "MSH|^~\\&|".into() });
        let filtered: Event = serde_json::from_str(r#"{"event":"row","interface":"a","id":1,"destination":"d","decision":"filtered","reason":null,"looked_up":true}"#).unwrap();
        assert!(matches!(
            filtered,
            Event::Row(Row { decision: Decision::Filtered { reason: None }, looked_up: true, .. })
        ));
    }
}
