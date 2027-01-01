//! Worker threads. Each thread owns one V8 isolate (isolates can't move between threads)
//! and runs one async task per interface slot and destination assigned to it:
//!
//! - shared pool threads host many interfaces in one isolate;
//! - dedicated threads host one slot of one interface.
//!
//! A slot owns a fixed set of lanes (partitions); for each destination, it processes their
//! pending deliveries strictly in arrival order. Because these are async tasks, a destination
//! waiting on a retry back-off or a slow receiver doesn't hold up the other destinations or
//! the other interfaces on the same thread.
//!
//! Interface code that runs away (endless loop, heap filled) is stopped by the script guard:
//! its message is quarantined, and the interface is stopped if it keeps happening
//! (`health.rs`). The other interfaces on the thread carry on.

use crate::Wake;
use crate::activity::{KeyCheck, Pause};
use crate::destination::{SendError, Sender};
use crate::fallback::Route;
use crate::fault::Fault;
use crate::health::Health;
use crate::http::HttpCall;
use crate::ingest::{Intake, Routed};
use crate::inspect::{Attach, Inspector, Target};
use crate::lanes::Lanes;
use crate::limiter::{Decision, Limiter};
use crate::services::EngineServices;
use crate::stats::{self, DestinationStats, InterfaceStats};
use anyhow::{Context, Result, anyhow};
use ductus_core::InterfaceConfig;
use ductus_core::config::Retry;
use ductus_core::console::Consoles;
use ductus_link::Step;
use ductus_script::{Call, CodeFile, Function, FunctionId, InterfaceId, Isolate, Runaway};
use ductus_store::{DestinationId, Done, MessageRef, Pending, Status, Store};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{Notify, mpsc, watch};
use tokio_util::sync::CancellationToken;

const BATCH: i64 = 200;
const DB_RETRY: Duration = Duration::from_secs(1);
const FLUSH: usize = 50;
/// Longest a routed message waits for the batch to fill before it's stored in its target
/// interface (otherwise slow transforms would hold the first ones back until 50 are done).
const ROUTE_LINGER: Duration = Duration::from_millis(20);

/// One slot of one interface (all its destinations), to run on a worker thread.
pub struct Job {
    pub config: Arc<InterfaceConfig>,
    pub slot: u32,
    pub wake: Arc<Wake>,
    /// Respond-mode HTTP interfaces: where their requests arrive.
    pub requests: Option<mpsc::Receiver<HttpCall>>,
    /// Shared by all slots of the interface: stopping one stops them all.
    pub health: Arc<Health>,
    /// What each destination needs beyond its config, in `config.destinations()` order.
    pub outlets: Vec<Outlet>,
    /// The interface's counts (respond mode: its requests).
    pub stats: Arc<InterfaceStats>,
    /// Whether this engine holds its interfaces now (it waits like a pause while it doesn't).
    pub ownership: Arc<crate::ownership::Ownership>,
    /// The interfaces with messages waiting when the engine took them (`Store::with_waiting`; a
    /// takeover knows only once the engine it takes over from let go). Workers of the others skip
    /// their first read and wait for a wake-up (or the idle poll).
    pub waiting: Arc<Waiting>,
    /// Its code version's id, once saved: recorded with every decision.
    pub decided: crate::deployment::Decided,
    /// The interface's lanes: which this slot reads (`crate::lanes`).
    pub lanes: Arc<Lanes>,
    /// The generation its code loads under (`in_place::Interface::generation`).
    pub generation: u64,
}

/// Set once, before the engine holds its interfaces (see `Job::waiting`).
pub type Waiting = std::sync::OnceLock<std::collections::HashSet<String>>;

/// One destination's shared parts.
#[derive(Clone)]
pub struct Outlet {
    /// The destination's id in the store (`Store::destination_ids`).
    pub id: DestinationId,
    /// Shared by the destination's slots: the limit is for the receiver as a whole.
    pub limiter: Option<Arc<Limiter>>,
    /// SFTP destinations: the server, from resources.yaml.
    pub server: Option<ductus_core::resources::SftpServer>,
    /// HTTP destinations through an API: the API, from resources.yaml.
    pub api: Option<ductus_core::resources::Api>,
    /// MLLP over TLS, or HTTPS naming a CA or client certificate: the client settings.
    pub tls: Option<Arc<rustls::ClientConfig>>,
    /// File and SFTP destinations with `pgp:`: their keys, what each file goes through.
    pub seal: Option<crate::pgp::Seal>,
    /// Routes to another interface: where its messages are stored.
    pub route: Option<Arc<Intake>>,
    /// A Ductus link: the destination's one connection, shared by its slots.
    pub link: Option<Arc<crate::link::Link>>,
    /// Its counts and timings, shared by its slots.
    pub stats: Arc<DestinationStats>,
    /// Paused on purpose: its workers send nothing, and retry nothing, until it's resumed.
    pub pause: Arc<Pause>,
    /// Its `fallback:` (1.2.8): what the fallback's connector connects with.
    pub fallback: Option<Box<FallbackOutlet>>,
}

/// A destination's `fallback:` as its workers build their sender for it (each its own, as for
/// the destination's receiver): the destination with the fallback's connector, and what that
/// connects with (`Outlet`'s fields, for it).
#[derive(Clone)]
pub struct FallbackOutlet {
    pub after: Duration,
    pub destination: ductus_core::config::DestinationConfig,
    pub server: Option<ductus_core::resources::SftpServer>,
    pub api: Option<ductus_core::resources::Api>,
    pub tls: Option<Arc<rustls::ClientConfig>>,
    pub seal: Option<crate::pgp::Seal>,
}

/// A worker's sender to its destination's fallback (1.2.8), and when messages go there.
struct ToFallback {
    sender: Sender,
    after: Duration,
}

/// Readiness report for one job: its interface name and whether its code loaded, with the files
/// it loaded (its code version's: `code`; none without `script:`).
pub type Ready = (String, Result<Vec<CodeFile>>);

/// What the engine asks of a running worker thread (`spawn_thread`'s `commands`).
pub enum Command {
    /// Run `interface` from now on as `jobs` (its slots on this thread; none: it stops running
    /// here). The new code loads first, beside the old: a failure answers `Err` and the old
    /// workers go on. Then the interface's workers stop between messages as at the engine's stop
    /// (a transform or send in hand finishes on the old code, what's done is saved), and the new
    /// ones start: the next message runs the new code. A respond-mode interface's requests waiting
    /// go to its new code; those in flight finish on the old. Answers the files the new code loaded
    /// (its code version's). Other interfaces on the thread aren't stopped; their calls wait while
    /// the code loads (`Gate`).
    ///
    /// V8 keys modules by URL, so a file loaded again from the same path is the old module: new
    /// code comes from a path not loaded here before (a release's own folder) or under a new
    /// generation (`Job::generation`: a project folder reloaded); code put back loads under its old
    /// generation and gets its old modules.
    ///
    /// `handed`: where a respond-mode interface's requests go when none of `jobs` answers them (it
    /// stops running here: a restart in place hands them to its new workers, 0.7.5.2.4); without
    /// it they are dropped with the old responder.
    Replace {
        interface: String,
        jobs: Vec<Job>,
        answer: tokio::sync::oneshot::Sender<Result<Vec<CodeFile>>>,
        handed: Option<tokio::sync::oneshot::Sender<Requests>>,
    },
    /// Load `interface`'s code for `jobs` and hold them, not started (a renewal's new thread:
    /// `in_place::Kept::renew`); `Start` starts them. Answers the files the code loaded. Loading
    /// again replaces what was held.
    Load { interface: String, jobs: Vec<Job>, answer: tokio::sync::oneshot::Sender<Result<Vec<CodeFile>>> },
    /// Start what `Load` holds for `interface` (a respond-mode one answering `requests`). Answers
    /// whether anything was held.
    Start { interface: String, requests: Option<Requests>, answer: tokio::sync::oneshot::Sender<bool> },
}

/// What one load of an interface's code costs its isolate, for the isolate's life (V8 never lets
/// go of a module): about 14 KB, plus 16 bytes for each byte of project files the load read.
/// Measured as the process's resident memory after 300 loads (ductus-script's
/// `superseded_code_costs`: 27.7 KB a load of an 866-byte interface, 418 KB of a 26 KB one).
const LOAD_COST: usize = 14 << 10;
const BYTE_COST: usize = 16;

/// A thread's budget of superseded code (`isolates.superseded_mb`): past it, the thread asks to be
/// renewed (`Renewal`). None on a debugged thread (`ductus dev --inspect`).
pub struct Budget {
    pub bytes: usize,
    /// Where it asks.
    pub renew: mpsc::UnboundedSender<Renewal>,
    /// Its own commands, to say which thread asks (weak: a thread no one else can command ends).
    pub me: mpsc::WeakUnboundedSender<Command>,
}

/// A worker thread asking to be renewed: its isolate holds more superseded code than its budget.
pub struct Renewal {
    pub thread: String,
    pub commands: mpsc::WeakUnboundedSender<Command>,
    /// Its services, for the new thread (a dedicated interface's own pools stay its own).
    pub services: EngineServices,
    /// The superseded code counted, in bytes.
    pub superseded: usize,
}

