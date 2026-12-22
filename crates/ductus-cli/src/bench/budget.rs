//! `ductus bench --budget` (0.8.4): what an engine with 1,001 interfaces costs while it waits
//! for traffic, and what one strict message costs, held against the limits in `budget.yaml`.
//! CI runs it on every push, so a new timer, query or task fails the day it lands instead of
//! adding up unnoticed (the start grew from 0.4 s to ~5 s between v0.3 and v0.5 that way).
//!
//! **Counts are exact, timings loose.** What creeps is mostly work, and work is countable on any
//! runner: the statements an idle engine sends, the rows a message writes, its tasks and threads.
//! Those limits sit at what was measured (+1 where a timer can land either side of the window).
//! A shared runner's speed varies by tens of percent, so the start, idle CPU and memory have
//! limits at about twice what was measured: they catch a big regression, not 5%.
//!
//! **Statements are counted from sqlx's own log.** Every statement sqlx finishes is a `sqlx::query`
//! event (with its text) for any subscriber that asks for that target at debug; the engine's log
//! never does, so the engine pays nothing for this. [`layer`] is installed only for this command,
//! and counts only while a [`Count`] is armed. So the engine runs in this process, and the bench
//! sends nothing to the database while it counts (delivery is seen as the file destination's
//! files). **Rows are Postgres's own count** (`pg_stat_user_tables`, by table), read outside the
//! counted windows: sqlx's `rows_affected` can't say it, since the store's statements are CTEs
//! whose reported rows are what the last part returned (a message's insert reports its id, not
//! its delivery rows).

use super::report::{Machine, machine, whole};
use super::{Running, memory, project_files, send, start_engine, stop};
use anyhow::{Context, Result, bail};
use ductus_store::scratch::Counter;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tracing::field::{Field, Visit};
use tracing_subscriber::Layer;
use tracing_subscriber::filter::{LevelFilter, Targets};

/// The limits, in the repository beside this file: the binary checks against its own commit's.
const LIMITS: &str = include_str!("budget.yaml");
/// Where they are, for the message when one is over.
const LIMITS_PATH: &str = "crates/ductus-cli/src/bench/budget.yaml";

/// Idle interfaces in the shared pool (the memory scenario's: code importing a shared file).
const SHARED: usize = 1_000;
/// The dedicated strict interface the per-message counts use (the 1,001st).
const STRICT: &str = "budget-strict";
/// The shared pool's threads: set, so the threads counted are the same on every machine.
const POOL_THREADS: usize = 4;
/// After `started` and the warm-up's messages delivered: what runs beside the start (code
/// versions, the audit row, retention) ends, the activity task saves what the warm-up changed
/// (within its 5 s), and Postgres has the rows all of it wrote (an idle connection reports them
/// within 10 s), so the idle window's count starts from all of them.
const SETTLE: Duration = Duration::from_secs(17);
/// The idle window: a minute, so a timer of up to a minute shows.
const IDLE: Duration = Duration::from_secs(60);
/// Strict messages sent one at a time (each waits for its ACK); before the idle window, `WARM`
/// of them warm up the connection and the code, not counted.
const MESSAGES: u64 = 100;
const WARM: u64 = 10;
/// How long the messages may take to be delivered before the run fails.
const DELIVERY_WAIT: Duration = Duration::from_secs(60);
/// After each message's file, the next waits until no statement came for this long (its
/// delivery's status is written after the file), at most `QUIET_AT_MOST`.
const MESSAGE_QUIET: Duration = Duration::from_millis(100);
const QUIET_AT_MOST: Duration = Duration::from_secs(2);
/// After the messages, the wait before their rows are read: the activity task saves what they
/// changed within its 5 s, and an idle connection reports what it wrote within 10 s (Postgres's
/// `PGSTAT_IDLE_INTERVAL`), so the count always has both.
const REPORTED: Duration = Duration::from_secs(16);

pub struct Options {
    pub database_url: String,
    pub json: bool,
    pub yes: bool,
}

/// What a run does: the command's, or a test's shorter one with something added.
pub(crate) struct Plan {
    pub idle: Duration,
    pub messages: u64,
    /// Files added to the project (a test's deliberate periodic query), by path from its root.
    pub extra: Vec<(String, String)>,
}

impl Default for Plan {
    fn default() -> Self {
        Self { idle: IDLE, messages: MESSAGES, extra: Vec::new() }
    }
}

