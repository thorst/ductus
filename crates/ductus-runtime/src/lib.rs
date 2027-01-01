//! Runs interfaces: receive → persist → ACK, then workers transform and deliver.

pub mod accepting;
pub mod activity;
pub mod alerts;
pub mod allow;
pub mod api;
pub mod api_doc;
pub mod archive;
pub mod archive_replay;
pub mod audit;
pub mod callers;
pub mod cert_show;
pub mod certificates;
pub mod changes;
pub mod child;
pub mod cluster;
pub mod code;
pub mod cold;
pub mod compose;
pub mod control;
pub mod deploy;
pub mod deployment;
mod destination;
pub mod doctor;
pub mod events;
pub mod extensions;
pub mod fallback;
pub mod fault;
mod fetch_guard;
mod files;
pub mod gate;
pub mod git;
pub mod handover;
pub mod hangs;
pub mod health;
pub mod heap_trend;
pub mod history;
mod http;
pub mod in_place;
mod ingest;
pub mod inspect;
#[cfg(unix)]
mod kerberos;
pub mod key_functions;
pub mod keys;
pub mod lanes;
#[cfg(windows)]
pub mod launcher;
pub mod ldap;
pub mod licensing;
mod limiter;
pub mod link;
pub mod load_test;
mod lookup_cache;
pub mod maintenance;
pub mod mssql;
pub mod oauth;
pub mod otlp;
pub mod ownership;
pub mod paging;
pub mod pg_settings;
pub mod pgp;
pub mod project;
mod provenance;
mod queue_check;
pub mod release;
pub mod reload;
pub mod replay;
pub mod retention;
mod schedule;
pub mod scheduled_deploys;
mod serve;
mod services;
mod sftp;
pub mod sources;
pub mod stall;
pub mod standby;
pub mod stats;
pub mod systemd;
pub mod tls;
pub mod traces;
pub mod try_message;
mod worker;

use anyhow::{Context, Result, bail};
use ductus_core::config::{Isolation, Source};
use ductus_core::{Environment, InterfaceConfig};
use ductus_store::Store;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;

/// Load every `interfaces/*/interface.yaml` under `root`.
pub fn load_interfaces(root: &Path, env: &Environment) -> Result<Vec<InterfaceConfig>> {
    let dir = root.join("interfaces");
    let mut configs = Vec::new();
    for entry in std::fs::read_dir(&dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.join("interface.yaml").is_file() {
            configs.push(InterfaceConfig::load_in(&path, env)?);
        }
    }
    configs.sort_by(|a, b| a.name.cmp(&b.name));
    let mut names: Vec<_> = configs.iter().map(|c| c.name.as_str()).collect();
    names.dedup();
    if names.len() != configs.len() {
        bail!("two interfaces share a name");
    }
    Ok(configs)
}

/// What a start refuses about its interfaces taken together, with the project's files: two
/// wanting one port or HTTP route, routes to interfaces that can't take them, the REST API's port
/// (`api_port`) wanted by an interface, names missing from resources.yaml, certificates that a
/// listener (or the API, `api_tls`) presents or a connection trusts that aren't there or can't
/// be used, and `alert:` naming what ductus.yaml's `alerts` (`alerts`) doesn't have. The first
/// kind found refuses, every problem of it listed. An interface nothing routes to is a warning.
///
/// The start runs it over every interface; a deploy in place that adds or removes interfaces runs
/// it over the set it would leave running (the project's files are the engine's: a change to them
/// is a handover), so it refuses what the next start would.
pub(crate) fn check_together(
    configs: &[&InterfaceConfig],
    resources: &ductus_core::Resources,
    api_port: Option<u16>,
    api_tls: Option<&ductus_core::tls::ListenTls>,
    alerts: Option<&ductus_core::alerts::AlertSettings>,
    otlp: Option<&ductus_core::telemetry::Otlp>,
) -> Result<()> {
    let configs = || configs.iter().copied();
    let conflicts = ductus_core::config::check_endpoints(configs());
    if !conflicts.is_empty() {
        bail!("port conflicts:\n  {}", conflicts.join("\n  "));
    }
    let routes = ductus_core::config::check_routes(configs());
    if !routes.is_empty() {
        bail!("routes between interfaces:\n  {}", routes.join("\n  "));
    }
    for name in ductus_core::config::unrouted(configs()) {
        tracing::warn!(interface = %name, "has `source: internal` but no interface routes to it: it will get nothing");
    }
    if let Some(port) = api_port
        && let Some(l) = ductus_core::ports::listeners(configs()).into_iter().find(|l| l.port == port)
    {
        bail!("port {port}: the REST API (`api.listen` in ductus.yaml) and interface `{}` both want it", l.interface);
    }
    let missing = resources.missing_references(configs());
    if !missing.is_empty() {
        bail!("{}", missing.join("\n"));
    }
    let mut tls_problems = ductus_core::tls::check(&ductus_core::tls::listeners(configs(), api_tls), resources);
    let outbound = ductus_core::tls::outbound(configs(), resources, alerts, otlp);
    tls_problems.extend(ductus_core::tls::check_outbound(&outbound, resources));
    tls_problems.extend(ductus_core::pgp::check(configs(), resources).into_iter().map(|p| p.text));
    if !tls_problems.is_empty() {
        bail!("{}", tls_problems.join("\n"));
    }
    if let Some(a) = alerts {
        let wrong: Vec<_> = configs().flat_map(|c| a.check_interface(&c.name, &c.alert)).collect();
        if !wrong.is_empty() {
            bail!("{}", wrong.join("\n"));
        }
    }
    Ok(())
}

/// Engine-wide settings.
pub struct EngineOptions {
    /// Threads in the shared worker pool. Default: one per CPU core.
    pub pool_threads: usize,
    /// Maximum PostgreSQL connections.
    pub db_connections: u32,
    /// Environment whose variables and secrets fill in the config (e.g. "dev", "prod").
    pub env: String,
    /// Where the REST API listens (`host:port` or `off`), instead of `api.listen` in ductus.yaml.
    pub api_listen: Option<String>,
    /// How long a stop may take before the engine exits anyway (see `stop`).
    pub stop_timeout: Duration,
    /// Another way to ask for the stop a signal asks for: the Windows service manager's Stop
    /// (cancelled once; every engine in the process heeds it, a handover's new one too).
    pub stop_request: Option<tokio_util::sync::CancellationToken>,
    /// Called once when every interface and the API are up (the service reports Running then).
    pub on_started: Option<Box<dyn FnOnce() + Send>>,
    /// Take handovers (`ductus handover`, deploys, reloads): `ductus run` does, `ductus dev` not.
    pub control: bool,
    /// Without `control`: take reloads in place from the API (`POST /engine/reload`), refusing what
    /// needs the handover and changes to an interface under `inspect` (`ductus dev`, 0.7.6.3).
    pub reloads_in_place: bool,
    /// How to start an engine again in this process, with its settings read again (the CLI's
    /// `run` gives one): for a handover without a new process (`handover`) and for a start again
    /// after a new engine failed once the old one let go. None: no in-process handover.
    pub rebuild: Option<handover::Rebuild>,
    /// Take over from the running engine that started this one (`handover`).
    pub takeover: Option<Arc<handover::Takeover>>,
    /// `ductus dev --inspect`: interfaces a debugger may attach to (never `ductus run`).
    pub inspect: Option<Inspect>,
    /// Release mode (`ductus run --releases DIR`, 0.7.4.4): run the release deployed here, not
    /// the project folder `run` is given.
    pub releases: Option<deploy::Mode>,
    /// A standby's start (1.2.2, `standby`): interfaces run by a live engine are `NotYet`, not a
    /// refused start: nothing recorded, and the standby waits again.
    pub standby: bool,
    /// The cluster this engine is a member of (1.2.3, `ductus run --cluster`, `cluster`): its
    /// interfaces' lanes are shared with the other members. None: an engine on its own.
    pub cluster: Option<String>,
    /// A cluster member's pools (1.2.5, `ductus run --pool`): it runs only the interfaces whose
    /// `pool:` is one of them. Empty: the pool `default` (interfaces without `pool:`).
    pub pools: Vec<String>,
    /// A cluster member's role (1.2.5, `ductus run --role`): whether it listens, delivers, or both.
    pub role: cluster::Role,
}

/// What an engine was started with that its settings outside the project can change (ductus.env,
/// `--env-file`, the command line), by what each is: compared by a reload in this process, which
/// hands over when one differs (0.7.5.3). The database's address is kept as a hash (it may hold a
/// password); only the names of what changed are ever said.
pub(crate) fn started_with(root: &Path, database_url: &str, options: &EngineOptions) -> Vec<(&'static str, String)> {
    use sha2::Digest;
    vec![
        ("the project folder", root.display().to_string()),
        ("the database", code::hex(&sha2::Sha256::digest(database_url.as_bytes()))),
        ("the environment", options.env.clone()),
        ("the API's address", format!("{:?}", options.api_listen)),
        ("the worker pool's size", options.pool_threads.to_string()),
        ("the database connections", options.db_connections.to_string()),
        ("the stop's time limit", format!("{:?}", options.stop_timeout)),
        ("release mode", format!("{:?}", options.releases.as_ref().map(|m| &m.dir))),
    ]
}

/// Interfaces a debugger may attach to, served by `inspector`. Each gets a thread and isolate of
/// its own for the run (all its workers on it, if it's dedicated), so a pause or an endless loop
/// under the debugger holds only that interface: receiving, ACKs and every other interface go on.
pub struct Inspect {
    pub inspector: Arc<inspect::Inspector>,
    /// By name.
    pub interfaces: Vec<String>,
}

