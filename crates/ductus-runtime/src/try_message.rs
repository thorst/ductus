//! `ductus try` (0.7.2.2): one message through an interface's code, every destination, decided as
//! the engine would decide it now, sending nothing: "what would this message do?", and, with a
//! debugger, stepping through it.
//!
//! It is the replay's machinery for one message (`replay.rs`): the code on a thread of its own,
//! the clock pinned to when the message was received (now, for one from a file) and `Math.random`
//! seeded as the replay seeds it, lookups made read-only (`db().query`, GET), writes refused and
//! reported (`db().execute`, other `fetch()`es). Nothing is connected, stored or sent.

use crate::inspect::{Attach, Inspector, Target};
use crate::replay::{Calls, Decision, ReplayServices, decide, seed};
use crate::services::{EngineServices, SharedServices};
use crate::worker;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use ductus_core::{Environment, InterfaceConfig};
use ductus_script::Isolate;
use ductus_store::MessageRef;
use serde::Serialize;
use std::cell::RefCell;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

/// The message to try.
pub struct Message {
    /// Its id where it's stored (the code's `meta.id`); a message from a file has none (`0`).
    pub id: Option<i64>,
    /// When it was received: the code's clock (`new Date()`) and `meta.receivedAt`.
    pub received_at: DateTime<Utc>,
    /// Routed from another interface: that message's id (`meta.origin`).
    pub origin: Option<i64>,
    /// As received.
    pub payload: String,
    /// What each destination recorded for it then (a stored message).
    pub recorded: Vec<Recorded>,
}