// ---------------------------------------------------------------------------------------------
// Counting statements

/// Statements seen while armed, by text.
static COUNTING: AtomicBool = AtomicBool::new(false);
static SEEN: Mutex<BTreeMap<String, u64>> = Mutex::new(BTreeMap::new());

/// The layer that counts statements: `sqlx::query` at debug (a slow statement is the same event
/// at warn), whatever the log's own filter says.
pub fn layer<S>() -> impl Layer<S>
where
    S: tracing::Subscriber + for<'a> tracing_subscriber::registry::LookupSpan<'a>,
{
    Statements.with_filter(Targets::new().with_target("sqlx::query", LevelFilter::DEBUG))
}

struct Statements;

impl<S: tracing::Subscriber> Layer<S> for Statements {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        if !COUNTING.load(Ordering::Relaxed) {
            return;
        }
        let mut fields = Fields::default();
        event.record(&mut fields);
        let text = statement(if fields.sql.trim().is_empty() { &fields.summary } else { &fields.sql });
        *SEEN.lock().unwrap().entry(text).or_default() += 1;
    }
}

/// sqlx's fields: `summary` (its first four words) and `db.statement` (the whole text, when it's
/// longer).
#[derive(Default)]
struct Fields {
    summary: String,
    sql: String,
}

impl Visit for Fields {
    fn record_str(&mut self, field: &Field, value: &str) {
        match field.name() {
            "summary" => self.summary = value.to_string(),
            "db.statement" => self.sql = value.to_string(),
            _ => {}
        }
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "summary" && self.summary.is_empty() {
            self.summary = format!("{value:?}").trim_matches('"').to_string();
        }
    }
}

/// A statement's text as the report shows it: one line, its spaces collapsed, at most 140
/// characters (enough to tell the engine's statements apart).
fn statement(sql: &str) -> String {
    let one: String = sql.split_whitespace().collect::<Vec<_>>().join(" ");
    match one.char_indices().nth(140) {
        Some((at, _)) => format!("{} …", &one[..at]),
        None => one,
    }
}

/// Counting, armed from `start` until `take` (or until dropped).
pub(crate) struct Count;

impl Count {
    pub fn start() -> Self {
        SEEN.lock().unwrap().clear();
        COUNTING.store(true, Ordering::SeqCst);
        Self
    }

    /// Statements so far (for waiting until they stop).
    fn so_far(&self) -> u64 {
        SEEN.lock().unwrap().values().sum()
    }

    pub fn take(self) -> BTreeMap<String, u64> {
        COUNTING.store(false, Ordering::SeqCst);
        std::mem::take(&mut *SEEN.lock().unwrap())
    }
}