/// Start a worker thread for `jobs`, with one isolate of `heap_mb`. Each job reports on
/// `ready` once its interface code has loaded (or failed to); then the thread processes
/// messages until `stop`, and ends once its workers have saved what they finished. Meanwhile it
/// does what `commands` asks, one at a time. With `inspector` (`ductus dev --inspect`: the thread
/// holds one interface), its isolate is offered to debuggers there before its code loads. With a
/// `budget`, it asks to be renewed once its isolate holds more superseded code than that.
#[allow(clippy::too_many_arguments)]
pub fn spawn_thread(
    name: String,
    jobs: Vec<Job>,
    store: Store,
    services: EngineServices,
    heap_mb: usize,
    ready: std::sync::mpsc::Sender<Ready>,
    stop: CancellationToken,
    inspector: Option<Arc<Inspector>>,
    mut commands: mpsc::UnboundedReceiver<Command>,
    budget: Option<Budget>,
) -> Result<std::thread::JoinHandle<()>> {
    let io = tokio::runtime::Handle::current(); // the main runtime (see `Worker::db`)
    std::thread::Builder::new()
        .name(name.clone())
        .spawn(move || {
            let runtime =
                tokio::runtime::Builder::new_current_thread().enable_all().build().expect("building worker runtime");
            let local = tokio::task::LocalSet::new();
            local.block_on(&runtime, async move {
                let kept_services = services.clone();
                let mut host = Isolate::with_inspector(Some(Rc::new(services)), heap_mb, inspector.is_some());
                // One interface's own thread (dedicated, or debugged) is labelled with it; a pool
                // thread's heap is all its interfaces' together.
                let own = jobs
                    .first()
                    .filter(|j| inspector.is_some() || j.config.isolation != ductus_core::config::Isolation::Shared);
                let hosts = kept_services.isolates().add(&name, own.map(|j| j.config.name.clone()), &host.heap_watch());
                let logging = jobs.first().map(|job| {
                    host.console_to_log(job.config.project_root(), kept_services.consoles());
                    if let Some(inspector) = &inspector {
                        offer(inspector, &mut host, &job.config);
                    }
                });
                // `isolation: process` runs in a child, unless debugged (the debugger needs this isolate).
                let process = inspector.is_none().then(|| kept_services.environment_name());
                let mut loaded = Vec::with_capacity(jobs.len());
                for job in jobs {
                    match load(&mut host, &job.config, job.generation, process.as_deref()).await {
                        Ok((script, files, cost)) => {
                            let _ = ready.send((job.config.name.clone(), Ok(files)));
                            loaded.push((job, script, cost));
                        }
                        Err(e) => {
                            let _ = ready.send((job.config.name.clone(), Err(e)));
                        }
                    }
                }
                drop(ready);
                host.forget_code_files();

                let mut thread = Thread {
                    name,
                    host: Rc::new(RefCell::new(host)),
                    kick: Rc::new(Notify::new()),
                    interrupted: Rc::new(watch::Sender::new(None)),
                    loading: Gate::default(),
                    store,
                    io,
                    stop: stop.clone(),
                    hosted: std::collections::HashMap::new(),
                    held: std::collections::HashMap::new(),
                    services: kept_services,
                    process,
                    logging: logging.is_some(),
                    budget,
                    superseded: 0,
                    hosts,
                };
                tokio::task::spawn_local(drive_event_loop(
                    thread.name.clone(),
                    thread.host.clone(),
                    thread.kick.clone(),
                    thread.interrupted.clone(),
                ));
                for (job, script, cost) in loaded {
                    thread.start(job, script, cost, &mut None);
                }
                // Until the engine stops, even if every worker here has ended (an interface the
                // runaway guard stopped): the isolate stays. A thread no one can command any more
                // that hosts nothing (a dedicated interface removed while the engine runs, a thread
                // renewed) ends, and its isolate with it.
                loop {
                    tokio::select! {
                        _ = stop.cancelled() => break,
                        command = commands.recv() => match command {
                            Some(Command::Replace { interface, jobs, answer, handed }) => {
                                let _ = answer.send(thread.replace(&interface, jobs, handed).await);
                                thread.over_budget();
                            }
                            Some(Command::Load { interface, jobs, answer }) => {
                                let _ = answer.send(thread.hold(&interface, jobs).await);
                            }
                            Some(Command::Start { interface, mut requests, answer }) => {
                                let _ = answer.send(thread.start_held(&interface, &mut requests));
                            }
                            None if thread.hosted.is_empty() => break,
                            None => {
                                stop.cancelled().await;
                                break;
                            }
                        },
                    }
                }
                for (_, hosted) in thread.hosted.drain() {
                    for task in hosted.tasks {
                        let _ = task.await;
                    }
                }
            });
        })
        .context("spawning worker thread")
}

/// An interface's code as loaded. Its functions are in `config.functions()` order (None, or
/// false, for a destination without code).
enum Loaded {
    /// No `script:`.
    None,
    /// Into the thread's isolate: its id there and its functions.
    Isolate(InterfaceId, Vec<Option<FunctionId>>),
    /// Into a child process of its own (`isolation: process`).
    Process(Rc<crate::child::Process>, Vec<bool>),
}

/// Load `config`'s code into `host` under `generation`, with the files it loaded (its code
/// version's) and what the load costs the isolate for its life (`LOAD_COST`). With `process` (the
/// environment's name), an `isolation: process` interface's code loads into a child of its own
/// instead, which costs the isolate nothing.
async fn load(
    host: &mut Isolate,
    config: &InterfaceConfig,
    generation: u64,
    process: Option<&str>,
) -> Result<(Loaded, Vec<CodeFile>, usize)> {
    let functions = config.functions();
    if !functions.iter().any(Option::is_some) {
        return Ok((Loaded::None, Vec::new(), 0));
    }
    if let Some(env) = process
        && config.isolation == ductus_core::config::Isolation::Process
    {
        let (process, files) = crate::child::Process::start(config, env).await?;
        return Ok((Loaded::Process(process, functions.iter().map(Option::is_some).collect()), files, 0));
    }
    host.set_generation(generation);
    let before = host.code_bytes_read();
    let loaded = host.add_functions(&Function::all(&functions), config.timeout).await?;
    host.name_interface(loaded.0, &config.name);
    let cost = LOAD_COST + BYTE_COST * (host.code_bytes_read() - before) as usize;
    let files = host.code_files(&config.modules()).unwrap_or_else(|e| {
        tracing::warn!(interface = %config.name, error = %format!("{e:#}"), "couldn't tell which files its code loaded: its code version counts its interface.yaml only");
        Vec::new()
    });
    Ok((Loaded::Isolate(loaded.0, loaded.1), files, cost))
}

/// A respond-mode interface's requests, handed from its responder to the next one (`Command::Replace`).
pub(crate) type Requests = mpsc::Receiver<HttpCall>;

/// What a worker thread's interfaces share once it runs.
struct Thread {
    name: String,
    host: Rc<RefCell<Isolate>>,
    /// Wakes the event-loop driver (`drive_event_loop`).
    kick: Rc<Notify>,
    interrupted: Rc<watch::Sender<Option<Runaway>>>,
    loading: Gate,
    store: Store,
    io: tokio::runtime::Handle,
    /// The engine's stop.
    stop: CancellationToken,
    /// Each interface's tasks on this thread, by name.
    hosted: std::collections::HashMap<String, Hosted>,
    /// Each interface's jobs loaded by `Command::Load`, not started yet, with their code and cost.
    held: std::collections::HashMap<String, Vec<(Job, Loaded, usize)>>,
    /// Its isolate's services (a renewal's new thread gets them).
    services: EngineServices,
    /// The environment's name, when `isolation: process` interfaces run in children (`load`).
    process: Option<String>,
    /// Interface code's `console` goes to the log (set with the first interface loaded).
    logging: bool,
    budget: Option<Budget>,
    /// The cost of the code loaded here that runs no more (`LOAD_COST`): what interfaces replaced
    /// or removed here ran.
    superseded: usize,
    /// What `hosted` holds, for the isolates' registry (`GET /interfaces/{name}` names its threads).
    hosts: Arc<crate::stats::Hosts>,
}

/// One interface's tasks on a thread, and what stops them for a `Command::Replace`.
struct Hosted {
    /// Its queue workers': a child of the engine's stop.
    workers: CancellationToken,
    /// Its responder's (respond mode). Not the engine's stop: at that stop a responder answers what
    /// its HTTP server still hands it, and ends when the server has stopped.
    responder: CancellationToken,
    /// A responder's task gives its requests back when told to stop.
    tasks: Vec<tokio::task::JoinHandle<Option<Requests>>>,
    /// What its code's loads cost the isolate (`LOAD_COST`): superseded once it's replaced.
    cost: usize,
}

impl Thread {
    /// Start `job`'s workers (or its responder, taking `requests` when the job brings none); its
    /// code's load cost `cost`.
    fn start(&mut self, mut job: Job, loaded: Loaded, cost: usize, requests: &mut Option<Requests>) {
        if !self.hosted.contains_key(&job.config.name) {
            self.hosts.set(self.hosted.keys().chain([&job.config.name]).cloned());
        }
        let hosted = self.hosted.entry(job.config.name.clone()).or_insert_with(|| Hosted {
            workers: self.stop.child_token(),
            responder: CancellationToken::new(),
            tasks: Vec::new(),
            cost: 0,
        });
        hosted.cost += cost;
        let script = |i: usize| match &loaded {
            Loaded::None => None,
            Loaded::Isolate(interface, functions) => Some(Script::Isolate(InIsolate {
                host: self.host.clone(),
                interface: *interface,
                function: functions[i]?,
                kick: self.kick.clone(),
                interrupted: self.interrupted.clone(),
                loading: self.loading.clone(),
            })),
            Loaded::Process(process, functions) => functions[i].then(|| Script::Process(process.clone(), i)),
        };
        let given = job.requests.take().or_else(|| if job.config.responds() { requests.take() } else { None });
        if let Some(requests) = given {
            let consoles = self.services.consoles();
            let worker =
                Responder { config: job.config, script: script(0), health: job.health, stats: job.stats, consoles };
            // Ends once its HTTP server has stopped and answered what was in flight, or when told.
            hosted.tasks.push(tokio::task::spawn_local(worker.answer(requests, hosted.responder.clone())));
            return;
        }
        for (i, outlet) in job.outlets.iter().enumerate() {
            let (store, io, stop) = (self.store.clone(), self.io.clone(), hosted.workers.clone());
            let worker = Worker::new(&job, i, outlet.clone(), script(i), store, io, stop, self.services.consoles());
            hosted.tasks.push(tokio::task::spawn_local(async move {
                worker.run().await;
                None
            }));
        }
    }

    /// Load the code of `jobs` (one interface's slots here) into the running isolate, each job's
    /// with its cost, and the files it loaded.
    // The isolate is borrowed across the loads' awaits: the gate is closed meanwhile, so nothing
    // else on the thread borrows it (transforms wait at `Gate::opened`, the driver skips its poll).
    #[allow(clippy::await_holding_refcell_ref)]
    async fn load_beside(&mut self, interface: &str, jobs: &[Job]) -> Result<(Vec<(Loaded, usize)>, Vec<CodeFile>)> {
        self.loading.close();
        let loaded = {
            let mut host = self.host.borrow_mut();
            if !self.logging
                && let Some(job) = jobs.first()
            {
                host.console_to_log(job.config.project_root(), self.services.consoles());
                self.logging = true;
            }
            let mut loaded = Vec::with_capacity(jobs.len());
            let mut files = None;
            let mut failed = None;
            for job in jobs {
                match load(&mut host, &job.config, job.generation, self.process.as_deref()).await {
                    Ok((script, f, cost)) => {
                        files.get_or_insert(f);
                        loaded.push((script, cost));
                    }
                    Err(e) => {
                        failed = Some(e);
                        break;
                    }
                }
            }
            host.forget_code_files();
            match failed {
                Some(e) => Err(e),
                None => Ok((loaded, files.unwrap_or_default())),
            }
        };
        self.loading.open();
        self.kick.notify_one(); // the event loop wasn't polled while the code loaded
        loaded.map_err(|e| {
            if let Some(ductus_script::LoadRanAway(runaway)) = e.downcast_ref() {
                // Every continuation queued on the isolate was dropped: no call in flight here
                // will finish, whoever's it was (they're retried).
                self.interrupted.send_replace(Some(*runaway));
            }
            e.context(format!("loading `{interface}`'s new code (its running code goes on)"))
        })
    }

    /// `Command::Replace`.
    async fn replace(
        &mut self,
        interface: &str,
        jobs: Vec<Job>,
        handed: Option<tokio::sync::oneshot::Sender<Requests>>,
    ) -> Result<Vec<CodeFile>> {
        let started = std::time::Instant::now();
        let (loaded, files) = self.load_beside(interface, &jobs).await?;
        let loading = started.elapsed();
        let mut requests = None;
        if let Some(old) = self.hosted.remove(interface) {
            self.superseded += old.cost;
            old.workers.cancel();
            old.responder.cancel();
            for task in old.tasks {
                if let Ok(Some(handed)) = task.await {
                    requests = Some(handed);
                }
            }
        }
        let stops = jobs.is_empty();
        for (job, (script, cost)) in jobs.into_iter().zip(loaded) {
            self.start(job, script, cost, &mut requests);
        }
        if let (Some(requests), Some(handed)) = (requests, handed) {
            let _ = handed.send(requests);
        }
        if stops {
            self.hosts.set(self.hosted.keys().cloned());
            // Removed, or restarting elsewhere: debug, as a start's per-thread lines are.
            tracing::debug!(thread = %self.name, %interface, paused = ?started.elapsed(), "it no longer runs on this thread");
            return Ok(files);
        }
        tracing::info!(
            thread = %self.name,
            %interface,
            loading = ?loading,
            paused = ?started.elapsed() - loading,
            "its new code runs from the next message"
        );
        Ok(files)
    }