impl Inspect {
    /// Each named interface exists and has code to debug.
    fn check(&self, configs: &[InterfaceConfig]) -> Result<()> {
        for name in &self.interfaces {
            match configs.iter().find(|c| &c.name == name) {
                None => bail!(
                    "`--inspect {name}`: no such interface (there are: {})",
                    configs.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(", ")
                ),
                Some(c) if !c.has_code() => {
                    bail!(
                        "`--inspect {name}`: it has no code to debug (no `script:` in its interface.yaml, on it or its destinations)"
                    )
                }
                Some(_) => {}
            }
        }
        Ok(())
    }
}

impl Default for EngineOptions {
    fn default() -> Self {
        Self {
            pool_threads: std::thread::available_parallelism().map_or(4, |n| n.get()),
            db_connections: 32,
            env: "dev".into(),
            api_listen: None,
            stop_timeout: STOP_TIMEOUT,
            stop_request: None,
            on_started: None,
            control: false,
            reloads_in_place: false,
            rebuild: None,
            takeover: None,
            inspect: None,
            releases: None,
            standby: false,
            cluster: None,
            pools: Vec::new(),
            role: cluster::Role::Both,
        }
    }
}

/// Start every interface under `root` and run until Ctrl-C or SIGTERM (or until drained, when a
/// drain asked to stop, or handed over to a new engine: `handover`); then stop cleanly (`stop`).
/// A handover in this process goes on with the new engine: this returns when the last engine
/// that ran here ended.
pub async fn run(root: &Path, database_url: &str, options: EngineOptions) -> Result<()> {
    handover::remember_executable();
    systemd::init();
    // What a hang the service ended before this start left (said, alerted; the cap refuses the
    // start), and the stall detector from now on.
    hangs::start()?;
    let (rebuild, stop) = (options.rebuild.clone(), options.stop_request.clone());
    let mut ended = on_a_worker(run_one(root.to_path_buf(), database_url.to_string(), options)).await;
    loop {
        ended = match ended {
            Ok(Ended::Stopped) => {
                // The last engine here ended: the ports close now, as a stop always closed them,
                // not when the process exits (the Windows service reports Stopped before that).
                systemd::close_all();
                return Ok(());
            }
            Ok(Ended::HandedOver(next)) => match next.task.await {
                Ok(ended @ Ok(_)) => ended,
                // It was ready but failed once this one let go (its interfaces untouched or
                // released again): a plain start in this process, on the same sockets (senders
                // wait). The deployment it would have recorded isn't, so a release-mode start
                // runs the release that ran before.
                failed => {
                    let why = match failed {
                        Ok(Err(e)) => format!("{e:#}"),
                        Err(e) => format!("it panicked: {e}"),
                        Ok(Ok(_)) => unreachable!(),
                    };
                    let what = if next.releases { "the release that ran before" } else { "the project as it is" };
                    tracing::error!(error = %why, "the new engine failed after the old one let go: starting {what} again in this process");
                    match rebuild.as_ref().map(|rebuild| rebuild()) {
                        Some(Ok(handover::Restart { root, database_url, mut options })) => {
                            // The service manager's stop reaches it too.
                            options.stop_request = stop.clone();
                            on_a_worker(run_one(root, database_url, options)).await
                        }
                        Some(Err(e)) => Err(e.context("reading the engine's settings again to start it again")),
                        None => Err(anyhow::anyhow!("{why}")),
                    }
                }
            },
            Err(e) => {
                // A failed or refused start: senders are refused while it's down, as without
                // systemd (nothing while a takeover from another process hasn't taken over: the
                // sockets are the old engine's).
                systemd::abandon();
                systemd::close_all();
                return Err(e);
            }
        };
    }
}

/// The stack of each thread an engine runs on (`runtime`): what Linux gives a main thread. An
/// engine does deep work in its own task (a reload or a deploy applied in place runs in
/// `run_one`'s future), and a debug build's frames are large: tokio's default 2 MB overflowed in
/// an in-process handover's new engine at its first in-place deploy, while the first engine,
/// then polled on the main thread, had 8 MB (2026-12-04). Virtual memory: only what's touched is used.
pub const THREAD_STACK: usize = 8 << 20;

/// The tokio runtime to run engines on (`ductus run`, the Windows service): multi-threaded, each
/// thread with `THREAD_STACK`.
pub fn runtime() -> std::io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread().enable_all().thread_stack_size(THREAD_STACK).build()
}

/// An engine, run as a task of its own: every engine runs on a runtime thread, the first as its
/// successors do (an in-process handover spawns the new engine), never on the thread that called
/// `run` (the main thread's stack is 1 MB on Windows; the service's thread is the system's).
async fn on_a_worker(
    engine: std::pin::Pin<Box<dyn std::future::Future<Output = Result<Ended>> + Send>>,
) -> Result<Ended> {
    match tokio::spawn(engine).await {
        Ok(ended) => ended,
        Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
        Err(e) => Err(anyhow::anyhow!("the engine's task ended without an answer: {e}")),
    }
}

/// After an in-process handover, once the engine taken over from has ended, and after a worker
/// thread's renewal (`in_place::renew_beside`), once the old thread has ended: give the memory it
/// freed back to the system. glibc keeps what a thread's arena freed for that arena, and the
/// ended threads are gone, so without this the process grew a few MB at every handover
/// (measured at 1,001 interfaces: 94 → 221 MB over ten; with it: see `bench-handover.sh`
/// IN_PROCESS=1). Beside the engine, 3 s later, off the async threads; nothing elsewhere (other
/// allocators return memory themselves).
pub(crate) fn give_back_freed_memory() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        // SAFETY: malloc_trim has no preconditions; it only returns free pages to the system.
        let _ = tokio::task::spawn_blocking(|| unsafe { libc::malloc_trim(0) }).await;
    });
}

/// How an engine's run ended.
pub(crate) enum Ended {
    /// It stopped (a signal, the service manager, a drain that stops, a handover to a new
    /// process): the process ends.
    Stopped,
    /// A new engine in this process took over: the run goes on with it.
    HandedOver(handover::Next),
}