impl Drop for Count {
    fn drop(&mut self) {
        COUNTING.store(false, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------------------------
// The limits

/// One number's limit, with where it came from (a change to it is a reviewed line with its why).
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
#[allow(dead_code)] // `measured`, `on` and `why` are for the people reading the file
pub(crate) struct Limit {
    pub limit: f64,
    /// What it was set from: the numbers and where they were measured.
    pub measured: String,
    /// When (a date).
    pub on: String,
    pub why: String,
}

/// Every number's limit, by its id: each one required, so a number without a limit can't be
/// added.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Limits {
    pub start_s: Limit,
    pub idle_cpu_percent: Limit,
    pub idle_statements: Limit,
    pub idle_rows_written: Limit,
    pub tasks: Limit,
    pub threads: Limit,
    pub memory_mb: Limit,
    pub message_rows_written: Limit,
    pub message_statements: Limit,
    pub binary_mb: Limit,
}

impl Limits {
    pub fn embedded() -> Result<Self> {
        ductus_core::yaml::from_value(ductus_core::yaml::parse(LIMITS)?).context("reading the budget's limits")
    }

    fn of(&self, id: &str) -> &Limit {
        match id {
            "start_s" => &self.start_s,
            "idle_cpu_percent" => &self.idle_cpu_percent,
            "idle_statements" => &self.idle_statements,
            "idle_rows_written" => &self.idle_rows_written,
            "tasks" => &self.tasks,
            "threads" => &self.threads,
            "memory_mb" => &self.memory_mb,
            "message_rows_written" => &self.message_rows_written,
            "message_statements" => &self.message_statements,
            "binary_mb" => &self.binary_mb,
            _ => unreachable!("every number has a limit: {id}"),
        }
    }
}

// ---------------------------------------------------------------------------------------------
// The report

#[derive(Debug, Serialize)]
pub(crate) struct Report {
    pub ductus: String,
    pub machine: Machine,
    pub interfaces: usize,
    pub pool_threads: usize,
    pub idle_s: f64,
    pub messages: u64,
    pub numbers: Vec<Number>,
    /// The idle window's statements, by text, and rows written, by table.
    pub idle: Seen,
    /// The strict messages' statements and rows (for all of them, not per message).
    pub strict: Seen,
    /// The engine's threads by name (Linux; empty where not read).
    pub threads: BTreeMap<String, u64>,
    /// Every number within its limit.
    pub within: bool,
    pub took_s: f64,
}

/// What a window saw: statements by their text, rows written by table (only tables written).
#[derive(Debug, Default, Serialize)]
pub(crate) struct Seen {
    pub statements: BTreeMap<String, u64>,
    pub rows: BTreeMap<String, i64>,
}

impl Seen {
    fn statements(&self) -> f64 {
        self.statements.values().sum::<u64>() as f64
    }

    fn rows(&self) -> f64 {
        self.rows.values().sum::<i64>() as f64
    }
}

#[derive(Debug, Serialize)]
pub(crate) struct Number {
    pub id: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    /// None: not read on this system (said, and not held against its limit).
    pub value: Option<f64>,
    pub limit: f64,
    pub within: bool,
}

/// What was measured, before it's held against the limits.
#[derive(Debug, Default)]
pub(crate) struct Measured {
    pub start: Duration,
    pub idle_cpu: Option<Duration>,
    pub idle_window: Duration,
    pub idle: Seen,
    pub tasks: usize,
    /// The engine's threads by name; None where they aren't read.
    pub threads: Option<BTreeMap<String, u64>>,
    pub memory_bytes: Option<u64>,
    pub messages: u64,
    pub strict: Seen,
    pub binary_bytes: Option<u64>,
}

/// (id, name, unit) of each number, in the report's order.
const NUMBERS: [(&str, &str, &str); 10] = [
    ("start_s", "start (to every interface up)", "s"),
    ("idle_cpu_percent", "CPU while idle", "% of a core"),
    ("idle_statements", "statements a minute while idle", ""),
    ("idle_rows_written", "rows written a minute while idle", ""),
    ("tasks", "tasks alive", ""),
    ("threads", "threads", ""),
    ("memory_mb", "resident memory", "MB"),
    ("message_rows_written", "rows written per strict message", ""),
    ("message_statements", "statements per strict message", ""),
    ("binary_mb", "binary size", "MB"),
];

impl Measured {
    /// Each number, held against its limit. Idle counts are per minute, so a test's shorter
    /// window compares as a minute would.
    pub fn against(&self, limits: &Limits) -> Vec<Number> {
        let minute = 60.0 / self.idle_window.as_secs_f64().max(0.001);
        let per = |x: f64| x / self.messages.max(1) as f64;
        let mb = |b: u64| b as f64 / 1024.0 / 1024.0;
        NUMBERS
            .iter()
            .map(|&(id, name, unit)| {
                let value = match id {
                    "start_s" => Some(self.start.as_secs_f64()),
                    "idle_cpu_percent" => {
                        self.idle_cpu.map(|c| 100.0 * c.as_secs_f64() / self.idle_window.as_secs_f64().max(0.001))
                    }
                    "idle_statements" => Some(self.idle.statements() * minute),
                    "idle_rows_written" => Some(self.idle.rows() * minute),
                    "tasks" => Some(self.tasks as f64),
                    "threads" => self
                        .threads
                        .as_ref()
                        .map(|t| t.iter().filter(|(name, _)| !v8_platform(name)).map(|(_, n)| n).sum::<u64>() as f64),
                    "memory_mb" => self.memory_bytes.map(mb),
                    "message_rows_written" => Some(per(self.strict.rows())),
                    "message_statements" => Some(per(self.strict.statements())),
                    "binary_mb" => self.binary_bytes.map(mb),
                    _ => unreachable!(),
                };
                let value = value.map(|v| (v * 100.0).round() / 100.0);
                let limit = limits.of(id).limit;
                Number { id, name, unit, value, limit, within: value.is_none_or(|v| v <= limit) }
            })
            .collect()
    }
}

impl Report {
    pub fn text(&self) -> String {
        let mut out = format!(
            "an engine with {} interfaces ({} shared with code, 1 dedicated strict), {} pool threads, idle for {} s, then {} strict messages one at a time\n\n",
            whole(self.interfaces as f64),
            whole(SHARED as f64),
            self.pool_threads,
            self.idle_s,
            self.messages
        );
        out += &format!("  {:<36} {:>12} {:>12}\n", "", "measured", "limit");
        for n in &self.numbers {
            let value = n.value.map_or_else(|| "not read here".to_string(), |v| shown(v, n.unit));
            let mark = match (n.value, n.within) {
                (None, _) => "",
                (_, true) => "ok",
                (_, false) => "OVER",
            };
            out += &format!("  {:<36} {:>12} {:>12}  {mark}\n", n.name, value, shown(n.limit, n.unit));
        }
        out += &format!("\nwhile idle ({} s):\n", self.idle_s);
        out += &listed(&self.idle);
        out += &format!("\nfor the {} strict messages:\n", self.messages);
        out += &listed(&self.strict);
        if !self.threads.is_empty() {
            out += "\nthe engine's threads, by name:\n";
            for (name, n) in &self.threads {
                let note = if v8_platform(name) { "  (V8's own, started as it needs them: not counted)" } else { "" };
                out += &format!("  {:>6}  {name}{note}\n", whole(*n as f64));
            }
        }
        let over: Vec<_> = self.numbers.iter().filter(|n| !n.within).map(|n| n.name).collect();
        if over.is_empty() {
            out += &format!("\nwithin the budget (took {:.0} s)\n", self.took_s);
        } else {
            out += &format!(
                "\nOVER the budget: {}.\nIf the change means it, raise the limit in {LIMITS_PATH} with today's date, what was measured and why. Otherwise, what's new is in the lists above: compare them with main's (the same command on main's build).\n",
                over.join(", ")
            );
        }
        out
    }
}

/// A number with its unit: `0.62 s`, `12`, `148.30 MB`.
fn shown(v: f64, unit: &str) -> String {
    let n = if v.fract() == 0.0 { whole(v) } else { format!("{v:.2}") };
    match unit {
        "" => n,
        "% of a core" => format!("{n}%"),
        u => format!("{n} {u}"),
    }
}

/// A window's statements, most first, then the rows written by table.
fn listed(seen: &Seen) -> String {
    let mut out = String::from("  statements:\n");
    if seen.statements.is_empty() {
        out += "    (none)\n";
    }
    let mut statements: Vec<_> = seen.statements.iter().collect();
    statements.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (text, count) in statements {
        out += &format!("    {:>6}  {text}\n", whole(*count as f64));
    }
    out += "  rows written:\n";
    if seen.rows.is_empty() {
        out += "    (none)\n";
    }
    for (table, rows) in &seen.rows {
        out += &format!("    {:>6}  {table}\n", whole(*rows as f64));
    }
    out
}

// ---------------------------------------------------------------------------------------------
// The run

pub async fn run(o: Options) -> Result<()> {
    let limits = Limits::embedded()?;
    let began = Instant::now();
    let measured = super::in_scratch(&o.database_url, o.yes, |url, _schema, running| async move {
        measure(&url, &running, &Plan::default()).await
    })
    .await?;
    let report = report(measured, &limits, began.elapsed());
    if o.json {
        println!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print!("{}", report.text());
    }
    if !report.within {
        let over: Vec<_> = report.numbers.iter().filter(|n| !n.within).map(|n| n.id).collect();
        bail!("over the budget: {}", over.join(", "));
    }
    Ok(())
}

pub(crate) fn report(m: Measured, limits: &Limits, took: Duration) -> Report {
    let numbers = m.against(limits);
    Report {
        ductus: env!("CARGO_PKG_VERSION").into(),
        machine: machine(),
        interfaces: SHARED + 1,
        pool_threads: POOL_THREADS,
        idle_s: m.idle_window.as_secs_f64().round(),
        messages: m.messages,
        within: numbers.iter().all(|n| n.within),
        numbers,
        idle: m.idle,
        strict: m.strict,
        threads: m.threads.unwrap_or_default(),
        took_s: (took.as_secs_f64() * 10.0).round() / 10.0,
    }
}

/// Start the 1,001-interface engine twice (the first start migrates and records everything as
/// new; the second is the one timed, as a restart), let it settle, count a quiet window, then
/// send strict messages one at a time and count what they cost.
pub(crate) async fn measure(url: &str, running: &Running, plan: &Plan) -> Result<Measured> {
    let dir = tempfile::tempdir().context("making the budget's project folder")?;
    let root = dir.path();
    eprintln!("writing a project of {} interfaces…", whole((SHARED + 1) as f64));
    // The strict interface's and the API's ports held while the others are picked, so none is
    // picked twice.
    let held: Vec<std::net::TcpListener> = (0..2)
        .map(|_| std::net::TcpListener::bind("127.0.0.1:0"))
        .collect::<std::io::Result<_>>()
        .context("finding free ports")?;
    let (port, api) = (held[0].local_addr()?.port(), held[1].local_addr()?.port());
    memory::write_project(root, SHARED)?;
    drop(held);
    write_interface(
        root,
        STRICT,
        &format!(
            "name: {STRICT}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {port} }} }}\nordering: {{ key: PID-3.1 }}\nisolation: dedicated\ndurability: strict\ndestinations: {{ out: {{ file: {{ dir: out, flush: false }} }} }}\n"
        ),
    )?;
    for (path, text) in &plan.extra {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().expect("a file in the project"))?;
        std::fs::write(path, text)?;
    }
    let mut counter = Counter::connect(url).await?;
    let tasks_before = alive_tasks();
    let threads_before = threads();

    eprintln!("a first start (migrations, everything new)…");
    start_engine(root, url, running, options(api)).await?;
    stop(running).await?;

    eprintln!("the start, timed…");
    let began = Instant::now();
    start_engine(root, url, running, options(api)).await?;
    let start = began.elapsed();
    let to = format!("127.0.0.1:{port}");
    let out = root.join("interfaces").join(STRICT).join("out");
    let warm = send(&to, 1, super::Budget::Count(WARM), 0).await;
    delivered(&out, WARM).await?;
    tokio::time::sleep(SETTLE).await;
    // Hourly work (the activity task's "normal for this hour", retention's round) would land in
    // a window crossing the hour: it starts after the hour instead.
    let to_the_hour = 3600 - chrono::Utc::now().timestamp().rem_euclid(3600) as u64;
    if to_the_hour < plan.idle.as_secs() + 5 {
        eprintln!("waiting {to_the_hour} s for the hour to pass (its hourly work isn't a minute's)…");
        // Past the hour, and the rows its work wrote reported (within 10 s).
        tokio::time::sleep(Duration::from_secs(to_the_hour + 20)).await;
    }

    eprintln!("idle for {} s, counting…", plan.idle.as_secs());
    let rows = counter.rows_written().await?;
    let count = Count::start();
    let cpu_before = cpu();
    let idle_began = Instant::now();
    tokio::time::sleep(plan.idle).await;
    let idle_window = idle_began.elapsed();
    let idle_cpu = cpu().zip(cpu_before).map(|(after, before)| after.saturating_sub(before));
    let statements = count.take();
    let tasks = alive_tasks().saturating_sub(tasks_before);
    let threads = threads().zip(threads_before).map(|(after, before)| {
        after
            .into_iter()
            .map(|(name, n)| {
                let was = before.get(&name).copied().unwrap_or(0);
                (name, n.saturating_sub(was))
            })
            .filter(|(_, n)| *n > 0)
            .collect()
    });
    let memory_bytes = resident();
    let after_idle = counter.rows_written().await?;
    let idle = Seen { statements, rows: written(&rows, &after_idle) };

    eprintln!("{} strict messages, one at a time…", plan.messages);
    // Each message alone: sent, delivered, and its statements over before the next goes, so each
    // is a batch of its own and the count per message is the same in every run (sent together,
    // deliveries batch differently each time).
    let count = Count::start();
    let mut answered = warm.sent.answered;
    for i in 0..plan.messages {
        answered += send(&to, 1, super::Budget::Count(1), super::MEASURED_SEQ + i).await.sent.answered;
        delivered(&out, WARM + i + 1).await?;
        quiet(&count, MESSAGE_QUIET).await;
    }
    let statements = count.take();
    if answered != WARM + plan.messages {
        bail!("the budget's engine answered {answered} of {} messages", WARM + plan.messages);
    }
    tokio::time::sleep(REPORTED).await;
    let strict = Seen { statements, rows: written(&after_idle, &counter.rows_written().await?) };
    stop(running).await?;
    counter.close().await;
    let binary_bytes = std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len());
    Ok(Measured {
        start,
        idle_cpu,
        idle_window,
        idle,
        tasks,
        threads,
        memory_bytes,
        messages: plan.messages,
        strict,
        binary_bytes,
    })
}