    /// `Command::Load`: `jobs`' code loaded, held until `start_held`.
    async fn hold(&mut self, interface: &str, jobs: Vec<Job>) -> Result<Vec<CodeFile>> {
        let (loaded, files) = self.load_beside(interface, &jobs).await?;
        let held = jobs.into_iter().zip(loaded).map(|(job, (script, cost))| (job, script, cost)).collect();
        self.held.insert(interface.to_string(), held);
        Ok(files)
    }

    /// `Command::Start`: what `hold` loaded for `interface` runs from now on. False: nothing held.
    fn start_held(&mut self, interface: &str, requests: &mut Option<Requests>) -> bool {
        let Some(held) = self.held.remove(interface) else { return false };
        for (job, script, cost) in held {
            self.start(job, script, cost, requests);
        }
        true
    }

    /// Ask to be renewed when the superseded code here is past the budget (after each
    /// `Command::Replace`; until the renewal moves everything off this thread).
    fn over_budget(&self) {
        let Some(budget) = &self.budget else { return };
        if self.superseded > budget.bytes {
            let _ = budget.renew.send(Renewal {
                thread: self.name.clone(),
                commands: budget.me.clone(),
                services: self.services.clone(),
                superseded: self.superseded,
            });
        }
    }
}

/// Closed while code loads into a running thread's isolate (`Command::Replace`): loading holds the
/// isolate across awaits, so nothing else on the thread may borrow it until it opens again.
#[derive(Clone, Default)]
pub(crate) struct Gate(Rc<watch::Sender<bool>>);

impl Gate {
    fn close(&self) {
        self.0.send_replace(true);
    }

    fn open(&self) {
        self.0.send_replace(false);
    }

    /// Once the gate is open (at once when it is).
    async fn opened(&self) {
        // The sender lives in this gate, so the wait can't fail.
        let _ = self.0.subscribe().wait_for(|closed| !closed).await;
    }
}

/// Offer the thread's isolate (one interface's: `ductus dev --inspect`) to debuggers, and say in
/// the log where to attach and when one does.
fn offer(inspector: &Inspector, host: &mut Isolate, config: &InterfaceConfig) {
    let (Some(sessions), Some(script)) = (host.inspector_sessions(), config.modules().into_iter().next()) else {
        return;
    };
    let interface = config.name.clone();
    let say = move |what: Attach| match what {
        Attach::Attached => tracing::warn!(
            %interface,
            "a debugger attached: this interface's code has no time limit until it detaches (its messages wait while it's paused; every other interface goes on)"
        ),
        Attach::Detached => {
            tracing::info!(%interface, "the debugger detached: the time limit (`timeout`) applies again")
        }
    };
    let id = inspector.add(Target {
        title: format!("{} (ductus dev)", config.name),
        url: ductus_script::module_url(&script).unwrap_or_default(),
        sessions,
        switch: host.debug_switch(),
        say: Arc::new(say),
    });
    tracing::info!(
        interface = %config.name,
        debugger = %format!("ws://{}/{id}", inspector.addr()),
        "on a thread of its own for debugging: attach with VS Code (\"Ductus: debug this interface\") or chrome://inspect"
    );
}

/// Runs the thread's JavaScript event loop whenever async transforms are waiting (on database
/// calls etc.), so many of them can be in flight at once. Sleeps when there's nothing to do.
///
/// It's polled again when what it waits for wakes it, or when a call starts (`kick`). Ready
/// (nothing in flight) counts as waiting too: an inspected isolate's debugger wakes the task that
/// polled last, and its messages (setting a breakpoint, pausing) are handled in the poll, even
/// while no message is running.
///
/// If code resumed after an `await` runs away, V8 drops every queued continuation on the
/// isolate, so no async transform in flight will ever finish: `interrupted` tells them all.
///
/// While code loads into the isolate (`Command::Replace`, which holds it), a wake-up here polls
/// nothing: the load runs the event loop itself, and kicks this driver when it's done.
pub(crate) async fn drive_event_loop(
    thread: String,
    host: Rc<RefCell<Isolate>>,
    kick: Rc<Notify>,
    interrupted: Rc<watch::Sender<Option<Runaway>>>,
) {
    loop {
        let failed = std::future::poll_fn(|cx| match host.try_borrow_mut().map(|mut h| h.poll_event_loop(cx)) {
            Ok(std::task::Poll::Ready(Err(e))) => std::task::Poll::Ready(e),
            _ => std::task::Poll::Pending,
        });
        let e = tokio::select! {
            e = failed => e,
            _ = kick.notified() => continue,
        };
        match e.downcast_ref::<Runaway>() {
            Some(runaway) => {
                if runaway.interface.is_none() {
                    tracing::error!(%thread, error = %runaway, "runaway code in a shared module (not in any interface's folder) was stopped; can't tell whose it was, so every transform in flight on this thread will be retried");
                }
                interrupted.send_replace(Some(*runaway));
            }
            None => tracing::error!(error = %e, "JavaScript event loop error"),
        }
    }
}

/// One of an interface's functions, where its code runs.
#[derive(Clone)]
enum Script {
    Isolate(InIsolate),
    /// In its child process (`isolation: process`): the function's index in `config.functions()`.
    Process(Rc<crate::child::Process>, usize),
}

impl Script {
    /// Run the function on `input`; `meta` (JSON) is its second argument.
    async fn transform(&self, input: &str, meta: Option<&str>) -> Result<Option<String>> {
        match self {
            Script::Isolate(script) => script.transform(input, meta).await,
            Script::Process(process, function) => process.transform(*function, input, meta).await,
        }
    }
}

/// One of an interface's functions in an isolate on this thread (shared with other interfaces',
/// or a child process's own). The isolate is borrowed only for synchronous calls, never across an
/// await, so tasks on the thread never contend.
#[derive(Clone)]
pub(crate) struct InIsolate {
    pub(crate) host: Rc<RefCell<Isolate>>,
    pub(crate) interface: InterfaceId,
    pub(crate) function: FunctionId,
    /// Wakes the event-loop driver when an async transform starts.
    pub(crate) kick: Rc<Notify>,
    /// Set when runaway code was stopped in the event loop (see `drive_event_loop`).
    pub(crate) interrupted: Rc<watch::Sender<Option<Runaway>>>,
    /// Closed while other code loads into the isolate: wait before borrowing it.
    pub(crate) loading: Gate,
}

impl InIsolate {
    /// Run the function on `input`; `meta` (JSON) is its second argument.
    pub(crate) async fn transform(&self, input: &str, meta: Option<&str>) -> Result<Option<String>> {
        self.loading.opened().await;
        let started = self.host.borrow_mut().begin_function(self.function, input, meta)?;
        match started {
            Call::Done(output) => Ok(output),
            Call::Pending(pending) => {
                let mut interrupted = self.interrupted.subscribe();
                self.kick.notify_one();
                tokio::select! {
                    // A loading module's event loop can settle it: wait for the load to finish.
                    value = pending => {
                        self.loading.opened().await;
                        self.host.borrow_mut().settle(value)
                    }
                    // Whose code it was is known by interface, not by function: every call of
                    // that interface in flight takes the blame.
                    _ = interrupted.changed() => match *interrupted.borrow() {
                        Some(runaway) if runaway.interface == Some(self.interface) => Err(runaway.into()),
                        _ => Err(anyhow!(
                            "{} interrupted: runaway code elsewhere on this thread was stopped",
                            ductus_script::TRANSIENT
                        )),
                    },
                }
            }
        }
    }
}

/// Answers a respond-mode HTTP interface's requests (no queue, no destinations).
struct Responder {
    config: Arc<InterfaceConfig>,
    script: Option<Script>,
    health: Arc<Health>,
    stats: Arc<InterfaceStats>,
    /// How much of a failure the log says (`Fault::logged`).
    consoles: Arc<Consoles>,
}

impl Responder {
    /// Run each HTTP request through the transform, concurrently (one local task per request,
    /// so slow lookups don't hold up other callers). Ends when its HTTP server has stopped, or
    /// at `replaced`: then the requests not yet taken are handed back (for the interface's new
    /// code), and those taken finish here.
    async fn answer(self, mut requests: Requests, replaced: CancellationToken) -> Option<Requests> {
        let script = self.script?;
        let name: Rc<str> = self.config.name.as_str().into();
        loop {
            let call = tokio::select! {
                biased;
                _ = replaced.cancelled() => return Some(requests),
                call = requests.recv() => call,
            };
            let call = call?; // its HTTP server has stopped
            if let Some(reason) = self.health.stopped() {
                tracing::warn!(interface = %name, %reason, "temporary failure answering request: its interface is stopped");
                let _ = call.reply.send(Err(anyhow!("{} interface stopped: {reason}", ductus_script::TRANSIENT)));
                continue;
            }
            let (script, health, name, stats) = (script.clone(), self.health.clone(), name.clone(), self.stats.clone());
            let (config, consoles) = (self.config.clone(), self.consoles.clone());
            tokio::task::spawn_local(async move {
                let started = std::time::Instant::now();
                let result = script.transform(&call.envelope, None).await;
                stats.requests.observe(started.elapsed());
                if result.is_err() {
                    stats::add(&stats.request_errors);
                }
                if let Some(traces) = &stats.traces {
                    let status = match &result {
                        Ok(_) => 200,
                        Err(e) => crate::http::status_of_error(&format!("{e:#}")).as_u16(),
                    };
                    traces.answered(&name, call.traceparent.as_deref(), started.elapsed(), status);
                }
                match result.as_ref().err().and_then(|e| e.downcast_ref::<Runaway>()) {
                    Some(runaway) => ran_away(&name, &health, runaway),
                    None => health.ran(),
                }
                // Decided as a message's failure is; a deliberate `quarantine()` is the caller's
                // answer (422), not a failure.
                if let Err(e) = &result
                    && !e.is::<Runaway>()
                    && crate::http::status_of_error(&format!("{e:#}")) != axum::http::StatusCode::UNPROCESSABLE_ENTITY
                {
                    match Outcome::of("", Some(Err(anyhow!("{e:#}"))), config.project_root()) {
                        Outcome::Retry(fault) => {
                            tracing::warn!(interface = %name, error = %fault.logged(&consoles, &name), "temporary failure answering request");
                        }
                        Outcome::Quarantine(fault) => {
                            tracing::error!(interface = %name, error = %fault.logged(&consoles, &name), "transform failed answering request");
                        }
                        _ => {}
                    }
                }
                let _ = call.reply.send(result.map(Option::unwrap_or_default));
            });
        }
    }
}