/// One engine's run, from its start to its end. A takeover that fails tells the engine it took
/// over from why; in this process, what it bound anew closes then (the sockets it shares with
/// the running engine stay).
///
/// Boxed with its `Send` said: an engine's run may start the next one's (`handover`), and the
/// compiler can't prove that cycle `Send` by itself.
fn run_one(
    root: PathBuf,
    database_url: String,
    options: EngineOptions,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Ended>> + Send>> {
    Box::pin(async move {
        let takeover = options.takeover.clone();
        let result = run_engine(&root, &database_url, options).await;
        if let (Err(e), Some(t)) = (&result, &takeover) {
            // The old engine says why (and goes on, if it hadn't let go yet).
            t.failed(&format!("{e:#}")).await;
            if t.in_process() {
                systemd::abandon_takeover();
            }
        }
        result
    })
}

async fn run_engine(root: &Path, database_url: &str, mut options: EngineOptions) -> Result<Ended> {
    // Everything this engine started that outlives a step (listeners, schedules, file pickup,
    // hourly jobs, worker threads, the API) ends with it, however it ends: in a process that goes
    // on (an in-process handover, a start again) nothing of an engine that ended may linger.
    let ended = tokio_util::sync::CancellationToken::new();
    let _end = ended.clone().drop_guard();
    let mut phases = Phases::new();
    let settings_at_start = started_with(root, database_url, &options);
    // Release mode: the release to run comes from the database (a deploy's handover names it),
    // unpacked into its folder the first time; that folder is the project from here on. The
    // database is connected (and migrated) first for it, once.
    let (root, releases, connected) = match &options.releases {
        None => (root.to_path_buf(), None, None),
        Some(mode) => {
            let store = Store::connect(database_url, options.db_connections).await?;
            let asked = match &options.takeover {
                Some(t) => t.predecessor().await?.asked.release,
                None => None,
            };
            let (root, releases) = deploy::resolve(&store, &options.env, mode, asked.as_deref()).await?;
            phases.mark("release mode: release found and unpacked");
            (root, Some(releases), Some(store))
        }
    };
    let root = root.as_path();
    let running_release = releases.as_ref().and_then(|r| r.running());
    // The project's own files, read once: the engine is built from these texts, and keeps them (a
    // reload in folder mode compares the folder with them).
    let project_files = ductus_core::project_files::ProjectFiles::read(root, &options.env)?;
    let env = Environment::from_files(root, &project_files)?;
    // Said in the start's line: which of the code's `console` lines this environment logs.
    let console = env.console().as_str();
    let configs = load_interfaces(root, &env)?;
    phases.mark("interface.yaml files read");
    // Loaded now so a missing variable or secret stops startup; used by interface code (v0.4).
    use ductus_core::project_files::{DOCS_SCHEMA, RESOURCES, SETTINGS};
    let resources = ductus_core::Resources::from_text(root, project_files.text(RESOURCES), &env)?;
    let settings = ductus_core::settings::Settings::from_text(root, project_files.text(SETTINGS))?;
    let alert_settings = settings.alerts(&env)?;
    let otlp_settings = settings.telemetry(&env)?.otlp;
    // The cold tier's stores (1.3.6), with their secrets: a broken one stops the start here, and
    // so does an interface naming a store that isn't there (the official build; the community
    // edition says it keeps their segments in Postgres).
    let cold_stores = settings.cold_stores(&env)?;
    if extensions::get().cold.is_some() {
        for c in configs.iter().filter(|c| c.archive.enabled()) {
            if let Some(cold) = ductus_core::archive::ArchivePolicy::cold_of(c.archive.policy(), &settings.archive) {
                let windows = ductus_core::archive::Windows::resolve(c.archive.policy(), &settings.archive);
                ductus_core::cold::check_used(cold, &windows, &cold_stores)
                    .with_context(|| format!("interface `{}`", c.name))?;
            }
        }
    }
    // Before any listener is made: each takes the limit when made.
    accepting::set_max_connections(settings.listeners.max_connections);
    let heap_mb = settings.isolates.heap_mb;
    let superseded_bytes = settings.isolates.superseded_bytes();
    let api_address = settings.api.address(options.api_listen.as_deref())?;
    let link_address = settings.link.as_ref().map(|l| l.address()).transpose()?;
    // Release mode before the first deploy runs none, waiting for one.
    let waiting_for_a_release = releases.as_ref().is_some_and(|r| r.running().is_none());
    if configs.is_empty() && !waiting_for_a_release {
        bail!("no interfaces found under {}", root.join("interfaces").display());
    }
    // Started by a service manager (the deployment's `how`): the Windows service, or systemd (which
    // gives every unit's processes `INVOCATION_ID`).
    let service = options.stop_request.is_some() || std::env::var_os("INVOCATION_ID").is_some();
    let inspected = options.inspect.take();
    let debugged_names: Vec<String> = inspected.as_ref().map(|i| i.interfaces.clone()).unwrap_or_default();
    if let Some(inspect) = &inspected {
        inspect.check(&configs)?;
    }
    check_together(
        &configs.iter().collect::<Vec<_>>(),
        &resources,
        api_address.as_ref().map(|(_, port)| *port),
        settings.api.tls.as_ref(),
        alert_settings.as_ref(),
        otlp_settings.as_ref(),
    )?;
    // A cluster member runs its pools' interfaces (1.2.5): checked together above, as the project.
    let configs = match &options.cluster {
        Some(_) => cluster::member_runs(configs, &options.pools, options.role)?,
        None => configs,
    };
    let takes_input = options.cluster.is_none() || options.role.takes_input();
    // Every certificate and OpenPGP key, before the database: a broken or expired one stops the
    // start here.
    let certificates = Arc::new(tls::Certificates::load(&resources.certificates)?.with_pgp(&resources.pgp)?);
    let server_tls = |t: &Option<ductus_core::tls::ListenTls>, alpn: &[&[u8]]| {
        t.as_ref().map(|t| certificates.server(t, alpn)).transpose()
    };
    const HTTP1: &[&[u8]] = &[b"http/1.1"];
    if let Some((host, port)) = &api_address
        && settings.api.tls.is_none()
        && !ductus_core::settings::loopback(host)
    {
        tracing::warn!(
            %host,
            port,
            "the REST API listens on the network without TLS: passwords and tokens cross it readable, and browsers \
             won't keep the session cookie; add `tls: {{ certificate: <name> }}` to `api` in ductus.yaml"
        );
    }
    let directory = ldap::Directory::new(settings.auth.ldap.as_ref(), &resources, &certificates)?;
    for name in resources.insecure_ldap() {
        tracing::warn!(
            directory = name,
            "plain ldap:// (`plaintext: true`): passwords cross the network readable; use ldaps:// or starttls"
        );
    }
    for (name, mode) in resources.unverified_postgres() {
        tracing::warn!(
            database = name,
            tls = mode.label(),
            "its certificate isn't checked: whoever answers at its address is believed (and sees every query); set `tls: verify-full` (with `ca:` for a private CA)"
        );
    }
    for name in resources.unverified_sqlserver() {
        tracing::warn!(
            database = name,
            tls = "trust_server_certificate",
            "its certificate isn't checked: whoever answers at its address is believed (and sees every query); remove `trust_server_certificate` (with `ca:` for a private CA)"
        );
    }
    for name in resources.ntlm_sqlserver() {
        tracing::warn!(
            database = name,
            auth = "windows",
            "nothing says where the Windows account's domain is, so it logs in with NTLM (never Kerberos): Microsoft \
             is retiring NTLM and some domains block it; give `host` as the server's full name, or name the domain \
             controllers in `kdc`"
        );
    }
    let alerts = match alert_settings {
        Some(a) => {
            for warning in a.warnings() {
                tracing::warn!("{warning}");
            }
            Some(Arc::new(alerts::Alerts::new(a, settings.owners.clone(), &options.env, certificates.clone())?))
        }
        None => None,
    };
    // Its client only (no connection yet): the pushes start beside the start.
    let otlp = otlp_settings.map(|o| otlp::Otlp::new(o, &certificates).map(Arc::new)).transpose()?;
    let traces = otlp.as_ref().and_then(|o| o.traces.clone());
    // Host names in `allow:` lists, looked up while the database connects (needed before
    // anything listens); nothing at all when no list names a host.
    let allow_lists = configs.iter().filter_map(|c| c.source.allow()).chain(settings.api.allow.iter());
    let names = allow::Names::new(allow::names_in(allow_lists), allow::system_resolver());
    let resolving = (!names.is_empty()).then(|| {
        let names = names.clone();
        tokio::spawn(async move { names.resolve_all().await })
    });
    let admission = |listener: &str, host: &str, port: u16, list: Option<&ductus_core::allow::Allow>| {
        list.map(|a| allow::Admission::new(listener, host, port, a, names.clone())).transpose()
    };
    // Key functions (`{ script: key.ts }`) load on the engine's key thread while the database
    // connects: their intakes need them, nothing before. No interface with one, no thread.
    let consoles = Arc::new(ductus_core::console::Consoles::new(env.console()));
    let keys = key_functions::KeyThread::new(root.to_path_buf(), consoles.clone());
    let mut key_loads: std::collections::HashMap<String, tokio::task::JoinHandle<_>> = configs
        .iter()
        .filter(|c| !c.responds() && !c.key_scripts().is_empty())
        .map(|c| {
            let (keys, config) = (keys.clone(), c.clone());
            (c.name.clone(), tokio::spawn(async move { keys.load(&config).await }))
        })
        .collect();
    phases.mark("project loaded and checked");
    let store = match connected {
        Some(store) => store,
        None => Store::connect(database_url, options.db_connections).await?,
    };
    phases.mark("database connected and migrated");
    {
        // The stall detector's report says how this engine's pool stood (it lets the last one go).
        let store = store.clone();
        stall::watch_pool(move || store.connections());
    }
    log_database_security(&store, database_url).await;
    // Before anything is changed for an interface (its lanes, deliveries reconciled, retention
    // applied, workers started): it must be this engine's. A takeover only checks that now, and
    // claims once the engine it takes over from let go.
    let instance = audit::new_instance();
    // A cluster's member (1.2.3): the build must have a coordinator, and allow it here (the
    // license, in production), before anything is claimed.
    let coordinator = match &options.cluster {
        None => None,
        Some(cluster) => Some((
            cluster.clone(),
            cluster_allowed(&store, options.standby, options.takeover.is_some(), &options.env).await?,
        )),
    };
    let me = ownership::Me {
        instance: instance.clone(),
        host: audit::host_name(),
        environment: options.env.clone(),
        cluster: options.cluster.clone(),
        pools: options.pools.clone(),
        role: options.role,
    };
    // Every delivery status this engine saves passes the fence (`Store::for_engine`): if another
    // engine took one of its interfaces over while it was cut off, the save fails and it stops. A
    // cluster member's passes its lane's fence too.
    let store = store.for_engine(&instance);
    // Reads of cold segments go through these; the mover starts with retention (`settle_in`).
    if let Some(tier) = &extensions::get().cold
        && !cold_stores.is_empty()
    {
        store.set_cold(
            tier.open(&cold_stores).context("opening the cold tier's stores (`cold_stores` in ductus.yaml)")?,
        );
    }
    let store = if coordinator.is_some() { store.in_cluster() } else { store };
    let queued: Vec<String> = configs.iter().filter(|c| !c.responds()).map(|c| c.name.clone()).collect();
    let wanted: Vec<_> = configs.iter().filter_map(lanes::Wanted::of).collect();
    let takeover = options.takeover.clone();
    let standby = options.standby;
    // A cluster member's takeover (1.2.6) joins the cluster as any member does: the engine it takes
    // over from is a member too, so nothing is waited for to claim; it stops once this one is ready,
    // and its lanes go to the members (this one among them) as when any member stops.
    let joins_beside = takeover.is_some() && coordinator.is_some();
    let owner = Arc::new(match &takeover {
        None => ownership::Owner::claim(&store, me, queued.clone(), standby).await?,
        Some(t) if joins_beside => {
            let from = t.predecessor().await?;
            tracing::info!(pid = from.pid, version = %from.version, "taking over from a member of the cluster: joining beside it");
            ownership::Owner::claim(&store, me, queued.clone(), false).await?
        }
        Some(t) => {
            let from = t.predecessor().await?;
            tracing::info!(pid = from.pid, version = %from.version, "taking over from the running engine: getting ready beside it");
            ownership::Owner::prepare(&store, me, queued.clone(), &from.instance).await?
        }
    });
    phases.mark(if takeover.is_some() { "ready to take the interfaces" } else { "interfaces claimed" });
    if coordinator.is_some() {
        lanes_unchanged_in_cluster(&store, &owner, &wanted).await?;
    }
    // Each interface's lanes, a generation added where `ordering` changed: after the claim, and in
    // a takeover before it receives (what it stores goes to the new lanes, which only it reads; a
    // takeover that fails leaves them listed, for the next start to read).
    let mut layouts = lanes::start(&store, &wanted).await?;
    phases.mark("lanes decided");
    // The company's documentation fields: a broken docs-schema.yaml is for `ductus validate` to report,
    // not a reason to stop the engine. The snapshot is for SQL reports, so it never blocks startup either.
    let docs = project_files.text(DOCS_SCHEMA).map_or(Ok(Default::default()), |text| {
        ductus_core::docs::Schema::parse(text).with_context(|| format!("in {}", root.join(DOCS_SCHEMA).display()))
    });
    let docs = docs.unwrap_or_else(|e| {
        tracing::warn!(error = format!("{e:#}"), "ignoring the documentation fields: run `ductus validate`");
        Default::default()
    });
    let destinations: Vec<(String, String)> =
        configs.iter().flat_map(|c| c.destinations().map(|(name, _)| (c.name.clone(), name.to_string()))).collect();
    let all_ids = store.destination_ids(&destinations).await?;
    // Saved with the deployment (its history names it), beside the start.
    let snapshot: Vec<ductus_store::DocsRow> = ductus_core::docs::snapshot(&configs, &resources)
        .into_iter()
        .map(|(kind, name, docs)| ductus_store::DocsRow { kind, name, docs: docs.to_string() })
        .collect();
    // Every queued interface, for `settle_finished` beside the start.
    let to_settle = queued.clone();
    let charge = Charge { destinations, ids: all_ids.clone(), queued };
    // Each interface's retention, before anything is stored: intake needs the tier.
    let defaults = retention::Defaults {
        retention: settings.retention,
        quarantined: settings.quarantined,
        archive: Arc::new(settings.archive.clone()),
    };
    let configured: Vec<retention::Configured> =
        configs.iter().filter(|c| !c.responds()).map(|c| retention::Configured::of(c, &defaults)).collect();
    // What the audit log's hourly job needs: how long each interface keeps its messages.
    let retention_days: Vec<(String, i32)> = configured.iter().map(|c| (c.name.clone(), i32::from(c.days))).collect();
    let maintenance = maintenance::Maintenance::new(store.clone(), settings.database, settings.timezone);
    let mover = cold::Mover::new(store.clone(), &options.env, ended.clone());
    let retention = retention::Retention::new(store.clone(), configured, defaults, maintenance, mover, ended.clone())
        .await
        .context("reading retention")?;
    // Which interfaces have messages waiting, known once they're this engine's (`take_charge`).
    let waiting = Arc::new(worker::Waiting::new());
    // Each interface's code version id, saved once computed (below): workers record it with every
    // decision, and wait for it before saving their first.
    let (saving, decided) = deployment::Decided::channel();
    // Who started it and why: a takeover's is who asked the engine it takes over from.
    let who = match &takeover {
        Some(t) => deployment::Who::handover(&t.predecessor().await?.asked),
        None => deployment::Who::start(service),
    };
    if takeover.is_none() || joins_beside {
        let _ = waiting.set(take_charge(&store, &charge, &mut phases).await?);
    }
    let mut ids = all_ids.into_iter();
    let (stopped_tx, stopped_rx) = tokio::sync::mpsc::unbounded_channel();
    // Keep dedupe keys a little longer than the longest window that uses them.
    let dedupe_retention = configs.iter().filter_map(|c| c.dedupe.as_ref()).map(|d| d.window).max().unwrap_or_default()
        + Duration::from_secs(3600);

    // Plan threads: shared interfaces spread round-robin over the pool; each dedicated slot
    // gets a thread (and isolate) of its own.
    let pool_threads = options.pool_threads.max(1);
    let mut pool: Vec<Vec<worker::Job>> = (0..pool_threads).map(|_| Vec::new()).collect();
    let mut dedicated: Vec<(String, worker::Job)> = Vec::new();
    // Under a debugger: one thread per interface, all its workers on it.
    let mut debugged: std::collections::BTreeMap<String, Vec<worker::Job>> = Default::default();
    let mut interfaces = Vec::new();
    let mut http_endpoints = Vec::new();
    // One admission per HTTP port (its interfaces share one list: `check_endpoints`).
    let mut http_admissions: std::collections::HashMap<(String, u16), tls::Admission> = Default::default();
    let mut shared_count = 0;
    // Every queued interface's intake first: routes need their target's.
    let mut intakes = std::collections::HashMap::new();
    let mut parts = Vec::with_capacity(configs.len());
    let mut joining = coordinator.as_ref().map(|_| cluster::Builder::new());
    for config in configs {
        let config = Arc::new(config);
        let wake = Arc::new(Wake::new(config.slots(), config.destinations().count()));
        let destination_ids: Vec<_> = ids.by_ref().take(config.destinations().count()).collect();
        let gate = Arc::new(gate::Gate::default());
        let stats = Arc::new(stats::InterfaceStats::new(&config.name).traced(traces.clone()));
        let destination_stats: Vec<_> = config
            .destinations()
            .map(|(name, _)| Arc::new(stats::DestinationStats::new(name).traced(traces.clone())))
            .collect();
        // Respond mode has no queue: one lane, never read.
        let layout = layouts.remove(&config.name).unwrap_or_else(|| lanes::Layout::single(1, ""));
        let lanes = lanes::Lanes::new(layout, config.slots(), config.destinations().count());
        let lanes = Arc::new(match &joining {
            Some(cluster) if !config.responds() => cluster.lanes(lanes),
            _ => lanes,
        });
        if let Some(cluster) = joining.as_mut()
            && !config.responds()
        {
            cluster.add(&config.name, lanes.clone(), wake.clone());
        }
        // Its own, so a restart in place (new lanes) stops the old lanes' watch.
        let retiring = ended.child_token();
        lanes::retire_when_settled(store.clone(), config.name.clone(), lanes.clone(), retiring.clone());
        if !config.responds() {
            let targets = ingest::Targets { destinations: destination_ids.clone(), wake: wake.clone() };
            let scripts = match key_loads.remove(&config.name) {
                Some(loading) => loading.await.context("loading key functions")??,
                None => None,
            };
            let tier = retention.tier(&config.name);
            let settings = ingest::Settings::new(config.clone(), lanes.clone(), tier, targets, scripts)?;
            let intake = ingest::Intake::new(store.clone(), gate.clone(), stats.clone(), settings);
            intakes.insert(config.name.clone(), Arc::new(intake));
        }
        parts.push((config, wake, destination_ids, gate, stats, destination_stats, lanes, retiring));
    }
    // Last activity and pauses, before any worker starts (a paused destination sends nothing).
    let watched = parts
        .iter()
        .filter(|(config, ..)| !config.responds())
        .map(|(_, _, ids, _, stats, destinations, ..)| activity::Watched {
            stats: stats.clone(),
            destinations: ids.iter().copied().zip(destinations.iter().cloned()).collect(),
        })
        .collect();
    // The engine is stopping: workers finish what's in hand, save it and end (see `stop`).
    let stopping = tokio_util::sync::CancellationToken::new();
    // A start that fails from here on stops the worker threads it started (a stop cancels it too).
    let _stop_workers = stopping.clone().drop_guard();
    let activity = activity::Activity::start(store.clone(), watched, stopping.clone(), settings.timezone)
        .await
        .context("loading last activity")?;
    phases.mark("last activity loaded");
    // What every interface's jobs and outlets are built with, kept for a deploy in place.
    let shared = in_place::Shared {
        store: store.clone(),
        ownership: owner.ownership.clone(),
        waiting: waiting.clone(),
        certificates: certificates.clone(),
        resources: resources.clone(),
        intakes: std::sync::RwLock::new(intakes.clone()),
        stopped: stopped_tx.clone(),
        keys: keys.clone(),
    };
    let mut kept: std::collections::HashMap<String, in_place::Interface> = Default::default();
    for (config, wake, destination_ids, gate, stats, destination_stats, lanes, retiring) in parts {
        let health = Arc::new(health::Health::reporting(&config.name, stopped_tx.clone()));
        let outlets: Vec<worker::Outlet> = config
            .destinations()
            .zip(&destination_ids)
            .zip(&destination_stats)
            .map(|(((name, d), &id), destination_stats)| {
                let pause = activity.pause(id).context("a destination's pause switch")?;
                let kept = in_place::KeptDestination { id, stats: destination_stats.clone(), pause, limiter: None };
                shared.outlet(&config, name, d, kept)
            })
            .collect::<Result<_>>()?;
        // Respond-mode HTTP interfaces get requests over a channel instead of a queue.
        let mut requests = None;
        if let Source::Http { host, port, path, method, tls, allow, .. } = &config.source {
            let route = if config.responds() {
                let (calls, rx) = tokio::sync::mpsc::channel(1024);
                requests = Some(rx);
                http::Route::Respond { interface: config.name.clone(), calls }
            } else {
                http::Route::Queue(intakes[&config.name].clone())
            };
            http_endpoints.push(http::Endpoint {
                host: host.clone(),
                port: *port,
                method: method.clone(),
                path: path.clone(),
                route,
                listen: http::Listen { tls: tls.clone(), allow: allow.clone() },
                max_body: config.source.max_message().unwrap_or(http::DEFAULT_MAX_BODY),
                tls: server_tls(tls, HTTP1)?,
                admission: match http_admissions.get(&(host.clone(), *port)) {
                    Some(a) => a.clone(),
                    None => {
                        let protocol = if tls.is_some() { "HTTPS" } else { "HTTP" };
                        let a = admission(&format!("{protocol} {host}:{port}"), host, *port, allow.as_ref())?;
                        http_admissions.insert((host.clone(), *port), a.clone());
                        a
                    }
                },
                callers: crate::callers::Callers::new(&config)
                    .with_context(|| format!("interface `{}`", config.name))?,
            });
        }
        let parts = in_place::Interface {
            config: config.clone(),
            wake: wake.clone(),
            health: health.clone(),
            stats: stats.clone(),
            lanes: lanes.clone(),
            outlets,
            intake: intakes.get(&config.name).cloned(),
            decided: decided.clone(),
            threads: Vec::new(), // once they're spawned (below)
            removed: false,
            retiring,
            generation: 0,    // the start's
            code: Vec::new(), // once loaded (below)
        };
        for slot in 0..config.slots() {
            let job = parts.job(&shared, slot, requests.take(), &shared.waiting);
            if inspected.as_ref().is_some_and(|i| i.interfaces.contains(&config.name)) {
                debugged.entry(config.name.clone()).or_default().push(job);
                continue;
            }
            match config.isolation {
                Isolation::Shared => {
                    pool[shared_count % pool_threads].push(job);
                    shared_count += 1;
                }
                // A process interface's thread talks to its process (`child.rs`).
                Isolation::Dedicated | Isolation::Process => dedicated.push((format!("{}-w{slot}", config.name), job)),
            }
        }
        kept.insert(config.name.clone(), parts);
        interfaces.push((config, wake, destination_ids, health, gate, stats, destination_stats, lanes));
    }

    let fetch_allow = settings.fetch_destinations()?;
    let services = services::SharedServices::new(env, &resources, &certificates)?;
    let services =
        Arc::new(services.fetch_allow(fetch_allow).lookups_of(&settings.lookups).with_consoles(consoles.clone()));
    activity.watch_heaps(services.isolates());
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let mut jobs = 0;
    let mut threads = Vec::new();
    // Each interface's threads and its slots on each, to ask them for changes while the engine
    // runs (a deploy in place).
    let mut commands_for = |thread_jobs: &[worker::Job]| {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        for job in thread_jobs {
            let threads = &mut kept.get_mut(&job.config.name).expect("every job's interface is kept").threads;
            match threads.last_mut() {
                Some(placed) if placed.commands.same_channel(&tx) => placed.slots.push(job.slot),
                _ => threads.push(in_place::Placed { commands: tx.clone(), slots: vec![job.slot] }),
            }
        }
        (tx, rx)
    };
    // Threads past their budget of superseded code ask here to be renewed (`in_place::renew_beside`).
    let (renew, renewals) = tokio::sync::mpsc::unbounded_channel();
    let budget = |commands: &tokio::sync::mpsc::UnboundedSender<worker::Command>| {
        Some(worker::Budget { bytes: superseded_bytes, renew: renew.clone(), me: commands.downgrade() })
    };
    // The pool's threads, for an interface a deploy adds (only those the start needs are made).
    let mut pool_threads_made = Vec::new();
    for (i, thread_jobs) in pool.into_iter().enumerate().filter(|(_, j)| !j.is_empty()) {
        jobs += thread_jobs.len();
        let engine = services::EngineServices::new(services.clone(), Default::default());
        let name = format!("pool-{i}");
        let ready = ready_tx.clone();
        let stop = stopping.clone();
        let (commands, receiver) = commands_for(&thread_jobs);
        let budget = budget(&commands);
        pool_threads_made.push(in_place::PoolThread { commands, slots: thread_jobs.len() });
        let thread = worker::spawn_thread(
            name,
            thread_jobs,
            store.clone(),
            engine,
            heap_mb,
            ready,
            stop,
            None,
            receiver,
            budget,
        );
        threads.push(thread?);
    }
    // A dedicated interface's own pools are shared by all its worker threads.
    let mut own_pools = std::collections::HashMap::new();
    for (name, job) in dedicated {
        jobs += 1;
        let own =
            own_pools.entry(job.config.name.clone()).or_insert_with(|| services.dedicated_pools(&job.config)).clone();
        let engine = services::EngineServices::new(services.clone(), own);
        let ready = ready_tx.clone();
        let stop = stopping.clone();
        let jobs = vec![job];
        let (commands, receiver) = commands_for(&jobs);
        let budget = budget(&commands);
        threads.push(worker::spawn_thread(
            name,
            jobs,
            store.clone(),
            engine,
            heap_mb,
            ready,
            stop,
            None,
            receiver,
            budget,
        )?);
    }
    let inspector = inspected.map(|i| i.inspector);
    let (debugged_jobs, debugged_interfaces) = (debugged.values().map(Vec::len).sum::<usize>(), debugged.len());
    for (name, interface_jobs) in debugged {
        jobs += interface_jobs.len();
        let config = &interface_jobs[0].config;
        let own = match config.isolation {
            Isolation::Dedicated => services.dedicated_pools(config),
            Isolation::Shared | Isolation::Process => Default::default(),
        };
        let engine = services::EngineServices::new(services.clone(), own);
        let (ready, stop) = (ready_tx.clone(), stopping.clone());
        let thread = format!("{name}-debug");
        let (_, commands) = commands_for(&interface_jobs);
        threads.push(worker::spawn_thread(
            thread,
            interface_jobs,
            store.clone(),
            engine,
            heap_mb,
            ready,
            stop,
            inspector.clone(),
            commands,
            None, // debugged: never renewed under the debugger
        )?);
    }
    drop(ready_tx);
    // Fail fast if any interface's code doesn't load, before accepting any messages. Waited for
    // off the async threads: another engine in this process (a handover's) runs on them meanwhile.
    let answers = tokio::task::spawn_blocking(move || ready_rx.iter().take(jobs).collect::<Vec<_>>())
        .await
        .context("waiting for the interface workers to load their code")?;
    let mut failed = Vec::new();
    let mut reported = 0;
    // The files each interface's code loaded: its code version's (`code`).
    let mut loaded = std::collections::HashMap::new();
    for (name, result) in answers {
        reported += 1;
        match result {
            Ok(files) => {
                if let Some(parts) = kept.get_mut(&name) {
                    parts.code = in_place::fingerprint(&files);
                }
                loaded.entry(name).or_insert(files);
            }
            Err(e) => failed.push(format!("interface `{name}`: {e:#}")),
        }
    }
    // A thread that died before loading its interfaces (a panic, logged above) reports nothing:
    // the channel closes with fewer answers than jobs.
    if reported < jobs {
        failed.push(format!(
            "{} of {jobs} interface workers didn't start (their threads stopped; see the errors above)",
            jobs - reported
        ));
    }
    if !failed.is_empty() {
        failed.dedup();
        bail!("{}", failed.join("\n"));
    }
    phases.mark("interface code loaded, workers running");
    // What each interface runs (every delivery records it): computed, saved (the workers wait for
    // the ids before saving a decision, not before deciding) and checked (folder mode: whether a
    // change undoes someone else's) beside the start, never in its way; recorded as a deployment
    // once the interfaces are this engine's (below, also beside the start). Nothing the start does
    // waits for them, except a takeover's `ready`, for the check's warnings (at most 2 s).
    let (computed, code) = tokio::sync::watch::channel(None::<Option<Arc<Vec<code::Version>>>>);
    let (warning, warned) = deployment::warnings_channel();
    {
        let (root, configs) = (root.to_path_buf(), interfaces.iter().map(|(c, ..)| c.clone()).collect::<Vec<_>>());
        let (store, who) = (store.clone(), who.clone());
        let source = match &running_release {
            Some(r) => r.source(),
            None => deploy::Source::Folder(root.clone()),
        };
        tokio::spawn(async move {
            let started = std::time::Instant::now();
            let reading = root.clone();
            let versions = match tokio::task::spawn_blocking(move || deployment::versions(&reading, &configs, &loaded))
                .await
            {
                Ok(Ok(code)) => Some(Arc::new(code)),
                Ok(Err(e)) => {
                    tracing::error!(error = %format!("{e:#}"), "couldn't compute the interfaces' code versions: this start's deployment isn't recorded");
                    None
                }
                Err(e) => {
                    tracing::error!(error = %e, "computing the code versions failed: this start's deployment isn't recorded");
                    None
                }
            };
            tracing::debug!(took = ?started.elapsed(), "code versions computed beside the start");
            computed.send_replace(Some(versions.clone()));
            match &versions {
                Some(v) => drop(tokio::spawn(deployment::check(store.clone(), source, v.clone(), who, warning))),
                None => drop(warning.send_replace(Some(Default::default()))), // nothing to warn about
            }
            deployment::save(store, versions, saving).await;
        });
    }
    if let Some(resolving) = resolving {
        resolving.await.context("looking up the host names in `allow:` lists")?;
        phases.mark("allow: host names looked up");
    }
    names.start(stopping.clone());

    // Sockets systemd kept for addresses no longer configured would hold their ports.
    // A cluster member that only delivers (1.2.5) listens for nothing: it lets them all go.
    let listening = match takes_input {
        true => ductus_core::ports::listeners(interfaces.iter().map(|(c, ..)| c.as_ref())),
        false => Vec::new(),
    };
    systemd::keep_only(
        listening
            .iter()
            .map(|l| (l.host.as_str(), l.port))
            .chain(api_address.iter().map(|(h, p)| (h.as_str(), *p)))
            .chain(link_address.iter().map(|(h, p)| (h.as_str(), *p))),
    );
    // HTTP sources stop with the workers, or first in a handover (`receiving`); the others with
    // the engine's run. Each also alone, when a deploy in place removes its interface.
    let receiving = stopping.child_token();
    let sources = sources::Sources::new(
        names.clone(),
        certificates.clone(),
        resources.sftp.clone(),
        owner.ownership.clone(),
        settings.timezone,
        ended.clone(),
        receiving.clone(),
    );
    // A cluster member that only delivers (1.2.5) starts none of them: no listener, file pickup or
    // schedule (it never leads its interfaces' inputs: the coordinator gives those to members that
    // take input).
    if takes_input {
        for (config, ..) in &interfaces {
            sources.start(config, intakes.get(&config.name).cloned()).await?;
        }
        sources.serve(http_endpoints).await?;
    } else {
        tracing::info!(
            "this member only delivers (`--role deliver`): it listens for nothing, and reads the lanes leased to it"
        );
    }
    // The Ductus link's listener: one for every `source: link` interface (`link.rs`), stopping
    // with the other non-HTTP listeners.
    if takes_input && let (Some(link), Some((host, port))) = (&settings.link, &link_address) {
        let tls = certificates.server(&link.tls, &[ductus_link::ALPN]).context("link.tls")?;
        let admission = sources.admission("the Ductus link", host, *port, link.allow.as_ref())?;
        let receiver =
            link::Receiver { inbound: sources.links(), store: store.clone(), engine: link.tls.certificate.clone() };
        link::listen(link, tls, admission, receiver, ended.clone()).await?;
    }
    let certificate_changes = certificates.watch(stopping.clone());
    phases.mark("listening");
    let running: Vec<control::Running> = interfaces
        .iter()
        .map(|(config, _, ids, health, gate, stats, destination_stats, lanes)| control::Running {
            config: config.clone(),
            health: health.clone(),
            gate: gate.clone(),
            stats: stats.clone(),
            destinations: config
                .destinations()
                .zip(ids)
                .zip(destination_stats)
                .map(|(((name, _), &id), stats)| control::RunningDestination {
                    name: name.to_string(),
                    id,
                    stats: stats.clone(),
                })
                .collect(),
            intake: intakes.get(&config.name).cloned(),
            lanes: lanes.clone(),
        })
        .collect();
    let uses = ductus_core::assets::engine_uses(
        &settings,
        alerts.as_ref().map(|a| &a.settings),
        otlp.as_ref().map(|o| &o.settings),
    );
    let engine = control::Engine::new(control::Parts {
        environment: options.env.clone(),
        root: root.to_path_buf(),
        database_url: database_url.to_string(),
        store: store.clone(),
        resources: resources.clone(),
        docs,
        interfaces: running,
        kept: in_place::Kept::new(
            shared,
            kept.into_values(),
            in_place::Threads {
                pool: std::sync::Mutex::new(pool_threads_made),
                spawn: Some(in_place::Spawn {
                    services: services.clone(),
                    heap_mb,
                    pool_threads,
                    stop: stopping.clone(),
                    superseded_bytes,
                    renew,
                }),
                handles: std::sync::Mutex::new(threads),
                renewals: std::sync::Mutex::new(Some(renewals)),
            },
        ),
        retention,
        calls: services.calls(),
        lookups: services.lookups(),
        isolates: services.isolates(),
        consoles,
        activity,
        zone: settings.timezone,
        auth: settings.auth.clone(),
        audit: settings.audit,
        instance: instance.clone(),
        alerts,
        doctor: settings.doctor,
        otlp,
        directory,
        teams: settings.owners.clone(),
        ownership: owner.ownership.clone(),
        owner: owner.clone(),
        tls: certificates.clone(),
        api: api_address.clone().map(|(host, port)| control::ApiListener {
            host,
            port,
            tls: settings.api.tls.clone(),
            allow: settings.api.allow.clone(),
        }),
        host: audit::host_name(),
        releases: releases.clone(),
        ended: ended.clone(),
        sources,
        project_files,
        started_with: settings_at_start,
        uses,
    });
    // The audit log: this start (and how the last run on this host ended), interfaces the runaway
    // guard stops, and the hourly trimming. A log that can't be written is not a reason to refuse
    // to start (the engine may be all that is left to move messages), but it is an error. Then
    // alerts, the engine's own certificate checks and the directory's refresh. All once the
    // interfaces are this engine's: a takeover's only after it took over (two engines judging
    // one interface's alerts would tell twice). Beside the start, not in its way (since 0.7.4.2:
    // its `engine.start` row lands just after `started`); a takeover's `engine.handover` row after
    // `engine.start`, as before.
    let mut background = Some(move |engine: Arc<control::Engine>, handed: Option<handover::HandedOver>| {
        tokio::spawn(async move {
            let started = std::time::Instant::now();
            audit::start(&engine, stopped_rx, retention_days).await;
            if let Some(handed) = &handed {
                audit::handed_over(&engine, handed).await;
            }
            alerts::start(&engine).await;
            maintenance::watch_behind(&engine);
            certificates::start(&engine, certificate_changes).await;
            otlp::start(&engine);
            queue_check::start(&engine);
            ldap::start(&engine);
            in_place::renew_beside(&engine);
            tracing::debug!(took = ?started.elapsed(), "audit log and alerts started beside the start");
        });
    });
    // Recorded beside the start, not in its way (tens of milliseconds at a thousand interfaces, the
    // first time far more): a task that ends once it's written. The API shows it from then on.
    // Held from now until the start's deployment is recorded (or found it couldn't be): a deploy in
    // place, possible once the API serves, records after it.
    let mut recording = Some(engine.recording.clone().try_lock_owned().expect("a new engine has recorded nothing"));
    let record = |engine: &Arc<control::Engine>, recording: tokio::sync::OwnedMutexGuard<()>| {
        let engine = engine.clone();
        let docs = snapshot.clone();
        let (mut code, decided, warned, root, who) =
            (code.clone(), decided.clone(), warned.clone(), root.to_path_buf(), who.clone());
        let release = running_release.clone();
        tokio::spawn(async move {
            let _recording = recording;
            // Once they're computed (beside the start).
            let versions = code.wait_for(Option::is_some).await.ok().and_then(|v| v.clone().flatten());
            let Some(versions) = versions else {
                // No versions, no deployment: the documentation is saved all the same.
                deployment::docs_alone(&engine.store, &docs).await;
                return;
            };
            let recording = deployment::Recording { versions, decided, warned, root, docs, release };
            let host = audit::host_name();
            let recorded = deployment::record(&engine, &host, &who, recording).await;
            if let Some(d) = recorded {
                engine.now_runs(d);
            }
        });
    };
    if takeover.is_none()
        && let Some(start) = background.take()
    {
        start(engine.clone(), None);
        settle_in(engine.retention.clone(), &ended);
        if let Some(recording) = recording.take() {
            record(&engine, recording);
        }
    }
    let mut api_server = None;
    if let Some((host, port)) = &api_address {
        let admission = admission("the REST API", host, *port, settings.api.allow.as_ref())?;
        api_server =
            Some(api::serve(engine.clone(), host, *port, server_tls(&settings.api.tls, HTTP1)?, admission).await?);
    }
    phases.mark("API listening");
    let status = match interfaces.len() {
        1 => "running 1 interface".to_string(),
        n => format!("running {n} interfaces"),
    };
    // A takeover: ready, receiving beside the engine it takes over from. Once that one stopped and
    // let go, take the interfaces as a start does, and send.
    if let Some(t) = &takeover {
        // What the changes replace, told to whoever asked for the handover: read while the old
        // engine still sends (milliseconds); not waited for past a moment.
        let warnings = tokio::time::timeout(Duration::from_secs(2), deployment::warnings(&warned)).await;
        let told: Vec<String> = warnings
            .map(|w| w.iter().map(|(interface, warning)| format!("⚠ {interface}: {warning}")).collect())
            .unwrap_or_default();
        t.ready(phases.total(), told, &instance).await?;
        tracing::info!("ready: receiving beside the engine being taken over, which stops now");
        let stop_took = t.released().await;
        let released = std::time::Instant::now();
        systemd::promote();
        phases.mark("the old engine let go");
        if !joins_beside {
            owner.claim_now(&store).await?;
            phases.mark("interfaces claimed");
            let _ = waiting.set(take_charge(&store, &charge, &mut phases).await?);
        }
        engine.activity.refresh_pauses(&store).await.context("reading the pauses")?;
        owner.hold();
        let sending_paused = stop_took.unwrap_or_default() + released.elapsed();
        phases.mark("sending");
        settle_in(engine.retention.clone(), &ended);
        let handed = handover::HandedOver {
            from: t.predecessor().await?,
            at: chrono::Utc::now(),
            sending_paused,
            in_process: t.in_process(),
        };
        tracing::info!(
            from_pid = handed.from.pid,
            from_version = %handed.from.version,
            sending_paused = ?sending_paused,
            "took over: receiving never stopped"
        );
        if let Some(start) = background.take() {
            start(engine.clone(), Some(handed.clone()));
        }
        if let Some(recording) = recording.take() {
            record(&engine, recording);
        }
        let _ = engine.handed_over.set(handed);
        t.running(sending_paused).await;
        if t.in_process() {
            give_back_freed_memory();
        }
    }
    // Messages left pending with nothing pending for them (after a crash, or reconcile's
    // changes): workers don't wait for their overall status, so it's set after the start, for
    // every queued interface (`with_waiting` finds only those with a delivery pending). Once
    // stored deliveries are reconciled (`waiting` is set then).
    let settling = store.clone();
    let reconciled = waiting.get().is_some();
    tokio::spawn(async move {
        if !reconciled || to_settle.is_empty() {
            return;
        }
        match settling.settle_finished(&to_settle).await {
            Ok(0) => {}
            Ok(n) => tracing::info!(messages = n, "set the overall status of messages whose deliveries were all done"),
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "could not settle finished messages (the next start tries again)")
            }
        }
    });
    // One line for the whole start (demos wait for `started interfaces=`, so it comes first).
    let count = |kind: fn(&Source) -> bool| interfaces.iter().filter(|(c, ..)| kind(&c.source)).count();
    tracing::info!(
        interfaces = interfaces.len(),
        mllp = count(|s| matches!(s, Source::Mllp { .. })),
        http = count(|s| matches!(s, Source::Http { .. })),
        files = count(|s| matches!(s, Source::File(_) | Source::Sftp(_))),
        schedules = count(|s| matches!(s, Source::Schedule(_))),
        internal = count(|s| matches!(s, Source::Internal)),
        shared = shared_count,
        pool_threads,
        dedicated_threads = jobs - shared_count - debugged_jobs,
        debugged = debugged_interfaces,
        console = %console,
        took = ?phases.total(),
        "{}",
        events::STARTED
    );
    systemd::ready(&status);
    engine.ready.store(true, std::sync::atomic::Ordering::SeqCst);
    if let Some(started) = options.on_started.take() {
        started();
    }

    let maintenance = store.clone();
    tokio::spawn(ended.clone().run_until_cancelled_owned(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(3600)).await;
            if let Err(e) = maintenance.ensure_partitions(3).await {
                // Usually a long query holding the tables (it gives up rather than queue ACKs
                // behind it). Partitions exist days ahead, so the next hour's try is in time.
                tracing::warn!(error = %format!("{e:#}"), "partition maintenance didn't run; trying again in an hour");
            }
            if let Err(e) = maintenance.purge_dedupe_keys(dedupe_retention).await {
                tracing::error!(error = %e, "dedupe key cleanup failed");
            }
        }
    }));

    let requested = async {
        match &options.stop_request {
            Some(request) => request.cancelled().await,
            None => std::future::pending().await,
        }
    };
    // Unpacked releases no longer needed, beside the start.
    if running_release.is_some() {
        engine.tidy_releases();
    }
    owner.watch(store.clone(), stopping.clone());
    // Its part of the cluster, and the coordinator's when it's this member that decides.
    if let (Some(joining), Some((cluster, coordinator))) = (joining, coordinator) {
        engine.activity.join_cluster(ductus_store::cluster_channel(&cluster));
        let pauses = Arc::new(tokio::sync::Notify::new());
        let member = joining.build(cluster::Engine {
            store: store.clone(),
            instance: instance.clone(),
            cluster,
            environment: options.env.clone(),
            ownership: owner.ownership.clone(),
            ended: ended.clone(),
            pauses: pauses.clone(),
        });
        // Pauses another member changed (`P`, 1.2.8): read again, one at a time.
        let (changed, woken) = (engine.clone(), member.clone());
        tokio::spawn(ended.clone().run_until_cancelled_owned(async move {
            loop {
                pauses.notified().await;
                changed.pauses_changed_elsewhere().await;
                woken.wake_everyone();
            }
        }));
        tokio::spawn(member.clone().run());
        tokio::spawn(coordinator.coordinate(member));
    }
    let mut control = match options.control || !options.reloads_in_place {
        true => handover::Control::listen(options.control, options.rebuild.clone(), options.stop_request.clone()),
        false => handover::Control::in_place_only(debugged_names),
    };
    // A deploy (`POST /deployments`) asks for its handover here, as `ductus handover` does.
    if let Some(asker) = control.asker() {
        let _ = engine.asker.set(asker);
    }
    // Deployments scheduled for a time (`ductus deploy --at`): their timer, beside the start.
    if engine.asker.get().is_some() {
        scheduled_deploys::spawn(engine.clone(), stopping.clone());
    }
    let mut successor = None;
    let why = tokio::select! {
        signal = stop_signal() => signal,
        _ = engine.shutdown.cancelled() => "drained and asked to stop",
        _ = requested => "asked by the service manager",
        _ = owner.taken_over() => "another engine took over its interfaces",
        next = control.next(&engine) => {
            successor = Some(next);
            "handed over to a new engine"
        }
    };
    let limit = options.stop_timeout;
    tracing::info!(why, limit = ?limit, "stopping: taking no new messages, finishing the ones in hand");
    if successor.is_some() {
        // The new engine listens on the same sockets: they stay open, and systemd isn't told the
        // service stops. HTTP sources first, gates still open: a request in flight is answered
        // here, the next one there (not a 503 from a closed gate).
        systemd::handing_over();
        receiving.cancel();
        let until = tokio::time::Instant::now() + Duration::from_secs(5);
        for server in engine.sources.take_servers() {
            let _ = tokio::time::timeout_at(until, server).await;
        }
    } else {
        // Before the gates close: listeners closing now stay in systemd's store for the next start.
        systemd::stopping();
    }
    let started = std::time::Instant::now();
    // A call paused at a breakpoint would hold its thread until someone pressed "continue".
    if let Some(inspector) = &inspector {
        inspector.close();
    }
    let stop = stop(&engine, &stopping);
    let mut forced = false;
    tokio::select! {
        finished = tokio::time::timeout(limit, stop) => match finished {
            Ok(()) => tracing::info!(took = ?started.elapsed(), "{}", events::STOPPED),
            Err(_) => {
                forced = true;
                tracing::warn!(
                    "{} {limit:?}; stopping anyway: the messages in hand stay pending and are processed again at the next start (a destination may get one again)",
                    events::STOP_TIMED_OUT
                )
            }
        },
        signal = stop_signal() => {
            forced = true;
            tracing::warn!(signal, "{}", events::STOP_CUT_SHORT)
        }
    }
    let stop_took = started.elapsed();
    match successor.as_ref().and_then(|s| s.instance()) {
        Some(to) => owner.pass(&store, to).await,
        None => owner.release(&store).await,
    }
    // Before the new engine takes over: its start reads how this run ended.
    let why = match &successor {
        Some(s) if s.in_process() => format!("handed over to a new engine in this process (ductus {})", s.version()),
        Some(s) => format!("handed over to pid {} (ductus {})", s.pid(), s.version()),
        None => why.to_string(),
    };
    audit::stopped(&engine, &why, forced).await;
    let mut next = None;
    if let Some(successor) = successor {
        next = successor.released(stop_took).await;
    }
    // Answer the API requests in flight (a drain's own, say; a deploy's, which waits for the new
    // engine's record after the handover). Live updates ended with `shutdown`; the limit is for a
    // caller that doesn't read its answer: past it the server ends with the engine (`ended`).
    if let Some(server) = api_server
        && tokio::time::timeout(API_ANSWERS_WITHIN, server).await.is_err()
    {
        tracing::warn!(limit = ?API_ANSWERS_WITHIN, "stopping with REST API requests still unanswered");
    }
    match (owner.taken_why(), next) {
        // A standby pair's engine goes back to waiting: the other one runs the interfaces now.
        (Some(why), _) if standby => Err(ownership::NotYet { why, owners: Vec::new() }.into()),
        (Some(why), _) => Err(ownership::Refused(why).into()),
        (None, Some(next)) => Ok(Ended::HandedOver(next)),
        (None, None) => Ok(Ended::Stopped),
    }
}