/// What a destination recorded for a stored message.
#[derive(Debug, Clone, Serialize)]
pub struct Recorded {
    pub destination: String,
    /// `pending`, `sent`, `filtered` or `quarantined`.
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What was sent, when the destination keeps it (`save_output`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The code version that decided it (64 hex characters), when known (0.7.3.2 on).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_version: Option<String>,
}

pub struct Options {
    pub root: PathBuf,
    pub env: String,
    pub interface: String,
    pub message: Message,
    /// Only this destination's code (`--destination`); None: every destination.
    pub destination: Option<String>,
    /// Under a debugger listening here (loopback; `inspect::address`).
    pub inspect: Option<SocketAddr>,
    /// Told the debugger's WebSocket URL once it waits for one.
    pub waiting: Arc<dyn Fn(String) + Send + Sync>,
    /// Told when a debugger attaches and when the last one detaches.
    pub say: Arc<dyn Fn(Attach) + Send + Sync>,
}

/// What one destination's code decided.
#[derive(Debug, Clone, Serialize)]
pub struct Tried {
    pub destination: String,
    #[serde(flatten)]
    pub decision: Decision,
    /// The code looked something up (`db().query`, a GET): the answer is today's data.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub looked_up: bool,
    /// What its call wrote to `console`, a line each.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub console: String,
    /// What it recorded then, for a stored message.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recorded: Option<Recorded>,
}

/// The message through every destination, in the config's order.
#[derive(Debug, Clone, Serialize)]
pub struct Trial {
    pub interface: String,
    /// The code version tried (64 hex characters): what the project's files make now, as a start
    /// would compute it (`code`). None when it couldn't be computed (a file it loaded went away).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code_version: Option<String>,
    /// What the code wrote to `console` while its modules loaded.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub loading: String,
    pub destinations: Vec<Tried>,
    /// resources.yaml couldn't be loaded for this environment (a secret not set, say): the code
    /// ran without databases and APIs, and this says why.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub without_resources: Option<String>,
}

/// A message stored in `store`, with what each destination recorded for it then (refused when
/// it's another interface's).
pub async fn stored(store: &ductus_store::Store, id: i64, interface: &str) -> Result<Message> {
    let (row, payload) = store.message(id).await?.with_context(|| format!("no message {id} in the database"))?;
    if row.interface != interface {
        bail!("message {id} is `{}`'s, not `{interface}`'s", row.interface);
    }
    let reference = MessageRef { id: row.id, received_at: row.received_at };
    let recorded = store
        .deliveries(reference)
        .await?
        .into_iter()
        .map(|d| Recorded {
            destination: d.destination,
            status: d.status.label().to_string(),
            error: d.last_error,
            output: d.output.map(|o| String::from_utf8_lossy(&o).into_owned()),
            code_version: d.code_version.as_deref().map(crate::code::hex),
        })
        .collect();
    let payload = String::from_utf8_lossy(&payload).into_owned();
    Ok(Message { id: Some(id), received_at: row.received_at, origin: row.origin_id, payload, recorded })
}

/// A file as interface `interface`'s source reads it: with `pgp:` on the source, an OpenPGP file
/// (armored or binary) decrypted and its signature checked with resources.yaml's keys, as the
/// engine would; anything else as it is (a decrypted copy can be tried too). A file the engine
/// would quarantine is an error saying why.
pub fn as_picked_up(root: &std::path::Path, env: &str, interface: &str, bytes: Vec<u8>) -> Result<Vec<u8>> {
    let openpgp = bytes.starts_with(b"-----BEGIN PGP") || bytes.first().is_some_and(|b| b & 0x80 != 0);
    if !openpgp {
        return Ok(bytes);
    }
    let env = Environment::load(root, env)?;
    let Some(config) = crate::load_interfaces(root, &env)?.into_iter().find(|c| c.name == interface) else {
        return Ok(bytes);
    };
    let Some(settings) = ductus_core::pgp::on_source(&config.source) else { return Ok(bytes) };
    let resources = ductus_core::Resources::load(root, &env)?;
    let certificates = crate::tls::Certificates::default().with_pgp(&resources.pgp)?;
    let opener = crate::pgp::Opener::new(settings, &certificates)?;
    let mut text = Vec::new();
    match opener.open(&bytes[..], &mut text)? {
        Ok(_) => Ok(text),
        Err(refused) => bail!("the engine would quarantine this file (its source has `pgp:`): {refused}"),
    }
}

/// Try `options.message` through its interface. Must be called on a multi-threaded tokio runtime:
/// lookups run on it, the code on a thread of its own (with the inspector, the only way it can).
pub async fn run(options: Options) -> Result<Trial> {
    let env = Environment::load(&options.root, &options.env)?;
    let config =
        crate::load_interfaces(&options.root, &env)?.into_iter().find(|c| c.name == options.interface).with_context(
            || format!("no interface named `{}` in {}", options.interface, options.root.join("interfaces").display()),
        )?;
    if config.responds() {
        bail!(
            "`{}` answers HTTP requests itself (`respond`): `ductus try` runs interfaces whose destinations send messages on; test its function with `ductus test`",
            config.name
        );
    }
    if let Some(wanted) = &options.destination
        && !config.destinations.contains_key(wanted)
    {
        let names: Vec<&str> = config.destinations().map(|(n, _)| n).collect();
        bail!("`{}` has no destination named `{wanted}` (it has: {})", config.name, names.join(", "));
    }
    // An interface that uses no database or API can be tried without the environment's secrets:
    // without resources.yaml, its code runs with none, and a lookup fails saying why.
    let (resources, without) = match ductus_core::Resources::load(&options.root, &env) {
        Ok(resources) => (resources, None),
        Err(e) => (Default::default(), Some(format!("{e:#}").replace('\n', " "))),
    };
    let missing = resources.missing_references([&config]);
    if !missing.is_empty() && without.is_none() {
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
    let (done, result) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("try".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build();
            let tried = match runtime {
                Ok(runtime) => tokio::task::LocalSet::new().block_on(&runtime, tried(config, shared, heap_mb, options)),
                Err(e) => Err(e.into()),
            };
            let tried = tried.map(|trial| Trial { without_resources: without, ..trial });
            let _ = done.send(tried);
        })
        .context("starting the thread that runs the code")?;
    result.await.context("the code's thread ended without an answer")?
}

/// On the code's own thread: load the interface (under a debugger, once one says go) and call
/// each destination's function on the message.
async fn tried(
    config: InterfaceConfig,
    shared: Arc<SharedServices>,
    heap_mb: usize,
    options: Options,
) -> Result<Trial> {
    let calls = Rc::new(RefCell::new(Calls::default()));
    let services = ReplayServices { inner: EngineServices::new(shared, Default::default()), calls: calls.clone() };
    let mut isolate = Isolate::with_inspector(Some(Rc::new(services)), heap_mb, options.inspect.is_some());
    isolate.capture_console();
    isolate.pin_clock()?;
    let message = &options.message;
    let (id, at) = (message.id.unwrap_or(0), message.received_at);
    isolate.set_clock(at.timestamp_millis() as f64, 0)?;

    let mut server = None; // the debugger's, serving until the message is through
    // The debugger's target is named by the file the tried code starts from.
    let tried_module = options.destination.as_ref().and_then(|d| {
        let i = config.destinations().position(|(n, _)| n == d)?;
        config.functions().into_iter().nth(i)?.map(|f| f.module)
    });
    let first = tried_module.or_else(|| config.modules().into_iter().next());
    if let (Some(addr), Some(script)) = (options.inspect, first) {
        let inspector = Inspector::listen(addr)?;
        let target = inspector.add(Target {
            title: format!("{} (ductus try)", config.name),
            url: ductus_script::module_url(&script)?,
            sessions: isolate.inspector_sessions().context("the isolate has no inspector")?,
            switch: isolate.debug_switch(),
            say: options.say.clone(),
        });
        (options.waiting)(format!("ws://{addr}/{target}"));
        isolate.wait_for_debugger();
        server = Some(inspector);
    }
    let functions = config.functions();
    let (functions, files) = match functions.iter().any(Option::is_some) {
        false => (None, Ok(Vec::new())),
        true => {
            let loaded = isolate.add_functions(&ductus_script::Function::all(&functions), config.timeout).await?.1;
            (Some(loaded), isolate.code_files(&config.modules()))
        }
    };
    // As a start computes it, so it can be held against the version a record names.
    let code_version = crate::replay::version_of(&options.root, &config, files);
    let loading = isolate.take_console();

    let mut recorded = message.recorded.clone();
    let mut destinations = Vec::new();
    let whens = config.whens();
    // By name, as the engine makes its workers and the replay runs them (module state sees that
    // sequence); with `--destination` only that one (seeded as among all of them).
    for (i, (destination, _)) in config.destinations().enumerate() {
        if options.destination.as_deref().is_some_and(|d| d != destination) {
            continue;
        }
        // `when:` first, as the engine's worker checks it: what it filters never reaches the code.
        let refused =
            whens.get(i).and_then(Option::as_ref).and_then(|w| w.refuses_text(&config.format, &message.payload));
        let (decision, looked_up) = match functions.as_ref().and_then(|ids| ids[i]) {
            _ if refused.is_some() => (Decision::Filtered { reason: refused }, false),
            None => (Decision::Sent { output: message.payload.clone() }, false),
            Some(function) => {
                isolate.set_clock(at.timestamp_millis() as f64, seed(id, i))?;
                *calls.borrow_mut() = Calls::default();
                let meta = worker::meta(MessageRef { id, received_at: at }, destination, message.origin);
                let result = isolate.call_function(function, &message.payload, Some(&meta)).await;
                let calls = std::mem::take(&mut *calls.borrow_mut());
                match decide(&message.payload, result, calls, config.project_root()) {
                    (Decision::NotComparable { why }, looked) => {
                        let why = why.replace("not made in a replay", "not made by `ductus try`");
                        (Decision::NotComparable { why }, looked)
                    }
                    decided => decided,
                }
            }
        };
        let then = recorded.iter().position(|r| r.destination == destination).map(|at| recorded.remove(at));
        destinations.push(Tried {
            destination: destination.to_string(),
            decision,
            looked_up,
            console: isolate.take_console(),
            recorded: then,
        });
    }
    drop(server);
    Ok(Trial { interface: config.name, code_version, loading, destinations, without_resources: None })
}