/// Works through one destination's queue in one slot's lanes.
struct Worker {
    config: Arc<InterfaceConfig>,
    /// The destination's name.
    destination: Arc<str>,
    /// Its id in the store.
    destination_id: DestinationId,
    /// The interface's lanes; this worker reads its slot's open ones (`Lanes::readable`).
    lanes: Arc<Lanes>,
    script: Option<Script>,
    /// The destination's `when:`, checked before its code (`ductus_core::when`).
    when: Option<ductus_core::when::Compiled>,
    /// Where messages go: sent by `sender`, or stored in another interface by `route`.
    sender: Option<Sender>,
    /// Its `fallback:`'s sender (1.2.8), for while the receiver is down (`fallback::Outage`).
    fallback: Option<ToFallback>,
    /// `hold_after` (1.2.8): the destination pauses itself once nothing was delivered this long.
    hold_after: Option<Duration>,
    route: Option<Arc<Intake>>,
    /// A Ductus link: messages handed to it and not yet answered, in the order sent; settled
    /// before every flush that comes before a read (`settle_link`).
    link: Option<Arc<crate::link::Link>>,
    /// The message in hand as it was received, by its SHA-256: a signed link's first step.
    received: Option<String>,
    /// Other engines' certificates, to pass on with what they signed (a relay): as they travel.
    signers: std::collections::HashMap<String, Vec<String>>,
    in_flight: Vec<InFlight>,
    /// The message in hand's trace, when it's sampled (`traces.rs`).
    trace: Option<crate::traces::Delivery>,
    /// The link's back-off after a failure, from `retry.initial_backoff`; reset when a message
    /// is stored.
    link_backoff: Duration,
    store: Store,
    io: tokio::runtime::Handle,
    wake: Arc<Wake>,
    slot: usize,
    index: usize,
    limiter: Option<Arc<Limiter>>,
    retry: Retry,
    save_output: bool,
    /// Sent or filtered, not yet saved. Flushed every FLUSH messages and at the end of
    /// each batch, so a crash re-sends at most that many (at-least-once delivery).
    done: Vec<Done>,
    /// Routes: the messages for the target interface, stored with `done` in one transaction
    /// (so exactly once), and when the oldest of them was ready.
    routed: Vec<Routed>,
    routed_since: Option<std::time::Instant>,
    /// Time spent waiting (a retry's back-off, a rate limit, a pause): not work on any lane, so
    /// left out of what a cluster member reports (`Lanes::add_work`, 1.2.4).
    waited: std::cell::Cell<Duration>,
    health: Arc<Health>,
    stats: Arc<DestinationStats>,
    pause: Arc<Pause>,
    ownership: Arc<crate::ownership::Ownership>,
    /// Whether to skip the first read (see `Job::waiting`); taken at the first.
    waiting: Option<Arc<Waiting>>,
    /// The code version that decides here (`Job::decided`), known from the first save on.
    decided: crate::deployment::Decided,
    code_version: Option<Option<i32>>,
    /// The engine is stopping: like a pause (a transform or send under way finishes, nothing new
    /// starts), but the worker then saves what it finished and ends.
    stop: CancellationToken,
    /// How much of a failure the log says (`Fault::logged`).
    consoles: Arc<Consoles>,
    /// What it's doing, for a stall's report (`stall.rs`): atomics, set as it goes.
    doing: Arc<crate::stall::Doing>,
}

/// A message handed to a Ductus link, waiting for the receiver's answer.
struct InFlight {
    reference: MessageRef,
    /// Its failed attempts before this send.
    attempts: i32,
    /// What was sent, kept for `save_output`.
    output: Option<Vec<u8>>,
    answer: tokio::sync::oneshot::Receiver<crate::link::Answer>,
    sent: std::time::Instant,
    trace: Option<crate::traces::Delivery>,
}

/// What the interface logic decided to do with a message.
pub(crate) enum Outcome {
    Deliver(String),
    /// Dropped on purpose (`return null` or `kill(reason)`): kept for audit, never delivered.
    Filter(Option<String>),
    Quarantine(Fault),
    /// A temporary failure inside the transform (e.g. its database is down): try again later.
    Retry(Fault),
    /// The code ran away and was stopped.
    Runaway(Runaway),
}

impl Outcome {
    /// What a destination's function returned, as the decision it stands for (`ductus replay`
    /// decides with this too). `None`: the destination has no function, the message goes as is.
    /// A thrown error's reason names where in the project's code (`root`) it was thrown.
    pub(crate) fn of(input: &str, result: Option<Result<Option<String>>>, root: &Path) -> Self {
        let result = match result {
            None => return Outcome::Deliver(input.to_string()),
            Some(result) => result,
        };
        match result {
            Ok(Some(output)) => match output.strip_prefix(ductus_script::KILL) {
                Some(reason) => Outcome::Filter(Some(format!("killed: {reason}"))),
                None => Outcome::Deliver(output),
            },
            Ok(None) => Outcome::Filter(None),
            Err(e) => {
                let error = format!("{e:#}");
                let places = ductus_script::errors::Root::new(root);
                if let Some(runaway) = e.downcast_ref::<Runaway>() {
                    Outcome::Runaway(*runaway)
                } else if let Some((_, reason)) = error.split_once(ductus_script::QUARANTINE) {
                    // A deliberate quarantine: keep just the reason, not the stack trace.
                    let reason = reason.lines().next().unwrap_or("").trim();
                    Outcome::Quarantine(Fault::quoting(quarantined_by_code(&places, &error), reason))
                } else if error.contains(ductus_script::TRANSIENT) {
                    Outcome::Retry(Fault::quoting(
                        temporary(&places, &error),
                        format!("transform failed: {}", error.replace(ductus_script::TRANSIENT, "").trim()),
                    ))
                } else {
                    let (plain, full) = (places.unquoted(&error), places.readable(&error));
                    Outcome::Quarantine(Fault::quoting(plain, full).after("transform failed: "))
                }
            }
        }
    }
}

/// A deliberate `quarantine("…")` without its reason, which the code wrote and can quote the
/// message: that it was the code's decision, and where.
pub(crate) fn quarantined_by_code(places: &ductus_script::errors::Root, error: &str) -> String {
    match places.place(error) {
        Some(place) => format!("quarantined by the code at {place}"),
        None => "quarantined by the code".into(),
    }
}

/// A temporary failure in interface code without its text (a call's URL or answer can quote the
/// message): what kind of thing it waited for, and where.
fn temporary(places: &ductus_script::errors::Root, error: &str) -> String {
    let after = error.split_once(ductus_script::TRANSIENT).map_or("", |(_, rest)| rest.trim_start());
    let what = match after.split([':', ' ']).next() {
        Some("database") => "a database the code uses is unavailable",
        Some("interrupted") => "interrupted: runaway code elsewhere on its thread was stopped",
        _ => "a call the code makes failed",
    };
    match places.place(error) {
        Some(place) => format!("transform failed: {what} (at {place})"),
        None => format!("transform failed: {what}"),
    }
}

impl Worker {
    /// Where a message this interface got over a Ductus link began its journey, for the next
    /// link to carry on (a relay): one indexed read, only for interfaces whose source is a link.
    /// None for any other message (the receiver knows this engine received it first).
    ///
    /// With it, for a link that signs, what the engines before this one signed (and their
    /// certificates, in `signers`).
    async fn journey_began(&mut self, message: i64, signs: bool) -> Result<(Option<ductus_link::Origin>, Vec<Step>)> {
        if !matches!(self.config.source, ductus_core::config::Source::Link(_)) {
            return Ok((None, Vec::new()));
        }
        let Some(came) = self.store.link_origin(message).await? else { return Ok((None, Vec::new())) };
        let first = came.first();
        let origin = ductus_link::Origin {
            engine: first.engine,
            id: first.id as u64,
            received_at: first.received_at.timestamp_micros(),
        };
        let steps: Vec<Step> = match came.provenance {
            Some(steps) if signs => serde_json::from_str(&steps).context("reading what the engines before signed")?,
            _ => Vec::new(),
        };
        let missing: Vec<String> =
            steps.iter().map(|s| &s.cert).filter(|c| !self.signers.contains_key(*c)).cloned().collect();
        if !missing.is_empty() {
            for (name, chain) in self.store.link_certificates(&missing).await? {
                let chain: Vec<_> = chain.into_iter().map(rustls::pki_types::CertificateDer::from).collect();
                self.signers.insert(name, crate::provenance::to_wire(&chain));
            }
        }
        Ok((Some(origin), steps))
    }

    /// What goes with a message over a link that signs: the steps of the engines before this one,
    /// and this one's. None when the link doesn't sign; an error is for good (quarantined).
    fn signed(
        &self,
        message: MessageRef,
        resend: i32,
        payload: &[u8],
        mut steps: Vec<Step>,
    ) -> Result<Option<ductus_link::Provenance>> {
        use crate::provenance::{MOST_BYTES, MOST_STEPS, Said, sha256, sign, to_wire};
        let Some(pair) = self.link.as_ref().and_then(|l| l.signer()) else { return Ok(None) };
        anyhow::ensure!(
            steps.len() < MOST_STEPS,
            "{MOST_STEPS} engines signed it already: do two links send to each other?"
        );
        let key = pair.key();
        let leaf = key.cert.first().context("the link's certificate is empty")?;
        let engine = crate::tls::presented(leaf).as_ref().and_then(crate::link::engine_name);
        let said = Said {
            v: 1,
            engine: engine.context("the link's certificate names no CN or DNS name")?,
            interface: self.config.name.clone(),
            destination: self.destination.to_string(),
            id: message.id as u64,
            resend: resend as u32,
            received_at: message.received_at.timestamp_micros(),
            received: self.received.clone().context("what was received isn't known")?,
            sent: sha256(payload),
            before: steps.last().map(|s| sha256(s.said.as_bytes())),
        };
        let mut certs: std::collections::BTreeMap<_, _> =
            (steps.iter()).filter_map(|s| Some((s.cert.clone(), self.signers.get(&s.cert)?.clone()))).collect();
        let step = sign(&key, &said)?;
        certs.insert(step.cert.clone(), to_wire(&key.cert));
        steps.push(step);
        let provenance = ductus_link::Provenance { steps, certs };
        let bytes = serde_json::to_string(&provenance)?.len();
        anyhow::ensure!(
            bytes <= MOST_BYTES,
            "the signatures and certificates of the {} engines on its way take {bytes} bytes, and the link carries {MOST_BYTES}",
            provenance.steps.len()
        );
        Ok(Some(provenance))
    }

    /// The worker for `job`'s destination number `index`.
    #[allow(clippy::too_many_arguments)]
    fn new(
        job: &Job,
        index: usize,
        outlet: Outlet,
        script: Option<Script>,
        store: Store,
        io: tokio::runtime::Handle,
        stop: CancellationToken,
        consoles: Arc<Consoles>,
    ) -> Self {
        let config = job.config.clone();
        let (name, destination) = config.destinations().nth(index).expect("one outlet per destination");
        Self {
            doing: crate::stall::Doing::new(&config.name, name),
            destination: name.into(),
            destination_id: outlet.id,
            lanes: job.lanes.clone(),
            sender: Sender::new(&config, destination, outlet.server, outlet.api, outlet.tls, outlet.seal),
            fallback: outlet.fallback.and_then(|f| {
                let f = *f;
                let sender = Sender::new(&config, &f.destination, f.server, f.api, f.tls, f.seal)?;
                Some(ToFallback { sender, after: f.after })
            }),
            hold_after: destination.hold_after,
            route: outlet.route,
            link: outlet.link,
            received: None,
            signers: Default::default(),
            in_flight: Vec::new(),
            trace: None,
            link_backoff: config.retry_for(destination).initial_backoff,
            retry: config.retry_for(destination).clone(),
            save_output: destination.save_output,
            // Compiled already by `validate` when the project was read: it can't fail here.
            when: destination.when.as_ref().map(|w| w.compile(&config.format).expect("`when` checked by validate")),
            script,
            store,
            io,
            wake: job.wake.clone(),
            slot: job.slot as usize,
            index,
            limiter: outlet.limiter,
            done: Vec::with_capacity(FLUSH),
            routed: Vec::new(),
            routed_since: None,
            waited: Default::default(),
            health: job.health.clone(),
            stats: outlet.stats,
            pause: outlet.pause,
            ownership: job.ownership.clone(),
            waiting: Some(job.waiting.clone()),
            decided: job.decided.clone(),
            code_version: None,
            stop,
            consoles,
            config,
        }
    }