/// Whether this engine may join its cluster (`options.cluster`): the build has a coordinator,
/// which allows it here, and the start isn't a standby's or a takeover's (a cluster's members take
/// over from each other already; one is stopped and started again, not handed over). Returns the
/// coordinator. (Not given the options: they aren't `Sync`, and the start's future must be `Send`.)
async fn cluster_allowed(
    store: &Store,
    standby: bool,
    takeover: bool,
    environment: &str,
) -> Result<Arc<dyn extensions::Coordinator>> {
    if standby {
        return Err(ownership::Refused(
            "a member of a cluster can't be a standby too: the cluster's other members read its lanes when it ends; \
             start it without --standby"
                .into(),
        )
        .into());
    }
    let _ = takeover; // a member is handed over (1.2.6): the new engine joins the cluster beside it
    let Some(coordinator) = extensions::get().coordinator.clone() else {
        return Err(ownership::Refused(cluster::NOT_IN_THIS_BUILD.into()).into());
    };
    coordinator.allowed(store, environment).await?;
    Ok(coordinator)
}

/// A cluster member's start with other members running (1.2.3): its interfaces' lanes must be
/// theirs. A change of `ordering` would add lanes the others' workers don't know; it's refused,
/// saying to stop the cluster's members and start them with the new project (rolling a change
/// through a running cluster comes with 1.2.6).
async fn lanes_unchanged_in_cluster(store: &Store, owner: &ownership::Owner, wanted: &[lanes::Wanted]) -> Result<()> {
    let decided = lanes::read(store, wanted).await?;
    if decided.changes.is_empty() {
        return Ok(());
    }
    let others: Vec<String> = store
        .other_engines(owner.instance())
        .await?
        .into_iter()
        .filter(|e| e.cluster.as_deref() == owner.cluster())
        .map(|e| e.instance)
        .collect();
    if others.is_empty() {
        return Ok(());
    }
    let changed: Vec<&str> = decided.changes.iter().map(|c| c.interface.as_str()).collect();
    let why = format!(
        "the `ordering` of {} differs from what the cluster's running members ({}) read: stop them all and start them \
         with this project (a member can't read lanes the others don't know)",
        changed.join(", "),
        others.join(", ")
    );
    Err(owner.refused(store, why).await)
}