/// Wait until no statement came for `gap` (the delivery's status is written after its file), at
/// most `QUIET_AT_MOST` (something running more often never leaves a gap).
async fn quiet(count: &Count, gap: Duration) {
    let began = Instant::now();
    let mut last = (count.so_far(), Instant::now());
    while last.1.elapsed() < gap && began.elapsed() < QUIET_AT_MOST {
        tokio::time::sleep(Duration::from_millis(10)).await;
        let now = count.so_far();
        if now != last.0 {
            last = (now, Instant::now());
        }
    }
}

/// Rows written between two readings, by table (only tables written).
fn written(before: &BTreeMap<String, i64>, after: &BTreeMap<String, i64>) -> BTreeMap<String, i64> {
    after
        .iter()
        .map(|(table, n)| (table.clone(), n - before.get(table).copied().unwrap_or(0)))
        .filter(|(_, n)| *n != 0)
        .collect()
}

fn options(api: u16) -> ductus_runtime::EngineOptions {
    ductus_runtime::EngineOptions {
        env: super::ENV.into(),
        pool_threads: POOL_THREADS,
        // The API on, as an engine runs: what it adds while idle is counted too.
        api_listen: Some(format!("127.0.0.1:{api}")),
        ..Default::default()
    }
}

fn write_interface(root: &Path, name: &str, yaml: &str) -> Result<()> {
    let folder = root.join("interfaces").join(name);
    std::fs::create_dir_all(&folder)?;
    project_files(root)?;
    std::fs::write(folder.join("interface.yaml"), yaml)?;
    Ok(())
}