    async fn run(mut self) {
        let slot = self.slot as u32;
        if !self.lanes.slot_has_lanes(slot) {
            return; // more workers than lanes: nothing to own
        }
        self.lanes.arrived(slot, self.index);
        // While lanes change: an old lane drained for this destination (a lane held here may open).
        let mut opened = self.lanes.watch(self.index);
        // A cluster member's lanes taken or given up (1.2.3): read again.
        let mut share = self.lanes.watch_share();
        // A stopped interface's messages stay pending until it's fixed and restarted.
        while self.health.stopped().is_none() && self.hold_while_paused().await {
            // Known by now: the engine holds its interfaces (`hold_while_paused`).
            if let Some(waiting) = self.waiting.take()
                && waiting.get().is_some_and(|w| !w.contains(&self.config.name))
            {
                // Nothing was waiting when the engine took the interface: a message stored since
                // has woken this worker (its permit is kept), so reading now would find nothing;
                // and old lanes, if lanes are changing, are empty for good.
                self.lanes.nothing_waiting(slot, self.index);
                self.idle(&mut opened, &mut share).await;
                continue;
            }
            let readable = self.lanes.readable(slot, self.index);
            if readable.lanes.is_empty() {
                self.idle(&mut opened, &mut share).await; // every lane held, drained or another member's
                continue;
            }
            let (destination, lanes) = (self.destination_id, readable.lanes.clone());
            // Noted before the read: a key pause that ends after it reads them again (`process`).
            let keys_ended = self.pause.keys_ended();
            let read = |store: Store| async move { store.pending(destination, &lanes, BATCH).await };
            let batch = match self.db(read).await {
                Ok(batch) => batch,
                Err(e) => {
                    tracing::error!(interface = %self.config.name, destination = %self.destination, error = %e, "reading queue failed");
                    self.wait(DB_RETRY).await;
                    continue;
                }
            };
            if (batch.len() as i64) < BATCH && self.lanes.is_changing() {
                // Short: the old lanes read that it found nothing in are empty for good.
                let found: std::collections::HashSet<i32> = batch.iter().map(|m| m.lane).collect();
                self.lanes.read_short(self.index, &readable.lanes, &found);
            }
            if batch.is_empty() {
                self.idle(&mut opened, &mut share).await;
                continue;
            }
            // A cluster member's workers time each lane's messages (1.2.4): its coordinator moves
            // lanes by how busy they keep their worker.
            let (measure, began, waited) = (self.lanes.measures_work(), Instant::now(), self.waited.get());
            let mut work: Vec<(i32, Duration)> = Vec::new();
            for message in batch {
                if self.health.stopped().is_some()
                    || self.pause.is_paused()
                    || !self.ownership.is_held()
                    || self.stop.is_cancelled()
                    // A lane of this slot moves to another member: save, and let it go.
                    || self.lanes.asked(slot, self.index)
                {
                    break;
                }
                let (lane, started, waited) = (message.lane, Instant::now(), self.waited.get());
                let went_on = self.process(message, keys_ended).await;
                if measure {
                    work.push((lane, started.elapsed().saturating_sub(self.waited.get() - waited)));
                }
                if !went_on {
                    break; // a key pause ended: what it held may now come before the rest
                }
            }
            // Must happen before the next read, or those messages would be read again as pending.
            self.settle_link().await;
            self.flush().await;
            if !work.is_empty() {
                // Saving the batch is work too: shared evenly among its messages.
                let all = began.elapsed().saturating_sub(self.waited.get() - waited);
                let shared = all.saturating_sub(work.iter().map(|w| w.1).sum()) / work.len() as u32;
                work.iter_mut().for_each(|w| w.1 += shared);
                self.lanes.add_work(self.index, &work);
            }
        }
        self.settle_link().await;
        self.flush().await;
        self.lanes.gone(slot, self.index);
    }

    /// A Ductus link's answers for what this worker handed it, in the order sent: stored ones
    /// are done (sent), refused ones quarantined. At the first that failed (the receiver couldn't
    /// store it, the connection broke), that one message's failure is recorded (`retry`'s
    /// back-off, `max_attempts`); those after it were dropped by the receiver or never answered,
    /// and stay pending: the next read sends them again, from each lane's first, and the receiver
    /// acknowledges what it already has as a duplicate. The engine stopping leaves what's
    /// unanswered pending too.
    ///
    /// Held (the receiver paused the link: a drain, an operator's planned pause) isn't a failure:
    /// nothing is recorded, and the worker waits for the receiver to take messages again (at
    /// most the back-off, so a receiver that went away while paused is tried again).
    async fn settle_link(&mut self) {
        let mut failure: Option<(MessageRef, i32, Fault)> = None;
        let mut held: Option<String> = None;
        let mut failed = None; // the failed one's trace
        for mut f in std::mem::take(&mut self.in_flight) {
            let answer = tokio::select! {
                answer = &mut f.answer => answer.unwrap_or(crate::link::Answer::Failed(Fault::plain("the link's connection ended"))),
                _ = self.stop.cancelled() => break,
            };
            let unsettled = failure.is_some() || held.is_some();
            self.trace = f.trace.take();
            match &answer {
                crate::link::Answer::Stored => self.step("send", f.sent.elapsed(), None),
                crate::link::Answer::Refused(e) => self.step("send", f.sent.elapsed(), Some(e)),
                crate::link::Answer::Failed(e) if !unsettled => self.step("send", f.sent.elapsed(), Some(e)),
                _ => {}
            }
            match answer {
                crate::link::Answer::Stored => {
                    self.stats.send.observe(f.sent.elapsed());
                    self.sent(f.reference);
                    self.stats.outage.delivered();
                    self.link_backoff = self.retry.initial_backoff;
                    self.done(Done::sent(f.reference, f.output)).await;
                }
                crate::link::Answer::Refused(error) => {
                    tracing::warn!(interface = %self.config.name, destination = %self.destination, id = f.reference.id, error = %self.said(&error), "destination rejected; quarantined");
                    self.quarantine(f.reference, &error).await;
                }
                crate::link::Answer::Failed(error) if !unsettled => {
                    failed = self.trace.take();
                    failure = Some((f.reference, f.attempts, error));
                }
                crate::link::Answer::Held(why) if !unsettled => held = Some(why),
                crate::link::Answer::Failed(_) | crate::link::Answer::Held(_) => {}
            }
        }
        if let Some(why) = held {
            let backoff = self.link_backoff;
            tracing::info!(interface = %self.config.name, destination = %self.destination, %why, "delivery held by the receiver; trying again when it resumes (at most {backoff:?})");
            self.flush().await;
            self.link_backoff = (backoff * 2).min(self.retry.max_backoff);
            if let Some(link) = self.link.clone() {
                tokio::select! {
                    _ = link.taking(backoff) => {}
                    _ = self.stop.cancelled() => {}
                }
            }
            return;
        }
        let Some((reference, attempts, error)) = failure else { return };
        self.trace = failed;
        let now = Instant::now();
        self.stats.outage.failed(now);
        let attempts = self.record_failure(reference, &error).await.unwrap_or(attempts + 1);
        if self.retry.max_attempts.is_some_and(|max| attempts as u32 >= max) {
            let error = error.after(&format!("gave up after {attempts} attempts: "));
            tracing::warn!(interface = %self.config.name, destination = %self.destination, id = reference.id, error = %self.said(&error), "quarantined");
            return self.quarantine(reference, &error).await;
        }
        if self.hold_after.is_some_and(|hold| self.stats.outage.stuck_for(now).is_some_and(|s| s >= hold)) {
            self.flush().await;
            return self.hold(&error).await; // the next read waits for the resume
        }
        let backoff = self.link_backoff;
        tracing::warn!(interface = %self.config.name, destination = %self.destination, id = reference.id, attempts, error = %self.said(&error), "delivery failed; retrying in {backoff:?}");
        self.flush().await; // don't hold delivered statuses through a long outage
        self.link_backoff = (backoff * 2).min(self.retry.max_backoff);
        self.wait(backoff).await;
    }