/// How long a stopping engine waits for the REST API's requests in flight before it ends. The
/// longest is a deploy by the handover: once the new engine runs, its answer waits for the new
/// engine's record of the deployment (`RECORDED_WITHIN`) and writes the audit log. Was 5 s, under
/// that wait: on a busy database the old engine ended first and the deploy's caller got a closed
/// connection, not its answer (2026-12-04).
const API_ANSWERS_WITHIN: Duration = api::RECORDED_WITHIN.saturating_add(Duration::from_secs(15));

/// How long each step of a start took, logged at debug level as it goes (`RUST_LOG=ductus_runtime=debug`),
/// so a slow start says where its time went.
struct Phases {
    started: std::time::Instant,
    last: std::time::Instant,
}

impl Phases {
    fn new() -> Self {
        let now = std::time::Instant::now();
        Self { started: now, last: now }
    }

    fn mark(&mut self, phase: &'static str) {
        let now = std::time::Instant::now();
        tracing::debug!(took = ?(now - self.last), "start: {phase}");
        self.last = now;
    }

    fn total(&self) -> Duration {
        self.started.elapsed()
    }
}

/// How long a stop may take by default: a transform or send under way finishes first, and
/// both have their own limits (a transform's `timeout`, 5 s by default).
pub const STOP_TIMEOUT: Duration = Duration::from_secs(30);