/// Wait until `count` files are in the destination's folder (its hidden part files aside).
async fn delivered(dir: &Path, count: u64) -> Result<()> {
    let began = Instant::now();
    loop {
        let files = std::fs::read_dir(dir)
            .map(|d| d.flatten().filter(|e| !e.file_name().to_string_lossy().starts_with('.')).count())
            .unwrap_or(0) as u64;
        if files >= count {
            return Ok(());
        }
        if began.elapsed() > DELIVERY_WAIT {
            bail!("{files} of {count} strict messages delivered after {} s", DELIVERY_WAIT.as_secs());
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn alive_tasks() -> usize {
    tokio::runtime::Handle::current().metrics().num_alive_tasks()
}

/// V8's platform workers (background GC and compilation): V8 starts them as it needs them, up to
/// its own cap, so their number differs from run to run (3 or 4 on the same machine) and isn't
/// the engine's to budget.
fn v8_platform(thread: &str) -> bool {
    thread.starts_with("V8 ")
}

/// This process's threads, by name (`comm`: what `top -H` shows; numbers in it are kept, so
/// `pool-1` and `pool-2` are told apart).
#[cfg(target_os = "linux")]
fn threads() -> Option<BTreeMap<String, u64>> {
    let mut by_name = BTreeMap::new();
    for task in std::fs::read_dir("/proc/self/task").ok()?.flatten() {
        let name = std::fs::read_to_string(task.path().join("comm")).unwrap_or_default();
        *by_name.entry(name.trim().to_string()).or_default() += 1;
    }
    Some(by_name)
}

#[cfg(not(target_os = "linux"))]
fn threads() -> Option<BTreeMap<String, u64>> {
    None
}

/// This process's CPU time, user and system.
#[cfg(unix)]
fn cpu() -> Option<Duration> {
    // SAFETY: getrusage fills the struct it's given, which is plain data.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    // SAFETY: as above; RUSAGE_SELF is this process.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) } != 0 {
        return None;
    }
    let t = |tv: libc::timeval| Duration::from_secs(tv.tv_sec as u64) + Duration::from_micros(tv.tv_usec as u64);
    Some(t(usage.ru_utime) + t(usage.ru_stime))
}

#[cfg(not(unix))]
fn cpu() -> Option<Duration> {
    None
}

#[cfg(target_os = "linux")]
fn resident() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: u64 =
        status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.trim().trim_end_matches("kB").trim().parse().ok()?;
    Some(kb * 1024)
}

#[cfg(not(target_os = "linux"))]
fn resident() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_limits_parse_and_every_number_has_one() {
        let limits = Limits::embedded().unwrap();
        for (id, _, _) in NUMBERS {
            let l = limits.of(id);
            assert!(l.limit >= 0.0 && !l.measured.is_empty() && !l.on.is_empty() && !l.why.is_empty(), "{id}");
        }
    }

    #[test]
    fn statements_are_one_line_and_long_ones_cut() {
        assert_eq!(statement("SELECT  a,\n   b FROM t"), "SELECT a, b FROM t");
        let long = statement(&"word ".repeat(100));
        assert!(long.ends_with(" …") && long.chars().count() == 142, "{long}");
    }

    fn quiet() -> Measured {
        Measured {
            start: Duration::from_millis(600),
            idle_cpu: Some(Duration::ZERO),
            idle_window: Duration::from_secs(60),
            messages: 100,
            ..Default::default()
        }
    }

    /// A new periodic statement fails the budget, the report names it and says what to do; a
    /// shorter window counts per minute.
    #[test]
    fn a_number_over_its_limit_fails_and_the_statement_is_named() {
        let limits = Limits::embedded().unwrap();
        let ok = report(quiet(), &limits, Duration::from_secs(70));
        assert!(ok.within, "{}", ok.text());
        let allowed = limits.idle_statements.limit as u64;
        let mut m = quiet();
        m.idle.statements.insert("SELECT something FROM new_table".into(), allowed + 1);
        let over = report(m, &limits, Duration::from_secs(70));
        assert!(!over.within);
        let text = over.text();
        assert!(text.contains("OVER the budget: statements a minute while idle."), "{text}");
        assert!(text.contains("SELECT something FROM new_table"), "{text}");
        assert!(text.contains(LIMITS_PATH), "{text}");
        let mut m = quiet();
        m.idle_window = Duration::from_secs(10);
        m.idle.statements.insert("SELECT 1".into(), allowed / 6 + 1);
        assert!(!report(m, &limits, Duration::ZERO).within);
    }

    #[test]
    fn rows_written_are_the_difference_by_table() {
        let before = BTreeMap::from([("messages".to_string(), 10), ("engines".to_string(), 2)]);
        let after =
            BTreeMap::from([("messages".to_string(), 30), ("engines".to_string(), 2), ("audit_log".to_string(), 1)]);
        assert_eq!(
            written(&before, &after),
            BTreeMap::from([("audit_log".to_string(), 1), ("messages".to_string(), 20)])
        );
    }

    /// The test of the test (0.8.4): an interface that runs every second, added to the budget's
    /// project, is counted while idle and fails the budget, its statements and rows named. Against
    /// the test database, in a schema of its own; the counting layer sees only this process's
    /// engine, so other tests' engines on the same database don't count.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_periodic_query_added_fails_the_budget() {
        let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
        use tracing_subscriber::layer::SubscriberExt;
        let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry().with(layer()));
        let limits = Limits::embedded().unwrap();
        let plan = Plan {
            idle: Duration::from_secs(10),
            messages: 10,
            extra: vec![
                (
                    "interfaces/budget-every-second/interface.yaml".into(),
                    "name: budget-every-second\nsource: { schedule: { every: 1s } }\nformat: text\nscript: run.ts\ndestinations: { out: { file: { dir: out, flush: false } } }\n".into(),
                ),
                (
                    "interfaces/budget-every-second/run.ts".into(),
                    "export function transform(text: string) {\n  return text;\n}\n".into(),
                ),
            ],
        };
        let measured =
            super::super::in_scratch(&db, true, |url, _, running| async move { measure(&url, &running, &plan).await })
                .await
                .unwrap();
        let r = report(measured, &limits, Duration::ZERO);
        let text = r.text();
        let number = |id: &str| r.numbers.iter().find(|n| n.id == id).unwrap();
        assert!(!number("idle_statements").within, "{text}");
        assert!(!number("idle_rows_written").within, "{text}");
        assert!(r.idle.statements.keys().any(|k| k.contains("INSERT INTO messages")), "{text}");
        assert!(r.idle.rows.get("messages").is_some_and(|&n| n >= 5), "the schedule's messages are counted: {text}");
        assert!(number("message_rows_written").value.unwrap() >= 2.0, "a strict message writes rows: {text}");
    }
}