    /// Nothing to read: wait for a message stored in this slot's lanes, a held lane opening
    /// (`opened`, while lanes change), the engine's queue check finding work another process
    /// wrote (`queue_check.rs`: no timer per worker, since 0.8.4), or the engine stopping.
    async fn idle(&self, opened: &mut Option<watch::Receiver<u64>>, share: &mut watch::Receiver<u64>) {
        let opening = async {
            match opened {
                // The sender lives as long as the lanes, which this worker holds.
                Some(rx) => {
                    let _ = rx.changed().await;
                }
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = self.wake.get(self.slot, self.index).notified() => {}
            _ = opening => {}
            _ = share.changed() => {}
            _ = self.stop.cancelled() => {}
        }
    }

    /// Wait `delay` (a retry's back-off, a rate limit), unless the engine stops meanwhile: then
    /// `false`, and the message in hand stays pending (taken again at the next start). Also
    /// `false` when a lane of this worker's slot moves to another member of the cluster (1.2.3):
    /// the message stays pending (its attempt recorded) and the worker saves and lets the lane go,
    /// so a receiver that's down doesn't hold the move, and with it the lane's other destinations.
    async fn wait(&self, delay: Duration) -> bool {
        let (slot, mut share) = (self.slot as u32, self.lanes.watch_share());
        let asked = async {
            while !self.lanes.asked(slot, self.index) {
                if share.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            }
        };
        let began = Instant::now();
        let went_on = tokio::select! {
            _ = tokio::time::sleep(delay) => !self.stop.is_cancelled(),
            _ = self.stop.cancelled() => false,
            _ = asked => false,
        };
        self.waited.set(self.waited.get() + began.elapsed());
        went_on
    }

    /// Check the message's key against the destination's key pauses, then handle it. False: a
    /// key pause ended since the lanes were read (`keys_ended` then), and the message is left
    /// pending: the resume may have put the key's earlier messages back ahead of it, so the
    /// worker reads its lanes again before sending anything.
    async fn process(&mut self, message: Pending, keys_ended: u64) -> bool {
        match self.pause.check_key(message.ordering_key.as_deref(), keys_ended) {
            KeyCheck::Go => {}
            KeyCheck::Ended => return false,
            KeyCheck::Quarantine(reason) => {
                let reference = message.reference();
                // The key (usually an MRN) and the reason (which may name the patient) stay with
                // the message: the log, health summaries and alerts say only that a key was paused.
                let plain = "its key is paused to quarantine its messages";
                tracing::info!(interface = %self.config.name, destination = %self.destination, id = reference.id, "quarantined: {plain}");
                self.quarantine(reference, &Fault::quoting(plain, reason)).await;
                return true;
            }
            KeyCheck::Hold => {
                let key = message.ordering_key.clone().unwrap_or_default();
                let (destination, reference, held_key) = (self.destination_id, message.reference(), key.clone());
                let hold =
                    move |store: Store| async move { store.hold_for_key(destination, &held_key, reference).await };
                return match self.db(hold).await {
                    Ok(true) => {
                        tracing::debug!(interface = %self.config.name, destination = %self.destination, id = reference.id, "held: its key is paused");
                        true
                    }
                    // Resumed meanwhile (here, by another engine, or at its `until`): no longer
                    // paused here either, and the lanes are read again.
                    Ok(false) => {
                        self.pause.key_resumed(&key);
                        false
                    }
                    Err(e) => {
                        tracing::error!(interface = %self.config.name, destination = %self.destination, id = reference.id, error = %e, "holding a message for its paused key failed; trying again");
                        self.wait(DB_RETRY).await;
                        false
                    }
                };
            }
        }
        self.doing.at(crate::stall::Step::Handling, message.id);
        self.handle(message).await;
        self.doing.at(crate::stall::Step::Idle, 0);
        true
    }

    /// Handle one message to completion for this destination. Blocks this worker's lanes until
    /// the message is delivered, filtered or quarantined: that's the price of ordering.
    async fn handle(&mut self, message: Pending) {
        let reference = message.reference();
        if message.attempts == 0 && message.resends == 0 {
            let waited = chrono::Utc::now() - message.received_at;
            self.stats.wait.observe(waited.to_std().unwrap_or_default());
        }
        let link_id = (message.lane, message.resends);
        let signs = self.link.as_ref().is_some_and(|l| l.signer().is_some());
        self.received = signs.then(|| crate::provenance::sha256(&message.payload));
        self.trace = self.stats.traces.as_ref().and_then(|t| t.delivery(&message, self.destination_id));
        let input = String::from_utf8_lossy(&message.payload);
        let meta = meta(reference, &self.destination, message.origin);
        // `when:` first: a message it doesn't let through never reaches the code.
        if let Some(reason) = self.when.as_ref().and_then(|w| w.refuses_text(&self.config.format, &input)) {
            stats::add(&self.stats.filtered);
            self.traced("filtered", None);
            return self.done(Done::with(reference, Status::Filtered, Some(&reason))).await;
        }
        let mut attempts = message.attempts;
        let mut backoff = self.retry.initial_backoff;
        loop {
            let began = std::time::Instant::now();
            let result = match &self.script {
                None => None,
                Some(script) => Some(self.transformed(script, &input, &meta).await),
            };
            let outcome = Outcome::of(&input, result, self.config.project_root());
            if self.trace.is_some() && self.script.is_some() {
                let took = began.elapsed();
                match &outcome {
                    Outcome::Quarantine(fault) | Outcome::Retry(fault) => self.step("transform", took, Some(fault)),
                    Outcome::Runaway(r) => self.step("transform", took, Some(&Fault::plain(r.to_string()))),
                    _ => self.step("transform", took, None),
                }
            }

            match &outcome {
                Outcome::Runaway(runaway) => ran_away(&self.config.name, &self.health, runaway),
                Outcome::Retry(_) => {} // didn't finish: says nothing about the code
                _ => self.health.ran(),
            }
            return match outcome {
                Outcome::Runaway(runaway) => {
                    let error = Fault::plain(format!("transform {runaway}"));
                    self.quarantine(reference, &error).await
                }
                Outcome::Filter(reason) => {
                    stats::add(&self.stats.filtered);
                    self.traced("filtered", None);
                    self.done(Done::with(reference, Status::Filtered, reason.as_deref())).await
                }
                Outcome::Quarantine(error) => {
                    tracing::warn!(interface = %self.config.name, destination = %self.destination, id = reference.id, error = %self.said(&error), "quarantined");
                    self.quarantine(reference, &error).await
                }
                Outcome::Deliver(output) => self.deliver(reference, attempts, output.into_bytes(), link_id).await,
                Outcome::Retry(error) => {
                    // Keep this lane's order: the message stays first in line until it succeeds.
                    attempts = self.record_failure(reference, &error).await.unwrap_or(attempts + 1);
                    tracing::warn!(interface = %self.config.name, destination = %self.destination, id = reference.id, attempts, error = %self.said(&error), "temporary failure; retrying in {backoff:?}");
                    self.flush().await;
                    if !self.wait(backoff).await || !self.hold_while_paused().await {
                        return;
                    }
                    backoff = (backoff * 2).min(self.retry.max_backoff);
                    continue;
                }
            };
        }
    }

    /// Run the destination's function, timing it.
    async fn transformed(&self, script: &Script, input: &str, meta: &str) -> Result<Option<String>> {
        let started = std::time::Instant::now();
        let before = self.doing.step(crate::stall::Step::Code);
        let result = script.transform(input, Some(meta)).await;
        self.doing.step(before);
        self.stats.transform.observe(started.elapsed());
        result
    }

    /// Count a message delivered (or routed), and how long it took since it was received.
    fn sent(&mut self, reference: MessageRef) {
        self.traced("sent", None);
        stats::add(&self.stats.sent);
        self.stats.last_sent.now();
        let waited = chrono::Utc::now() - reference.received_at;
        self.stats.latency.observe(waited.to_std().unwrap_or_default());
    }

    /// A step of the message in hand ended, when it's traced.
    fn step(&self, name: &str, took: Duration, fault: Option<&Fault>) {
        if let (Some(traces), Some(trace)) = (&self.stats.traces, &self.trace) {
            traces.step(trace, name, took, fault);
        }
    }

    /// The message in hand is done here, when it's traced.
    fn traced(&mut self, outcome: &str, fault: Option<&Fault>) {
        if let (Some(traces), Some(trace)) = (&self.stats.traces, self.trace.take()) {
            traces.done(trace, &self.config.name, &self.destination, outcome, fault);
        }
    }

    /// `link_id`: the message's lane and resend count, for a Ductus link.
    async fn deliver(&mut self, reference: MessageRef, mut attempts: i32, payload: Vec<u8>, link_id: (i32, i32)) {
        if let Some(limiter) = self.limiter.clone() {
            loop {
                match limiter.acquire(std::time::Instant::now()) {
                    Decision::Proceed => break,
                    Decision::Wait(delay) => {
                        self.flush().await;
                        if !self.wait(delay).await {
                            return;
                        }
                    }
                    Decision::Drop => {
                        stats::add(&self.stats.filtered);
                        self.traced("filtered", None);
                        let dropped = Done::with(reference, Status::Filtered, Some("dropped: over rate limit"));
                        return self.done(dropped).await;
                    }
                }
            }
        }
        if let Some(link) = self.link.clone() {
            if !self.hold_while_paused().await {
                return;
            }
            // Handed to the link's connection; its answer is taken at `settle_link`, before the
            // next read. Meanwhile this worker goes on with the next message.
            let signs = link.signer().is_some();
            let (origin, steps) = loop {
                match self.journey_began(reference.id, signs).await {
                    Ok(began) => break began,
                    // Signed without them, it would say the message began here.
                    Err(e) if signs => {
                        tracing::error!(interface = %self.config.name, destination = %self.destination, id = reference.id, error = %format!("{e:#}"), "reading what the engines before signed; trying again");
                        if !self.wait(DB_RETRY).await {
                            return;
                        }
                    }
                    // For people, not delivery: the message goes on without it.
                    Err(e) => {
                        tracing::warn!(message = reference.id, error = %format!("{e:#}"), "reading where a relayed message came from");
                        break (None, Vec::new());
                    }
                }
            };
            let provenance = match self.signed(reference, link_id.1, &payload, steps) {
                Ok(p) => p,
                Err(why) => {
                    let why = Fault::plain(format!("couldn't sign it for the link: {why:#}"));
                    return self.quarantine(reference, &why).await;
                }
            };
            let meta = ductus_link::Meta {
                interface: Some(self.config.name.clone()),
                origin,
                provenance,
                trace: self.trace.as_ref().map(crate::traces::Delivery::traceparent),
                ..Default::default()
            };
            let message = ductus_link::Message {
                id: reference.id as u64,
                lane: link_id.0 as u32,
                resend: link_id.1 as u32,
                received_at: reference.received_at.timestamp_micros(),
                meta,
                payload: payload.clone().into(),
            };
            let answer = link.send(message).await;
            let output = self.save_output.then_some(payload);
            let (trace, sent) = (self.trace.take(), std::time::Instant::now());
            self.in_flight.push(InFlight { reference, attempts, output, answer, sent, trace });
            return;
        }
        if self.sender.is_none() {
            if !self.hold_while_paused().await {
                return;
            }
            // A route: stored in the target interface with the next flush, in the same
            // transaction as this status.
            let output = self.save_output.then(|| payload.clone());
            self.routed.push(Routed { payload, origin: reference.id });
            self.routed_since.get_or_insert_with(std::time::Instant::now);
            self.sent(reference);
            return self.done(Done::sent(reference, output)).await;
        }
        let retry = self.retry.clone();
        let mut backoff = retry.initial_backoff;
        loop {
            // Paused or stopping meanwhile (while its function ran, a rate-limit wait, a retry's
            // back-off), or held by `hold_after`.
            if !self.hold_while_paused().await {
                return;
            }
            // The receiver, or its fallback while it's down (1.2.8, `fallback::Outage`).
            let after = self.fallback.as_ref().map(|f| f.after);
            let route = self.stats.outage.route(after, &retry, Instant::now());
            let to_fallback = route == Route::Fallback;
            let sender = match (route, self.fallback.as_mut()) {
                (Route::Fallback, Some(f)) => &mut f.sender,
                _ => self.sender.as_mut().expect("not a route"),
            };
            let started = std::time::Instant::now();
            let before = self.doing.step(crate::stall::Step::Sending);
            let result = sender.send(reference.id, &payload).await;
            self.doing.step(before);
            // A failure there is the fallback's: said so wherever it's shown.
            let result = match result {
                Err(SendError::Permanent(e)) if to_fallback => Err(SendError::Permanent(e.after("fallback: "))),
                Err(SendError::Transient(e)) if to_fallback => Err(SendError::Transient(e.after("fallback: "))),
                other => other,
            };
            if self.trace.is_some() {
                let fault = match &result {
                    Ok(()) => None,
                    Err(SendError::Permanent(e) | SendError::Transient(e)) => Some(e),
                };
                self.step(if to_fallback { "send to fallback" } else { "send" }, started.elapsed(), fault);
            }
            match result {
                Ok(()) => {
                    self.stats.send.observe(started.elapsed());
                    self.sent(reference);
                    let output = self.save_output.then_some(payload);
                    let done = Done::sent(reference, output);
                    let done = match to_fallback {
                        false => {
                            self.stats.outage.delivered();
                            done
                        }
                        true => {
                            self.stats.outage.fallback_delivered();
                            stats::add(&self.stats.to_fallback);
                            done.to_fallback()
                        }
                    };
                    return self.done(done).await;
                }
                Err(SendError::Permanent(error)) => {
                    tracing::warn!(interface = %self.config.name, destination = %self.destination, id = reference.id, error = %self.said(&error), "destination rejected; quarantined");
                    return self.quarantine(reference, &error).await;
                }
                Err(SendError::Transient(error)) => {
                    let now = Instant::now();
                    match to_fallback {
                        false => self.stats.outage.failed(now),
                        true => self.stats.outage.fallback_failed(now),
                    }
                    attempts = self.record_failure(reference, &error).await.unwrap_or(attempts + 1);
                    if retry.max_attempts.is_some_and(|max| attempts as u32 >= max) {
                        let error = error.after(&format!("gave up after {attempts} attempts: "));
                        tracing::warn!(interface = %self.config.name, destination = %self.destination, id = reference.id, error = %self.said(&error), "quarantined");
                        return self.quarantine(reference, &error).await;
                    }
                    if self.hold_after.is_some_and(|hold| self.stats.outage.stuck_for(now).is_some_and(|s| s >= hold)) {
                        self.hold(&error).await;
                        continue; // waits for the resume
                    }
                    // The receiver failed and its messages go to the fallback now: this one too,
                    // at once (a down receiver costs one try per back-off, not one per message).
                    if !to_fallback && self.fallback.as_ref().is_some_and(|f| self.stats.outage.past(f.after, now)) {
                        tracing::warn!(interface = %self.config.name, destination = %self.destination, id = reference.id, attempts, error = %self.said(&error), "delivery failed; sending to the fallback");
                        continue;
                    }
                    tracing::warn!(interface = %self.config.name, destination = %self.destination, id = reference.id, attempts, error = %self.said(&error), "delivery failed; retrying in {backoff:?}");
                    self.flush().await; // don't hold delivered statuses through a long outage
                    if !self.wait(backoff).await {
                        return;
                    }
                    backoff = (backoff * 2).min(retry.max_backoff);
                }
            }
        }
    }

    /// `hold_after` (1.2.8): nothing was delivered for that long while sends failed, so the
    /// destination pauses itself as a person's pause would (saved first, recorded in the audit
    /// log as the engine's, told to the cluster's other members): its messages wait, and nothing
    /// is retried, until someone resumes it. If the pause can't be saved, it's tried again at the
    /// next failure; meanwhile the message is retried as usual.
    async fn hold(&mut self, error: &Fault) {
        let Some(hold) = self.hold_after else { return };
        let reason = format!(
            "held by the engine: nothing delivered for {} (`hold_after`); last error: {}; resume it once the receiver is back",
            ductus_core::monitor::human(hold),
            error.for_everyone()
        );
        let (destination, by) = (self.destination_id, crate::fallback::HELD_BY);
        let subject = format!("{}/{}", self.config.name, self.destination);
        let (interface, said) = (self.config.name.clone(), reason.clone());
        let saved = self
            .db(move |store| async move {
                let audit = ductus_store::Audit::new(ductus_store::By::engine(), "destination.pause")
                    .subject(&subject)
                    .interface(&interface)
                    .detail(serde_json::json!({ "reason": said, "hold_after": hold.as_secs() }));
                store.record(&audit).await?;
                store.pause(destination, by, Some(&said)).await
            })
            .await;
        match saved {
            Ok(row) => {
                self.stats.outage.held();
                self.pause.set(row);
                self.pause.tell(&self.store).await;
                tracing::warn!(interface = %self.config.name, destination = %self.destination, "{reason}");
            }
            Err(e) => {
                tracing::error!(interface = %self.config.name, destination = %self.destination, error = %format!("{e:#}"), "holding the destination (`hold_after`) failed; retrying the message meanwhile");
            }
        }
    }

    /// While the destination is paused: save what's done, then wait until it's resumed. A send
    /// already under way finishes; nothing new starts, and nothing is retried. `false` once the
    /// engine is stopping (paused or not): the message in hand stays pending.
    /// The same while the engine doesn't hold its interfaces (its lock connection was lost): a
    /// send under way finishes, and what was sent is saved before waiting.
    async fn hold_while_paused(&mut self) -> bool {
        let began = Instant::now();
        let held = self.until_resumed_and_held().await;
        self.waited.set(self.waited.get() + began.elapsed());
        held
    }

    async fn until_resumed_and_held(&mut self) -> bool {
        loop {
            if self.stop.is_cancelled() {
                return false;
            }
            if self.pause.is_paused() {
                self.flush().await;
                tracing::info!(interface = %self.config.name, destination = %self.destination, slot = self.slot, "paused: waiting to be resumed");
                // Nothing in hand while paused: a cluster's lane moving away needn't wait for the
                // resume (1.2.3); looked at again whenever this member's lanes change.
                let mut share = self.lanes.watch_share();
                loop {
                    self.lanes.holding_nothing(self.slot as u32, self.index);
                    tokio::select! {
                        _ = self.pause.until_resumed() => {
                            tracing::info!(interface = %self.config.name, destination = %self.destination, slot = self.slot, "resumed");
                        }
                        _ = self.stop.cancelled() => {}
                        _ = share.changed() => continue,
                    }
                    break;
                }
            } else if !self.ownership.is_held() {
                self.flush().await;
                tokio::select! {
                    _ = self.ownership.until_held() => {}
                    _ = self.stop.cancelled() => {}
                }
            } else {
                return true;
            }
        }
    }

    /// Run a store call on the main runtime. Connections are pooled and shared with intake,
    /// and a connection's socket is served by the runtime that opened it: one opened on this
    /// thread would hold up intake's commits (and so the senders' ACKs) whenever this thread
    /// is busy in JavaScript.
    async fn db<T, F>(&self, call: impl FnOnce(Store) -> F) -> Result<T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let before = self.doing.step(crate::stall::Step::Database);
        let result = self.io.spawn(call(self.store.clone())).await;
        self.doing.step(before);
        result.context("database task failed")?
    }