/// How the connection to the engine's database is protected, as its server reports it: `TLS
/// 1.3, verified (sslmode=verify-full)`. A database on another machine whose certificate isn't
/// checked is a warning (libpq's default `prefer` believes whoever answers at its address).
pub async fn database_security(store: &Store, database_url: &str) -> Result<ductus_core::pgtls::Security> {
    use ductus_core::pgtls::{Security, Setting, UrlTls};
    let url = UrlTls::read(database_url);
    let mode = url.as_ref().map(|u| u.mode).unwrap_or_default();
    let host = url.map(|u| u.host).unwrap_or_default();
    let version = store.tls_version().await.context("reading pg_stat_ssl")?;
    Ok(Security::new(mode, version.as_deref(), &host, Setting::Url))
}

async fn log_database_security(store: &Store, database_url: &str) {
    match database_security(store, database_url).await {
        Ok(s) if s.warns() => tracing::warn!(
            database = %s,
            "the engine's database connection isn't verified: whoever answers at its address is believed; add sslmode=verify-full to DUCTUS_DATABASE_URL (sslrootcert=/path/ca.pem for a private CA)"
        ),
        Ok(s) => tracing::info!(database = %s, "the engine's database"),
        Err(e) => tracing::debug!(error = %format!("{e:#}"), "couldn't read how the database connection is protected"),
    }
}