    /// A failure as the engine's log says it.
    fn said<'f>(&self, fault: &'f Fault) -> &'f str {
        fault.logged(&self.consoles, &self.config.name)
    }

    async fn record_failure(&self, reference: MessageRef, fault: &Fault) -> Option<i32> {
        stats::add(&self.stats.retries);
        self.stats.failed(fault);
        let (error, destination) = (fault.full().to_string(), self.destination_id);
        match self.db(|store| async move { store.record_failure(reference, destination, &error).await }).await {
            Ok(attempts) => Some(attempts),
            Err(e) => {
                tracing::error!(interface = %self.config.name, destination = %self.destination, error = %e, "recording failure failed");
                None
            }
        }
    }

    /// A message is done for this destination (sent or filtered): saved with the next flush.
    /// If the engine stops before then, it's processed again: the same result, or a re-send.
    async fn done(&mut self, done: Done) {
        self.done.push(done);
        if self.done.len() >= FLUSH || self.routed_since.is_some_and(|t| t.elapsed() >= ROUTE_LINGER) {
            self.flush().await;
        }
    }

    /// The code version deciding here, to save with each decision. The first time, it waits until
    /// the start has saved the versions (`deployment::save`: milliseconds after the code loaded, or
    /// longer the first time a project's files are stored); a message waiting at start can be
    /// decided before that, but not saved.
    async fn code_version(&mut self) -> Option<i32> {
        if let Some(known) = self.code_version {
            return known;
        }
        let id = self.decided.id(&self.config.name).await;
        self.code_version = Some(id);
        id
    }

    async fn flush(&mut self) {
        if self.done.is_empty() {
            return;
        }
        let version = self.code_version().await;
        for done in &mut self.done {
            done.code_version = version;
        }
        let flush = || {
            let (done, destination) = (self.done.clone(), self.destination_id);
            let (route, routed) = (self.route.clone(), self.routed.clone());
            self.db(move |store| async move {
                match route {
                    Some(target) => target.accept_routed(destination, &done, &routed).await,
                    None => store.finish(destination, &done).await,
                }
            })
        };
        while let Err(e) = flush().await {
            if ductus_store::fenced(&e) {
                // Another engine runs this interface now: these stay pending for it to send.
                self.fence(&e);
                break;
            }
            tracing::error!(interface = %self.config.name, destination = %self.destination, error = %format!("{e:#}"), "saving statuses failed; retrying");
            tokio::time::sleep(DB_RETRY).await;
        }
        self.done.clear();
        self.routed.clear();
        self.routed_since = None;
    }

    /// Quarantine a message now (someone should see it at once), for `fault`. Retries until
    /// the database accepts it: if we gave up here, the message would be processed again after
    /// a restart.
    async fn quarantine(&mut self, reference: MessageRef, fault: &Fault) {
        stats::add(&self.stats.quarantined);
        self.traced("quarantined", Some(fault));
        self.stats.failed(fault);
        let version = self.code_version().await;
        let save = || {
            let (done, destination) =
                (Done::with(reference, Status::Quarantined, Some(fault.full())).by(version), self.destination_id);
            self.db(move |store| async move { store.finish(destination, &[done]).await })
        };
        while let Err(e) = save().await {
            if ductus_store::fenced(&e) {
                self.fence(&e);
                break;
            }
            tracing::error!(interface = %self.config.name, destination = %self.destination, id = reference.id, error = %e, "saving status failed; retrying");
            tokio::time::sleep(DB_RETRY).await;
        }
    }

    /// A status save met the fence: another engine took this interface over while this one was
    /// cut off. Every worker pauses and the engine stops (`Ownership::fenced`).
    fn fence(&self, e: &anyhow::Error) {
        let why = format!(
            "another engine took over interface {} while this engine was cut off from the database (the fence: {}); \
             stopping. What this engine sent and didn't record stays pending, and the engine running it now sends it",
            self.config.name,
            e.root_cause()
        );
        self.ownership.fenced(why);
    }
}

/// A destination function's second argument (JSON): the message's id, when it was received, the
/// destination, and the message it was routed from.
pub(crate) fn meta(message: MessageRef, destination: &str, origin: Option<i64>) -> String {
    let mut meta = serde_json::json!({
        "id": message.id,
        "receivedAt": message.received_at.to_rfc3339(),
        "destination": destination,
    });
    if let Some(origin) = origin {
        meta["origin"] = origin.into();
    }
    meta.to_string()
}

/// Record that an interface's code ran away; say so loudly if that stops the interface.
fn ran_away(interface: &str, health: &Health, runaway: &Runaway) {
    tracing::error!(%interface, error = %runaway, "runaway script stopped");
    if let Some(reason) = health.runaway(runaway) {
        tracing::error!(%interface, %reason, "{}", crate::events::INTERFACE_STOPPED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A respond-mode interface's job, from `dir`'s interface.yaml.
    fn respond_job(dir: &Path, requests: Option<Requests>) -> Job {
        let config = Arc::new(InterfaceConfig::load(dir).unwrap());
        Job {
            slot: 0,
            wake: Arc::new(crate::Wake::new(1, 0)),
            requests,
            health: Default::default(),
            outlets: Vec::new(),
            stats: Arc::new(InterfaceStats::new(&config.name)),
            ownership: Arc::new(crate::ownership::Ownership::new(true)),
            waiting: Default::default(),
            decided: crate::deployment::Decided::channel().1,
            lanes: Arc::new(Lanes::new(crate::lanes::Layout::single(1, "x"), 1, 1)),
            generation: 0,
            config,
        }
    }

    /// One release's copy of the interface `api` (respond mode) answering `{ "v": <v> }`, or with
    /// `code` as its transform.ts.
    fn release(root: &Path, id: &str, code: &str) -> std::path::PathBuf {
        let dir = root.join(id).join("interfaces/api");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("interface.yaml"),
            "name: api\nsource: { http: { port: 1, path: /p, mode: respond } }\nformat: json\nscript: transform.ts\n",
        )
        .unwrap();
        std::fs::write(dir.join("transform.ts"), code).unwrap();
        dir
    }

    /// `Command::Replace` on a running thread: the new code answers the requests from then on
    /// (those waiting too), a request in flight finishes on the old code, and code that doesn't
    /// load is refused with the old code still answering.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_interface_s_code_is_replaced_on_a_running_thread() {
        let Ok(url) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
        let store = Store::connect(&url, 2).await.unwrap();
        let root = tempfile::tempdir().unwrap();
        // A receiver that answers after 300 ms: the old code's request is in flight meanwhile.
        let slow_server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = slow_server.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            while let Ok((mut socket, _)) = slow_server.accept().await {
                tokio::spawn(async move {
                    let _ = socket.read(&mut [0; 4096]).await;
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    let _ =
                        socket.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").await;
                });
            }
        });
        let answer = |v: &str| format!("export function transform() {{ return {{ v: \"{v}\" }}; }}\n");
        let slow = format!(
            "import {{ fetch }} from \"@ductus/sdk\";\nexport async function transform() {{\n  await fetch(\"http://127.0.0.1:{port}/\");\n  return {{ v: \"slow one\" }};\n}}\n"
        );
        let (one, two) = (release(root.path(), "r1", &slow), release(root.path(), "r2", &answer("two")));
        let broken = release(root.path(), "r3", "export function transform() { return {; }\n");

        let (calls, requests) = mpsc::channel(16);
        let (ready, readied) = std::sync::mpsc::channel();
        let (commands, received) = mpsc::unbounded_channel();
        let stop = CancellationToken::new();
        let env = ductus_core::Environment::with_variables("dev", &[]);
        let shared = crate::services::SharedServices::new(env, &Default::default(), &Default::default()).unwrap();
        let services = EngineServices::new(Arc::new(shared), Default::default());
        let thread = spawn_thread(
            "test".into(),
            vec![respond_job(&one, Some(requests))],
            store,
            services,
            64,
            ready,
            stop.clone(),
            None,
            received,
            None,
        )
        .unwrap();
        let (name, loaded) = tokio::task::spawn_blocking(move || readied.recv().unwrap()).await.unwrap();
        assert_eq!(name, "api");
        assert!(loaded.unwrap().iter().any(|f| f.path.ends_with("r1/interfaces/api/transform.ts")));

        let call = |calls: &mpsc::Sender<HttpCall>| {
            let (reply, replied) = tokio::sync::oneshot::channel();
            let envelope = r#"{"method":"GET","path":"/p","params":{},"query":{},"headers":{},"body":""}"#;
            let calls = calls.clone();
            async move {
                calls.send(HttpCall { envelope: envelope.into(), traceparent: None, reply }).await.unwrap();
                replied.await.unwrap().unwrap()
            }
        };
        let replace = |dir: &Path| {
            let (answer, answered) = tokio::sync::oneshot::channel();
            let jobs = vec![respond_job(dir, None)];
            commands.send(Command::Replace { interface: "api".into(), jobs, answer, handed: None }).ok().unwrap();
            answered
        };

        // A request in flight on the old code while the new loads.
        let in_flight = tokio::spawn(call(&calls));
        tokio::time::sleep(Duration::from_millis(50)).await;
        let files = replace(&two).await.unwrap().unwrap();
        assert!(files.iter().any(|f| f.path.ends_with("r2/interfaces/api/transform.ts")), "{files:?}");
        assert!(in_flight.await.unwrap().contains("slow one"));
        assert!(call(&calls).await.contains("two"));

        // Code that doesn't load: refused, saying so; the running code goes on.
        let error = format!("{:#}", replace(&broken).await.unwrap().unwrap_err());
        assert!(error.contains("loading `api`'s new code (its running code goes on)"), "{error}");
        assert!(call(&calls).await.contains("two"));

        stop.cancel();
        drop(calls); // the HTTP server's side: its responder ends once it's gone
        tokio::task::spawn_blocking(move || thread.join().unwrap()).await.unwrap();
    }

    /// A renewal at the thread level (`in_place::Kept::renew` drives it): a thread whose replaced
    /// code passes its budget asks once a replace is done, not before; a new, empty thread loads
    /// the interface's code and holds it; the old thread stops it and hands over its requests; the
    /// new one starts it and answers them; the old thread, hosting nothing and no longer
    /// commanded, ends (its isolate with it).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_thread_past_its_budget_asks_and_a_new_one_takes_its_interface_over() {
        let Ok(url) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
        let store = Store::connect(&url, 2).await.unwrap();
        let root = tempfile::tempdir().unwrap();
        let answer = |v: &str| format!("export function transform() {{ return {{ v: \"{v}\" }}; }}\n");
        let (one, two) = (release(root.path(), "r1", &answer("one")), release(root.path(), "r2", &answer("two")));
        let env = ductus_core::Environment::with_variables("dev", &[]);
        let shared = crate::services::SharedServices::new(env, &Default::default(), &Default::default()).unwrap();
        let services = EngineServices::new(Arc::new(shared), Default::default());
        let stop = CancellationToken::new();
        let (renew, mut asked) = mpsc::unbounded_channel();
        // A thread with no jobs yet: `Load` gives it its first, as a renewal's new thread.
        let thread = |name: &str| {
            let (commands, received) = mpsc::unbounded_channel();
            let budget = Budget { bytes: LOAD_COST + 1, renew: renew.clone(), me: commands.downgrade() };
            let (ready, _) = std::sync::mpsc::channel();
            let handle = spawn_thread(
                name.into(),
                Vec::new(),
                store.clone(),
                services.clone(),
                64,
                ready,
                stop.clone(),
                None,
                received,
                Some(budget),
            )
            .unwrap();
            (commands, handle)
        };
        let call = |calls: &mpsc::Sender<HttpCall>| {
            let (reply, replied) = tokio::sync::oneshot::channel();
            let envelope = r#"{"method":"GET","path":"/p","params":{},"query":{},"headers":{},"body":""}"#;
            let calls = calls.clone();
            async move {
                calls.send(HttpCall { envelope: envelope.into(), traceparent: None, reply }).await.unwrap();
                replied.await.unwrap().unwrap()
            }
        };
        let load = |commands: &mpsc::UnboundedSender<Command>, dir: &Path, requests| {
            let (answer, answered) = tokio::sync::oneshot::channel();
            let jobs = vec![respond_job(dir, requests)];
            commands.send(Command::Load { interface: "api".into(), jobs, answer }).ok().unwrap();
            answered
        };
        let start = |commands: &mpsc::UnboundedSender<Command>, requests| {
            let (answer, answered) = tokio::sync::oneshot::channel();
            commands.send(Command::Start { interface: "api".into(), requests, answer }).ok().unwrap();
            answered
        };

        let isolates = services.isolates();
        let (old, old_handle) = thread("pool-0");
        let (calls, requests) = mpsc::channel(16);
        load(&old, &one, Some(requests)).await.unwrap().unwrap();
        let watched: Vec<_> = isolates.read().into_iter().map(|i| (i.thread, i.interface)).collect();
        assert_eq!(watched, [("pool-0".to_string(), None)], "its isolate is watched once it's made");
        assert!(isolates.running("api").is_empty(), "loaded, held: it doesn't run there yet");
        assert!(start(&old, None).await.unwrap(), "it held what it loaded");
        assert_eq!(isolates.read()[0].hosts, ["api"], "started: it runs there");
        assert!(!start(&old, None).await.unwrap(), "and holds it no more");
        assert!(call(&calls).await.contains("one"));
        assert!(asked.try_recv().is_err(), "nothing replaced yet: it doesn't ask");

        // A replace supersedes the first load (its 14 KB alone pass the budget): it asks.
        let (answer, answered) = tokio::sync::oneshot::channel();
        let jobs = vec![respond_job(&two, None)];
        old.send(Command::Replace { interface: "api".into(), jobs, answer, handed: None }).ok().unwrap();
        answered.await.unwrap().unwrap();
        assert!(call(&calls).await.contains("two"));
        let renewal = asked.recv().await.unwrap();
        assert_eq!(renewal.thread, "pool-0");
        assert!(renewal.superseded > LOAD_COST, "{}", renewal.superseded);
        assert!(renewal.commands.upgrade().unwrap().same_channel(&old), "it names itself");

        // The renewal: loaded on the new thread first, then stopped on the old, started on the new.
        let (new, new_handle) = thread("pool-0");
        load(&new, &two, None).await.unwrap().unwrap();
        assert!(
            isolates.running("api").is_empty(),
            "the newer thread, given while both live, holds it but doesn't run it yet"
        );
        let (handed, handing) = tokio::sync::oneshot::channel();
        let (answer, answered) = tokio::sync::oneshot::channel();
        old.send(Command::Replace { interface: "api".into(), jobs: Vec::new(), answer, handed: Some(handed) })
            .ok()
            .unwrap();
        answered.await.unwrap().unwrap();
        let requests = handing.await.unwrap();
        assert!(start(&new, Some(requests)).await.unwrap());
        assert!(call(&calls).await.contains("two"), "the new thread answers");
        assert_eq!(isolates.running("api").len(), 1, "and runs it");

        // The old thread hosts nothing: once no one can command it, it ends.
        drop((old, renewal));
        tokio::time::timeout(Duration::from_secs(10), tokio::task::spawn_blocking(move || old_handle.join().unwrap()))
            .await
            .expect("the old thread ends")
            .unwrap();
        assert!(call(&calls).await.contains("two"));
        assert_eq!(isolates.read().len(), 1, "the new thread's isolate alone: the old one ended");

        stop.cancel();
        drop((calls, new));
        tokio::task::spawn_blocking(move || new_handle.join().unwrap()).await.unwrap();
    }

    /// The reason a thrown error quarantines a message with names the `.ts` line it was thrown on
    /// (after type-only lines the JavaScript doesn't have), sync and async, relative to the
    /// project, without the engine's frames.
    #[test]
    fn a_thrown_error_s_quarantine_reason_names_the_ts_line() {
        let root = tempfile::tempdir().unwrap();
        let code = "type A = string;\ntype B = number;\n\nexport function transform(m: string) {\n  if (m) {\n    throw new Error(\"no PID\");\n  }\n  return m;\n}\nexport async function later(m: string) {\n  await Promise.resolve();\n  throw new Error(\"later\");\n}\n";
        let module = root.path().join("interfaces/adt/route.ts");
        std::fs::create_dir_all(module.parent().unwrap()).unwrap();
        std::fs::write(&module, code).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let _guard = rt.enter();
        let mut isolate = Isolate::host();
        let formats = ductus_script::DEFAULT_FORMATS;
        let function = |name| Some(Function { module: &module, name, formats });
        let (_, ids) = rt
            .block_on(isolate.add_functions(&[function("transform"), function("later")], Duration::from_secs(1)))
            .unwrap();
        let ids: Vec<_> = ids.into_iter().map(Option::unwrap).collect();
        let adt = "MSH|^~\\&|EPIC|HOSP|LAB|HOSP|20261101120000||ADT^A01|1|P|2.5\rPID|1||123^^^MRN\r";
        let mut reason =
            |id| match Outcome::of(adt, Some(rt.block_on(isolate.call_function(id, adt, None))), root.path()) {
                Outcome::Quarantine(reason) => reason,
                _ => panic!("not quarantined"),
            };
        assert_eq!(
            reason(ids[0]).full(),
            "transform failed: Error: no PID (interfaces/adt/route.ts:6:11)\n    at transform (interfaces/adt/route.ts:6:11)"
        );
        assert_eq!(
            reason(ids[1]).full(),
            "transform failed: Error: later (interfaces/adt/route.ts:12:9)\n    at later (interfaces/adt/route.ts:12:9)"
        );
        assert_eq!(reason(ids[0]).for_everyone(), "transform failed: Error at interfaces/adt/route.ts:6:11");
        assert_eq!(reason(ids[1]).for_everyone(), "transform failed: Error at interfaces/adt/route.ts:12:9");
    }
}