/// What `take_charge` works on.
struct Charge {
    /// Every destination as `(interface, destination)`, with its id.
    destinations: Vec<(String, String)>,
    ids: Vec<ductus_store::DestinationId>,
    /// The queued interfaces.
    queued: Vec<String>,
}

/// What a start changes for its interfaces once they're its own (a takeover's: once the engine
/// it takes over from let go), before any worker sends: stored deliveries matched to the
/// destinations configured now. Returns the interfaces with messages waiting.
async fn take_charge(store: &Store, charge: &Charge, phases: &mut Phases) -> Result<std::collections::HashSet<String>> {
    // Stored deliveries must match the destinations configured now.
    // Interfaces with nothing waiting have nothing to reconcile, and their workers nothing to read
    // yet (they wait for the first message's wake-up, or the idle poll).
    let waiting = store.with_waiting(&charge.queued).await?;
    let (busy, busy_ids): (Vec<(String, String)>, Vec<_>) = charge
        .destinations
        .iter()
        .cloned()
        .zip(charge.ids.iter().copied())
        .filter(|((i, _), _)| waiting.contains(i))
        .unzip();
    let changes = if busy.is_empty() {
        ductus_store::Reconciled::default()
    } else {
        store.reconcile(&busy, &busy_ids).await.context("matching stored deliveries to the destinations")?
    };
    for (interface, count) in &changes.added {
        tracing::info!(%interface, count, "queued messages in flight for destinations they had no delivery for (a destination added)");
    }
    for (interface, destination, count) in &changes.removed {
        tracing::warn!(%interface, %destination, count, "destination is no longer in interface.yaml: its pending deliveries were marked filtered");
    }
    phases.mark("deliveries reconciled");
    Ok(waiting.into_iter().collect())
}

/// The rest of what a start changes for its interfaces, which nothing waits for: the configured
/// retention applied, beside the start (since 0.7.4.2's follow-up; a takeover always sent first).
/// Until then new messages go to the tier stored, as the engine before stored them; a change runs
/// beside sending anyway. A database that refuses is no reason to stop an engine that's moving
/// messages: it says so and tries again a minute later (not sooner: a change that just began is
/// recorded in the audit log only within its first minute, so a retry never records it twice),
/// and the retention tasks (changes, drops) start once it's applied. The documentation snapshot
/// is saved with the deployment, beside the start too.
fn settle_in(retention: Arc<retention::Retention>, ended: &tokio_util::sync::CancellationToken) {
    tokio::spawn(ended.clone().run_until_cancelled_owned(async move {
        let started = std::time::Instant::now();
        loop {
            match retention.apply().await {
                Ok(()) => break,
                Err(e) => {
                    tracing::error!(error = %format!("{e:#}"), "couldn't apply the interfaces' retention (new messages keep their stored tier, nothing expired is dropped meanwhile): trying again in a minute");
                    tokio::time::sleep(Duration::from_secs(60)).await;
                }
            }
        }
        tracing::debug!(took = ?started.elapsed(), "retention applied beside the start");
    }));
}

/// Stop in order, so nothing is left half done: close every interface's gate (listeners close,
/// queued HTTP answers 503, file pickup and schedules wait) and wait for messages being stored,
/// so each gets its ACK; then the workers finish the message in hand and save their statuses;
/// then last activity is saved (the API answers what's in flight after: `run_engine`). What's
/// still pending stays in the queue for the next start, as in a drain.
async fn stop(engine: &control::Engine, stopping: &tokio_util::sync::CancellationToken) {
    // Not ready from here (`GET /ready`): a load balancer or Kubernetes sends nothing more here.
    engine.ready.store(false, std::sync::atomic::Ordering::SeqCst);
    for i in engine.interfaces().iter() {
        i.gate.set_open(false);
    }
    while engine.interfaces().iter().any(|i| i.gate.in_flight() > 0) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    stopping.cancel();
    engine.shutdown.cancel(); // the API takes no new requests
    // The HTTP servers stopped with `stopping` (their `receiving` is its child) and answer what's
    // in flight; once one ends it's dropped here, and with it the channel its respond-mode
    // interfaces' responders read, which ends them. Kept (as until 0.8.1.2), they held every
    // responder, its thread and so the stop, until the stop's time limit.
    let until = tokio::time::Instant::now() + Duration::from_secs(5);
    for mut server in engine.sources.take_servers() {
        if tokio::time::timeout_at(until, &mut server).await.is_err() {
            server.abort(); // a request its code never answers: the responders end all the same
        }
    }
    // Every worker thread, the start's and those deploys added since.
    let threads = engine.kept.take_threads();
    let _ = tokio::task::spawn_blocking(move || {
        for thread in threads {
            let _ = thread.join();
        }
    })
    .await;
    engine.activity.saved().await;
}

/// The operating system asking the engine to stop: Ctrl-C, or SIGTERM on Unix (systemd,
/// Docker and Kubernetes stop services with it). Its name, for the log.
pub async fn stop_signal() -> &'static str {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        match signal(SignalKind::terminate()) {
            Ok(mut terminate) => tokio::select! {
                _ = tokio::signal::ctrl_c() => "Ctrl-C",
                _ = terminate.recv() => "SIGTERM",
            },
            Err(e) => {
                tracing::warn!(error = %e, "can't listen for SIGTERM: only Ctrl-C stops the engine cleanly");
                let _ = tokio::signal::ctrl_c().await;
                "Ctrl-C"
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        "Ctrl-C"
    }
}

/// Wake-up signals, one per (slot, destination). Ingest wakes every destination's worker in the
/// slot that owns a new message's lane; `notify_one` keeps a permit while a worker is busy, so
/// a wake-up is never lost.
pub(crate) struct Wake {
    destinations: usize,
    notify: Box<[Notify]>,
    /// A cluster member's (1.2.3): a lane another member reads is woken there (`cluster`).
    elsewhere: std::sync::OnceLock<cluster::Elsewhere>,
}

impl Wake {
    pub(crate) fn new(slots: u32, destinations: usize) -> Self {
        let destinations = destinations.max(1); // respond mode has none, and no queue
        Self {
            destinations,
            notify: (0..slots as usize * destinations).map(|_| Notify::new()).collect(),
            elsewhere: std::sync::OnceLock::new(),
        }
    }

    /// Wake lanes this engine doesn't read on the cluster's member that does (`cluster`).
    pub(crate) fn send_elsewhere(&self, elsewhere: cluster::Elsewhere) {
        let _ = self.elsewhere.set(elsewhere);
    }

    pub(crate) fn slots(&self) -> usize {
        self.notify.len() / self.destinations
    }

    /// Wake the owners of a lane (same assignment as `lanes::Layout::lanes_of_slot`): this
    /// engine's workers, or in a cluster the member that reads it.
    pub(crate) fn lane(&self, partition: i32) {
        if let Some(elsewhere) = self.elsewhere.get()
            && elsewhere.wake(partition)
        {
            return;
        }
        self.local_lane(partition);
    }

    /// Wake this engine's workers of a lane.
    pub(crate) fn local_lane(&self, partition: i32) {
        let slot = partition as usize % self.slots();
        self.notify[slot * self.destinations..][..self.destinations].iter().for_each(Notify::notify_one);
    }

    pub(crate) fn get(&self, slot: usize, destination: usize) -> &Notify {
        &self.notify[slot * self.destinations + destination]
    }

    /// Wake one destination's workers in every slot (the queue check: `queue_check.rs`).
    pub(crate) fn destination(&self, destination: usize) {
        (0..self.slots()).for_each(|slot| self.get(slot, destination).notify_one());
    }

    /// Wake every worker (each reads its lanes again).
    pub(crate) fn everyone(&self) {
        self.notify.iter().for_each(Notify::notify_one);
    }
}

/// Current local time in HL7 TS format.
pub(crate) fn hl7_now() -> String {
    chrono::Local::now().format("%Y%m%d%H%M%S").to_string()
}
