//! The handover: the running engine is replaced by a new one, without refusing a connection. An
//! upgrade, a project deploy and a reload are the same thing to it.
//!
//! A handover is asked for by `ductus handover` over the engine's control socket (Linux:
//! `Control`, `/run/ductus/control`; the package's `systemctl reload ductus`), by a deploy
//! (`POST /deployments`, from inside the engine: `Asker`), or by the system: `SIGHUP` (Linux,
//! containers) and the Windows service's `paramchange` (`reload`).
//!
//! **Three ways to start the new engine, one conversation.**
//! - **A new process** (Linux with a control socket, under the package's unit): the engine starts
//!   the binary at the path it was started from, with the same arguments, its listening sockets
//!   inherited (`systemd::handover_sockets`) and a socket pair to talk over (`DUCTUS_TAKEOVER`).
//!   This one picks up a new binary (a package upgrade) and, with `--with-environment`, ductus.env
//!   as it is now.
//! - **A new process under the Windows service**: the same, with `ductus-service.exe` in systemd's
//!   part (`crate::launcher`): asked over a named pipe (`windows::CONTROL`), the running engine has
//!   it start the engine installed now, on copies of the sockets it keeps, and it carries the two
//!   engines' conversation. Settings come from `--env-file`, read by the new process.
//! - **In this process** (containers, a plain `ductus run` without a control socket, and
//!   always as PID 1, whose exit would end the container): the new engine runs as a task beside
//!   this one, listening on copies of the same sockets (`systemd`), with its settings read again
//!   (`Rebuild`: the CLI's, which reads `--env-file` again) and a channel to talk over. Same
//!   binary: a new one comes with the installer or a new image.
//!
//! Either way the new engine starts as any start does (the project, the database and its
//! migrations, a lock of its own, every interface's code, intake on the shared sockets) but claims
//! nothing: from then on both engines store what arrives (any number may), and only the old one
//! sends. The new one says it's ready; the old one stops as a clean stop does (each MLLP
//! connection closed after its last ACK, the messages in hand finished and saved), lets go of its
//! interfaces, says so (a new process: tells systemd it's the service's now, `MAINPID`), and ends.
//! The new one claims, reconciles, applies retention and sends. Receiving never stops; sending
//! pauses from the old engine's stop until the new one holds the interfaces.
//!
//! Anything that keeps the new engine from getting ready (a broken project, a failed migration,
//! a start it would refuse, the time limit) leaves the old one running as it was: the new one
//! ends, and whoever asked is told why. A new engine that fails after the old one let go (rare: it
//! was ready) is started again by systemd or ductus-service.exe (a new process), or by `crate::run`
//! (in this process: a plain start of what ran before, on the same sockets).

use crate::control::Engine;
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

#[cfg(target_os = "linux")]
use linux as system;
#[cfg(windows)]
pub mod windows;
#[cfg(windows)]
use windows as system;

/// Where a new engine's own log is, for the words when it ended without a reason.
const ITS_LOG: &str = if cfg!(windows) { "the service's log" } else { "its log (`journalctl -u ductus`)" };

/// How long the new engine has, once the old one let go, to say it sends (claims, reconcile,
/// retention: well under a second at a thousand interfaces).
const RUNNING_WITHIN: Duration = Duration::from_secs(60);

/// How long a reload asked by the system (`reload`) gives the new engine to be ready, as
/// `ductus handover`'s default.
const RELOAD_TIMEOUT: Duration = Duration::from_secs(300);

/// Where the engine listens for `ductus handover`: `DUCTUS_CONTROL`, else
/// `$RUNTIME_DIRECTORY/control` (systemd sets it for the package's unit: `/run/ductus`). None:
/// no control socket, so handovers run in this process (`ductus dev` has none at all). Under the
/// Windows service: its named pipe.
pub fn control_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("DUCTUS_CONTROL").filter(|p| !p.is_empty()) {
        return Some(path.into());
    }
    #[cfg(windows)]
    if crate::launcher::current().is_some() {
        return Some(windows::CONTROL.into());
    }
    let dir = std::env::var("RUNTIME_DIRECTORY").ok().filter(|d| !d.is_empty())?;
    // systemd separates several directories with `:` when a unit names several.
    Some(Path::new(dir.split(':').next().unwrap_or_default()).join("control"))
}

/// `ductus handover` → the running engine (one JSON line).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    /// How long the new engine may take to be ready (it migrates the database first).
    pub timeout_secs: u64,
    /// Start the new engine with this environment (`--with-environment`: systemd's, with
    /// ductus.env read again) instead of the running engine's. A new process only.
    pub environment: Option<Vec<(String, String)>>,
    /// Who asks and why, for the new engine's deployment record (0.7.3; engines before ignore it).
    #[serde(default)]
    pub asked: Asked,
    /// A reload (`ductus reload`, the system's reload, 0.7.5.3): the engine applies its folder in
    /// place where it can (`reload`), and hands over only for what needs it. Engines before
    /// ignore it and hand over.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_place: bool,
    /// With `in_place`: refuse what needs the handover instead (`ductus reload --in-place-only`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_place_only: bool,
}

/// Who asked for a handover and why (`ductus handover -m`): the old engine passes it to the new
/// one, which records it with its deployment.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Asked {
    pub by: Option<String>,
    pub reason: Option<String>,
    /// A deploy (`POST /deployments`, 0.7.4.4): the release the new engine runs, in hex (release
    /// mode). None: the release that runs now (a plain `ductus handover`). Engines before ignore it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    /// That deploy is a rollback (`ductus deploy --rollback`, 0.7.4.4.3): the new engine's
    /// deployment says so. Engines before ignore it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub rollback: bool,
    /// What that deploy's new variable values change, by interface (0.7.5.2.3), worked out by
    /// the engine asked (it has both releases): the new engine records it with its deployment.
    /// Engines before ignore it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<crate::changes::Reached>,
}

impl Asked {
    /// Asked from here: the person behind `sudo` (`SUDO_USER`); `systemd (systemctl reload)` when
    /// systemd runs it (the unit's `ExecReload`, which gets `MAINPID`), since that can't tell who
    /// typed `systemctl reload`; else this account.
    pub fn here(reason: Option<String>) -> Self {
        let set = |name: &str| std::env::var(name).ok().filter(|v| !v.is_empty());
        let by = match (set("SUDO_USER"), set("MAINPID")) {
            (Some(person), _) => person,
            (None, Some(_)) => "systemd (systemctl reload)".into(),
            (None, None) => crate::deployment::account(),
        };
        Self { by: Some(by), reason: reason.filter(|r| !r.trim().is_empty()), ..Self::default() }
    }
}

/// The running engine → `ductus handover`: what it does as it goes, then how it ended.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Progress(String),
    Done {
        ok: bool,
        text: String,
        /// A reload's report (`api::ReloadReport`, as JSON), for `--json` and the API; absent
        /// from a handover's answer and from engines before 0.7.5.3.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report: Option<serde_json::Value>,
        /// The process of the engine that answered: the one that handed over, when it did (absent
        /// from engines before 1.0.0). What the Windows installer waits for: the control pipe
        /// can't say it (`windows::engine_at`).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pid: Option<u32>,
    },
}

/// How a request ended: what `Answer::Done` says.
#[derive(Debug)]
pub struct Done {
    pub ok: bool,
    pub text: String,
    pub report: Option<serde_json::Value>,
    /// The process of the engine that answered (None from engines before 1.0.0).
    pub pid: Option<u32>,
}

/// The engine a takeover takes over from.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Predecessor {
    pub pid: u32,
    pub version: String,
    pub instance: String,
    /// Who asked for this handover and why (absent from engines before 0.7.3).
    #[serde(default)]
    pub asked: Asked,
    /// A waiting standby hands over (1.2.10; absent before, so false): the new engine stands by in
    /// its place (`StandbyControl`), instead of taking interfaces over.
    #[serde(default)]
    pub standby: bool,
}

/// How this engine took over (`GET /engine`, the audit log's `engine.handover`).
#[derive(Debug, Clone)]
pub struct HandedOver {
    pub from: Predecessor,
    pub at: DateTime<Utc>,
    /// From the old engine's stop until this one held the interfaces.
    pub sending_paused: Duration,
    /// In the same process as the engine taken over from (`from.pid` is this one's).
    pub in_process: bool,
}

/// The new engine → the old one (JSON lines over the socket pair; values over the channel).
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ToOld {
    /// Loaded, intake open on the shared sockets: the old engine may let go. `warnings`: changes
    /// that may undo someone else's (0.7.3.3; absent from engines before), for the asker.
    Ready {
        pid: u32,
        version: String,
        took_ms: u64,
        #[serde(default)]
        warnings: Vec<String>,
        /// Its instance (1.2.2; absent from engines before): the old engine passes its interfaces
        /// to it (`Owner::pass`), so a standby never claims them in between.
        #[serde(default)]
        instance: Option<String>,
    },
    /// It can't take over, and ends: why.
    Failed(String),
    /// It holds the interfaces and sends.
    Running { sending_paused_ms: u64 },
}

/// The old engine → the new one.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum ToNew {
    /// Its first word: who is being taken over from.
    From(Predecessor),
    /// It stopped (`stop_ms`: how long since its workers began to stop) and let go of its interfaces.
    Released { stop_ms: u64 },
}

/// The conversation between the two engines: over the socket pair (another process) or a channel
/// (this one).
enum Link<Out, In> {
    #[cfg(target_os = "linux")]
    Socket(linux::Lined),
    /// Through ductus-service.exe, which passes each value on as it is.
    #[cfg(windows)]
    Launcher(mpsc::UnboundedReceiver<serde_json::Value>),
    Channel(mpsc::UnboundedSender<Out>, mpsc::UnboundedReceiver<In>),
}

impl<Out: Serialize, In: DeserializeOwned> Link<Out, In> {
    async fn send(&mut self, value: Out) -> io::Result<()> {
        match self {
            #[cfg(target_os = "linux")]
            Link::Socket(lined) => lined.send(&value).await,
            #[cfg(windows)]
            Link::Launcher(_) => match crate::launcher::current() {
                Some(launcher) => launcher.peer(serde_json::to_value(&value).map_err(io::Error::other)?),
                None => Err(io::ErrorKind::BrokenPipe.into()),
            },
            Link::Channel(tx, _) => tx.send(value).map_err(|_| io::Error::from(io::ErrorKind::BrokenPipe)),
        }
    }

    /// The next value; None once the other side is gone.
    async fn receive(&mut self) -> io::Result<Option<In>> {
        match self {
            #[cfg(target_os = "linux")]
            Link::Socket(lined) => lined.receive().await,
            #[cfg(windows)]
            Link::Launcher(words) => match words.recv().await {
                Some(value) => serde_json::from_value(value).map(Some).map_err(io::Error::other),
                None => Ok(None),
            },
            Link::Channel(_, rx) => Ok(rx.recv().await),
        }
    }
}

/// "180 ms", "2.4 s".
fn took(d: Duration) -> String {
    if d < Duration::from_secs(1) { format!("{} ms", d.as_millis()) } else { format!("{:.1} s", d.as_secs_f64()) }
}

/// The path to start the new engine from: the one this engine was started as, remembered at its
/// start. Not `/proc/self/exe`: after a package upgrade that's the old, deleted file, and through
/// a symbolic link (`/opt/ductus/current/ductus`) it names the version the link pointed to then.
static EXECUTABLE: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();

/// Remember where this binary was started from, and which file it was (`binary_changed`): call
/// once, at start (a path and one `stat`).
pub fn remember_executable() {
    EXECUTABLE.get_or_init(|| {
        let argv0 = PathBuf::from(std::env::args_os().next()?);
        let path = if argv0.components().count() > 1 {
            std::env::current_dir().ok()?.join(argv0)
        } else {
            // Found through PATH, as a shell found it.
            std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(&argv0)).find(|p| p.is_file())?
        };
        Some(path)
    });
    BINARY.get_or_init(|| executable().ok().and_then(|p| identity(&p)));
}

/// This binary's path, as it was started (after an upgrade replaced the file: the new binary,
/// what the next start runs). Also what the API's release check runs (`api::releases`), on every
/// system: on Windows a name found through PATH has no `.exe` to match, so it's `current_exe`.
pub fn executable() -> Result<PathBuf> {
    match EXECUTABLE.get().cloned().flatten() {
        Some(path) => Ok(path),
        None => std::env::current_exe().context("finding this binary's path"),
    }
}

/// What an engine started in this process runs with: its settings read again (the CLI reads
/// `--env-file` again), so a reload picks up what changed there.
pub type Rebuild = Arc<dyn Fn() -> Result<Restart> + Send + Sync>;

/// An engine's settings, as `crate::run` takes them.
pub struct Restart {
    pub root: PathBuf,
    pub database_url: String,
    pub options: crate::EngineOptions,
}

/// Who to answer: `ductus handover` over the socket, a deploy inside the engine, or nobody (a
/// reload the system asked for: the log says how it went).
enum Reply {
    #[cfg(any(target_os = "linux", windows))]
    Socket(system::Lined),
    InProcess(mpsc::UnboundedSender<Answer>),
}

impl Reply {
    async fn send(&mut self, answer: Answer) {
        // The asker may have gone (Ctrl-C): the handover goes on all the same.
        match self {
            #[cfg(any(target_os = "linux", windows))]
            Reply::Socket(lined) => drop(lined.send(&answer).await),
            Reply::InProcess(tx) => drop(tx.send(answer)),
        }
    }
}

/// A request for a handover, with whom to answer.
pub(crate) struct Requested {
    request: Request,
    asker: Option<Reply>,
}

impl Requested {
    async fn say(&mut self, text: impl Into<String>) {
        let text = text.into();
        tracing::info!("handover: {text}");
        if let Some(asker) = self.asker.as_mut() {
            asker.send(Answer::Progress(text)).await;
        }
    }

    async fn done(self, ok: bool, text: String) {
        self.answer("handover", ok, text, None).await;
    }

    /// Answer the asker how it ended (`what`: the log's word, `handover` or `reload`), with a
    /// reload's report.
    async fn answer(mut self, what: &str, ok: bool, text: String, report: Option<serde_json::Value>) {
        if ok {
            tracing::info!("{what}: {text}");
        } else {
            tracing::error!("{what}: {text}");
        }
        if let Some(mut asker) = self.asker.take() {
            asker.send(Answer::Done { ok, text, report, pid: Some(std::process::id()) }).await;
        }
    }

    /// A reload (`Request::in_place`): applied in place where it can, answered, and None; or,
    /// when only the handover applies it, said, and the request given back for the handover.
    /// `new_process`: a handover here starts a new process (which runs a new binary).
    async fn reload(
        mut self,
        engine: &Arc<Engine>,
        options: crate::reload::Options,
        settings: Option<String>,
    ) -> Option<Self> {
        let request = &self.request;
        let reloaded =
            crate::reload::reload(engine, &request.asked, request.environment.as_deref(), options, settings).await;
        let report = crate::api::reload_report(&reloaded);
        if reloaded.how == crate::reload::How::Handover {
            self.say(format!("reload: by the handover: {}", reloaded.outcome)).await;
            return Some(self);
        }
        crate::audit::reloaded(engine, &self.request.asked, &reloaded).await;
        let mut text = reloaded.outcome.clone();
        for step in &reloaded.steps {
            text.push_str(&format!("\n  {step}"));
        }
        for (interface, warning) in &reloaded.warnings {
            text.push_str(&format!("\n  ⚠ {interface}: over someone else's change: {warning}"));
        }
        self.answer("reload", reloaded.ok, text, Some(report)).await;
        None
    }
}

impl Drop for Requested {
    /// Not answered: this engine stopped while the new one got ready (a SIGTERM, a drain that
    /// stops), and the new one was stopped with it (`Unready`).
    fn drop(&mut self) {
        let text = "this engine stopped before the handover finished (it was asked to stop): a new engine it had started was stopped too";
        let done = Answer::Done { ok: false, text: text.into(), report: None, pid: Some(std::process::id()) };
        match self.asker.take() {
            #[cfg(any(target_os = "linux", windows))]
            Some(Reply::Socket(asker)) => asker.try_send(&done),
            Some(Reply::InProcess(tx)) => drop(tx.send(done)),
            None => {}
        }
    }
}

/// Where this process's current engine takes requests the system asks for (`reload`).
static RELOADS: std::sync::Mutex<Option<(mpsc::Sender<Requested>, Arc<AtomicBool>)>> = std::sync::Mutex::new(None);

/// The system asks for a reload (`SIGHUP`; the Windows service's `paramchange`): the project
/// folder as it is now applied in place where it can, else a handover to it (a new binary, a
/// change only a start reads; release mode: a handover to the release that runs), with the
/// settings read again (0.7.5.3: a reload in place is faster for every interface it doesn't
/// change, measured). Nobody waits for the answer: the log (and the Event Log) says how it went.
/// False when it can't be asked now (no engine takes handovers, or one is under way), said in the
/// log too.
pub fn reload(by: &str) -> bool {
    ask_system(by, true)
}

/// The system asks for the full handover (the Windows service's control 128, which `ductus
/// handover` sends there): a new engine on the project or release as it is now, whatever changed,
/// with the settings read again. Answered like `reload`: in the log.
pub fn handover(by: &str) -> bool {
    ask_system(by, false)
}

fn ask_system(by: &str, in_place: bool) -> bool {
    let current = RELOADS.lock().unwrap().clone();
    let Some((tx, busy)) = current else {
        tracing::warn!(%by, "a reload was asked, but this engine takes no handovers: restart it instead");
        return false;
    };
    let request = Request {
        timeout_secs: RELOAD_TIMEOUT.as_secs(),
        asked: Asked { by: Some(by.to_string()), ..Asked::default() },
        in_place,
        ..Request::default()
    };
    if busy.load(Ordering::SeqCst) || tx.try_send(Requested { request, asker: None }).is_err() {
        tracing::warn!(%by, "a reload was asked while another handover is under way: ignored (ask again once it's done)");
        return false;
    }
    match in_place {
        true => tracing::info!(%by, "reload asked: the project as it is now, applied in place where it can"),
        false => {
            tracing::info!(%by, "handover asked: a new engine starts beside this one on the project or release as it is now")
        }
    }
    true
}

/// What this binary's file was at the start (`remember_executable`): its size, change time and
/// (Unix) inode. None when it couldn't be read.
static BINARY: std::sync::OnceLock<Option<(u64, Option<std::time::SystemTime>, u64)>> = std::sync::OnceLock::new();

/// The file at `path`: size, modification time, inode (0 where there's none).
fn identity(path: &Path) -> Option<(u64, Option<std::time::SystemTime>, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let inode = 0;
    Some((meta.len(), meta.modified().ok(), inode))
}

/// The binary on disk at the path this engine was started from is another file than the one it
/// started (a package upgrade replaced it): only a new engine runs it, so a reload hands over.
/// False when it can't tell (said nowhere: the reload goes in place, as before an upgrade).
pub fn binary_changed() -> bool {
    let Some(Some(then)) = BINARY.get() else { return false };
    let Ok(path) = executable() else { return false };
    identity(&path).is_some_and(|now| now != *then)
}

/// How a handover starts the new engine (see the module).
#[derive(Clone)]
enum How {
    #[cfg(target_os = "linux")]
    Process,
    /// A new process that ductus-service.exe starts. `rebuild`: its settings, read again by a reload
    /// to see whether they changed.
    #[cfg(windows)]
    Launched {
        rebuild: Option<Rebuild>,
    },
    InProcess {
        rebuild: Rebuild,
        stop: Option<tokio_util::sync::CancellationToken>,
    },
    /// No handover at all, only reloads in place asked from inside (`ductus dev`'s API): what needs
    /// the handover is refused. `debugged`: the interfaces under `--inspect`, never changed in place.
    InPlaceOnly {
        debugged: Vec<String>,
    },
}

/// Where an engine takes handover requests: its control socket (Linux), a deploy from inside it,
/// the system's reload.
pub struct Control {
    requests: Option<mpsc::Receiver<Requested>>,
    /// A handover is under way: a request meanwhile is told so.
    busy: Arc<AtomicBool>,
    /// Where a request from inside the engine goes (a deploy: `POST /deployments`).
    asker: Option<mpsc::Sender<Requested>>,
    how: Option<How>,
}

impl Control {
    /// Take handover requests when `enabled` (`ductus run`, the service; not `ductus dev`): over
    /// the control socket and in a new process when there is one (Linux, not PID 1), else in this
    /// process when `rebuild` says how to start an engine again (None: no handover at all). `stop`
    /// is the service manager's stop, which the new engine heeds too.
    pub fn listen(enabled: bool, rebuild: Option<Rebuild>, stop: Option<tokio_util::sync::CancellationToken>) -> Self {
        let busy = Arc::new(AtomicBool::new(false));
        let none = || Self { requests: None, busy: busy.clone(), asker: None, how: None };
        if !enabled {
            return none();
        }
        let in_process = rebuild.map(|rebuild| How::InProcess { rebuild, stop });
        #[cfg(target_os = "linux")]
        let (channel, how) = {
            // As PID 1 (a container) a new process would end the container when this one exits:
            // the socket still takes requests (`docker exec … ductus handover`), served here.
            let pid1 = std::process::id() == 1;
            let opened = control_path().and_then(|path| match linux::listen(&path, busy.clone()) {
                Ok(opened) => Some(opened),
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "no control socket: `ductus handover` can't reach this engine");
                    None
                }
            });
            match (opened, in_process) {
                (Some(channel), _) if !pid1 => (Some(channel), Some(How::Process)),
                (Some(channel), Some(how)) => (Some(channel), Some(how)),
                (None, Some(how)) => (Some(mpsc::channel(1)), Some(how)),
                (_, None) => (None, None),
            }
        };
        #[cfg(windows)]
        let (channel, how) = {
            let launched = crate::launcher::current().is_some();
            let how = match (launched, in_process) {
                (true, Some(How::InProcess { rebuild, .. })) => Some(How::Launched { rebuild: Some(rebuild) }),
                (true, _) => Some(How::Launched { rebuild: None }),
                (false, how) => how,
            };
            let opened = control_path().filter(|_| how.is_some()).and_then(|path| {
                windows::listen(&path, busy.clone())
                    .inspect_err(|e| {
                        tracing::warn!(error = %format!("{e:#}"), "no control pipe: `ductus handover` can't reach this engine")
                    })
                    .ok()
            });
            match how {
                Some(how) => (Some(opened.unwrap_or_else(|| mpsc::channel(1))), Some(how)),
                None => (None, None),
            }
        };
        #[cfg(not(any(target_os = "linux", windows)))]
        let (channel, how) = match in_process {
            Some(how) => (Some(mpsc::channel(1)), Some(how)),
            None => (None, None),
        };
        let Some((asker, requests)) = channel else { return none() };
        *RELOADS.lock().unwrap() = Some((asker.clone(), busy.clone()));
        listen_for_hangup();
        Self { requests: Some(requests), busy, asker: Some(asker), how }
    }

    /// Reloads in place only, asked from inside (`POST /engine/reload`): `ductus dev`, which can't
    /// hand over. No control socket (it would take the service's `/run/ductus/control`) and no
    /// SIGHUP (it still ends `ductus dev`, as before). `debugged`: the interfaces under `--inspect`.
    pub fn in_place_only(debugged: Vec<String>) -> Self {
        let busy = Arc::new(AtomicBool::new(false));
        let (asker, requests) = mpsc::channel(1);
        Self { requests: Some(requests), busy, asker: Some(asker), how: Some(How::InPlaceOnly { debugged }) }
    }

    /// Asks for a handover from inside the engine (a deploy), as `ductus handover` asks over the
    /// socket: None when this engine takes no handovers.
    pub fn asker(&self) -> Option<Asker> {
        self.asker.clone().map(|tx| Asker { tx, busy: self.busy.clone() })
    }

    /// Resolves when a new engine is ready to take over: this one must then stop, let go of its
    /// interfaces and call `Successor::released`. Requests that fail are answered here (the
    /// engine goes on), and the next one is waited for. A reload (`Request::in_place`) is applied
    /// here in place when it can be (`reload`), and answered; only what needs the handover goes on
    /// to it. One request at a time, whichever kind.
    pub async fn next(&mut self, engine: &Arc<Engine>) -> Successor {
        if let (Some(requests), Some(how)) = (self.requests.as_mut(), self.how.as_ref()) {
            while let Some(mut requested) = requests.recv().await {
                self.busy.store(true, Ordering::SeqCst);
                // A member's lanes and interfaces are the cluster's (1.2.6): it changes only by a
                // handover (a new member joins beside it, then it stops), never in place.
                let cluster = engine.owner.cluster();
                if let Some(cluster) = cluster
                    && (requested.request.in_place_only || matches!(how, How::InPlaceOnly { .. }))
                {
                    requested.done(false, crate::cluster::changes_refused(cluster)).await;
                    self.busy.store(false, Ordering::SeqCst);
                    continue;
                }
                if requested.request.in_place && cluster.is_none() {
                    // A new binary is picked up only by a new process: in this one, a handover
                    // would run the same binary again, so it isn't a reason for one.
                    #[cfg(target_os = "linux")]
                    let new_process = matches!(how, How::Process);
                    #[cfg(not(target_os = "linux"))]
                    let new_process = false;
                    // In this process, the settings are the env file's as it is now: what a
                    // handover here would read (a new process gets `--with-environment`'s).
                    let settings = match how {
                        How::InProcess { rebuild, .. } => crate::reload::settings_changed(engine, rebuild),
                        #[cfg(target_os = "linux")]
                        How::Process => None,
                        #[cfg(windows)]
                        How::Launched { rebuild } => {
                            rebuild.as_ref().and_then(|rebuild| crate::reload::settings_changed(engine, rebuild))
                        }
                        How::InPlaceOnly { .. } => None,
                    };
                    let options = crate::reload::Options {
                        in_place_only: requested.request.in_place_only,
                        new_binary_counts: new_process,
                        no_handover: matches!(how, How::InPlaceOnly { .. }),
                        debugged: match how {
                            How::InPlaceOnly { debugged } => debugged.clone(),
                            _ => Vec::new(),
                        },
                    };
                    match requested.reload(engine, options, settings).await {
                        Some(back) => requested = back,
                        None => {
                            self.busy.store(false, Ordering::SeqCst);
                            continue;
                        }
                    }
                }
                if matches!(how, How::InPlaceOnly { .. }) {
                    // Only a deploy asks for the handover itself, and this engine runs no releases:
                    // never reached, answered all the same.
                    let text = "this engine takes no handovers (`ductus dev`): restart it instead".to_string();
                    requested.done(false, text).await;
                    self.busy.store(false, Ordering::SeqCst);
                    continue;
                }
                // The new engine compares what it runs with this one's record: a handover asked
                // as this engine starts waits for it, as a reload does (the start holds
                // `recording` until it's written). Without it, a handover soon after a start
                // recorded `changed: 1` for an interface that hadn't changed (2026-12-04).
                drop(engine.recording.lock().await);
                if let Some(mut successor) = start(requested, engine, how).await {
                    successor.requests = self.requests.take();
                    return successor; // busy for good: this engine stops
                }
                self.busy.store(false, Ordering::SeqCst);
            }
        }
        std::future::pending().await
    }
}

/// Where a waiting standby takes handover requests (1.2.10): an upgrade (the Windows installer's
/// `ductus service upgraded`, a package's `systemctl reload`), `ductus handover`, `ductus reload`,
/// `SIGHUP` and the service's `paramchange` reach a standby as they reach an engine. A standby
/// runs nothing, so there's nothing to apply in place and nobody's sending to pause: it starts
/// the binary installed now beside itself, as a standby (`Predecessor::standby`), and once that
/// one stands by it passes it the service (`MAINPID`) and ends. The new one reads its settings
/// then, as any start does: a new binary, a changed env file.
pub struct StandbyControl {
    requests: mpsc::Receiver<Requested>,
    busy: Arc<AtomicBool>,
    how: How,
}

impl StandbyControl {
    /// Take requests over the control socket (Linux, under the package's unit; not as PID 1,
    /// whose exit would end the container) or the Windows service's pipe. None elsewhere: a
    /// standby started in a terminal is stopped and started again instead.
    pub fn listen() -> Option<Self> {
        let busy = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "linux")]
        let (channel, how) = {
            if std::process::id() == 1 {
                return None;
            }
            match linux::listen(&control_path()?, busy.clone()) {
                Ok(channel) => (channel, How::Process),
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "no control socket: `ductus handover` can't reach this standby");
                    return None;
                }
            }
        };
        #[cfg(windows)]
        let (channel, how) = {
            crate::launcher::current()?;
            match windows::listen(&control_path()?, busy.clone()) {
                Ok(channel) => (channel, How::Launched { rebuild: None }),
                Err(e) => {
                    tracing::warn!(error = %format!("{e:#}"), "no control pipe: `ductus handover` can't reach this standby");
                    return None;
                }
            }
        };
        #[cfg(not(any(target_os = "linux", windows)))]
        let (channel, how): ((mpsc::Sender<Requested>, mpsc::Receiver<Requested>), How) = return None;
        let (asker, requests) = channel;
        *RELOADS.lock().unwrap() = Some((asker, busy.clone()));
        listen_for_hangup();
        Some(Self { requests, busy, how })
    }

    /// Resolves once a new standby stands by in this one's place (its asker answered): this one
    /// ends now. A request that fails is answered here and the next one waited for. `instance`:
    /// this standby's, for the new one's log.
    pub async fn handed_over(&mut self, instance: &str) {
        while let Some(mut requested) = self.requests.recv().await {
            self.busy.store(true, Ordering::SeqCst);
            if requested.request.in_place_only {
                let text =
                    "a standby runs no interface: nothing to apply in place (it reads the project when it takes over)";
                requested.answer("reload", true, text.into(), None).await;
            } else {
                // A reload is a handover here: what a reload would apply is what the new one reads.
                if requested.request.in_place {
                    requested.say("a standby runs no interface: the reload starts a new standby, which reads the settings and binary as they are now").await;
                }
                if stand_aside(requested, instance, &self.how).await {
                    return;
                }
            }
            self.busy.store(false, Ordering::SeqCst);
        }
        std::future::pending().await
    }
}

impl Drop for StandbyControl {
    /// The standby took over, or ends: the system's reloads go to the engine that runs now.
    fn drop(&mut self) {
        let mut reloads = RELOADS.lock().unwrap();
        if reloads.as_ref().is_some_and(|(_, busy)| Arc::ptr_eq(busy, &self.busy)) {
            *reloads = None;
        }
    }
}

/// A waiting standby's handover: start the new one as a standby and wait until it stands by
/// (true: it's the service's now, the asker answered), or say why it couldn't (this one waits on).
async fn stand_aside(mut requested: Requested, instance: &str, how: &How) -> bool {
    let here =
        format!("This standby (pid {}, ductus {}) goes on waiting.", std::process::id(), env!("CARGO_PKG_VERSION"));
    let me = Predecessor {
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").into(),
        instance: instance.to_string(),
        asked: requested.request.asked.clone(),
        standby: true,
    };
    let started = match how {
        #[cfg(target_os = "linux")]
        How::Process => linux::spawn(&requested.request, &me).await,
        #[cfg(windows)]
        How::Launched { .. } => windows::spawn(&me).await,
        _ => Err(anyhow::anyhow!("a standby hands over only to a new process")),
    };
    let mut started = match started {
        Ok(started) => started,
        Err(e) => {
            requested.done(false, format!("couldn't start the new standby: {e:#}. {here}")).await;
            return false;
        }
    };
    requested
        .say(format!("started {}: it stands by in this one's place once it has read its settings", started.what))
        .await;
    let limit = Duration::from_secs(requested.request.timeout_secs.max(1));
    let failure = match tokio::time::timeout(limit, started.link.receive()).await {
        Ok(Ok(Some(ToOld::Ready { pid, version, .. }))) => {
            // The service's from here: never stopped with this one.
            match &mut started.unready {
                #[cfg(target_os = "linux")]
                Unready::Process(child) => drop(child.take()),
                #[cfg(windows)]
                Unready::Launched(ended) => drop(ended.take()),
                Unready::InProcess(_) => {}
            }
            crate::systemd::main_pid(pid);
            let _ = started.link.send(ToNew::Released { stop_ms: 0 }).await;
            let text = format!("handed over to ductus {version} (pid {pid}): it stands by in this one's place");
            requested.done(true, text).await;
            return true;
        }
        Ok(Ok(Some(ToOld::Failed(error)))) => {
            started.unready.end().await;
            format!("the new standby can't stand by:\n{error}")
        }
        Ok(_) => {
            let ended = started.unready.end().await;
            format!("the new standby ended ({ended}) before it stood by: {ITS_LOG} says why")
        }
        Err(_) => {
            drop(started);
            format!("the new standby didn't stand by within {limit:?} and was stopped")
        }
    };
    requested.done(false, format!("{failure}\n{here}")).await;
    false
}

/// `SIGHUP` asks for a reload (once per process; before, its default ended the engine).
fn listen_for_hangup() {
    #[cfg(unix)]
    {
        static LISTENING: std::sync::Once = std::sync::Once::new();
        LISTENING.call_once(|| {
            use tokio::signal::unix::{SignalKind, signal};
            match signal(SignalKind::hangup()) {
                Ok(mut hangup) => drop(tokio::spawn(async move {
                    while hangup.recv().await.is_some() {
                        reload("a signal (SIGHUP)");
                    }
                })),
                Err(e) => tracing::warn!(error = %e, "can't listen for SIGHUP: reload with `ductus handover` instead"),
            }
        });
    }
}

/// Asks this engine for a handover from inside it: what `POST /deployments` uses.
#[derive(Clone)]
pub struct Asker {
    tx: mpsc::Sender<Requested>,
    busy: Arc<AtomicBool>,
}

impl Asker {
    /// Ask, passing each line said as it goes to `say`: Ok((true, text)) once the new engine runs,
    /// (false, why) when it couldn't take over (this engine goes on), as `ask` over the socket.
    /// The answer comes once this engine stopped and let go (it answers before it ends).
    pub async fn ask(&self, request: Request, say: impl FnMut(&str)) -> Result<(bool, String)> {
        Ok(self.ask_for(request, say).await?.map_or_else(|why| (false, why), |done| (done.ok, done.text)))
    }

    /// `ask`, with a reload's report: Err(why) when it couldn't be asked (another under way).
    pub async fn ask_for(&self, request: Request, mut say: impl FnMut(&str)) -> Result<Result<Done, String>> {
        if self.busy.load(Ordering::SeqCst) {
            return Ok(Err("another handover or reload is under way".into()));
        }
        let (answers, mut rx) = mpsc::unbounded_channel();
        let requested = Requested { request, asker: Some(Reply::InProcess(answers)) };
        if self.tx.try_send(requested).is_err() {
            return Ok(Err("another handover or reload is under way".into()));
        }
        while let Some(answer) = rx.recv().await {
            match answer {
                Answer::Progress(text) => say(&text),
                Answer::Done { ok, text, report, pid } => return Ok(Ok(Done { ok, text, report, pid })),
            }
        }
        bail!("the handover ended without an answer: see the engine's log")
    }
}

/// The new engine while it gets ready: stopped if this is dropped before (this engine stops
/// meanwhile, or the handover failed).
enum Unready {
    #[cfg(target_os = "linux")]
    Process(Option<tokio::process::Child>),
    /// The launcher's child: how it ended, once it did.
    #[cfg(windows)]
    Launched(Option<tokio::sync::watch::Receiver<Option<String>>>),
    InProcess(Option<tokio::task::JoinHandle<Result<crate::Ended>>>),
}

impl Unready {
    /// After a failure: wait a little for it to end (it says why first), else stop it. How it
    /// ended, in words.
    async fn end(&mut self) -> String {
        match self {
            #[cfg(target_os = "linux")]
            Unready::Process(child) => linux::end(child.take()).await,
            #[cfg(windows)]
            Unready::Launched(ended) => windows::end(ended.take()).await,
            Unready::InProcess(task) => {
                let Some(mut task) = task.take() else { return "gone".into() };
                let ended = match tokio::time::timeout(Duration::from_secs(10), &mut task).await {
                    Ok(ended) => ended,
                    Err(_) => {
                        task.abort();
                        task.await
                    }
                };
                // Whatever it bound anew closes; the sockets this engine listens on stay.
                crate::systemd::abandon_takeover();
                match ended {
                    Ok(Ok(_)) => "ended".into(),
                    Ok(Err(e)) => format!("{e:#}"),
                    Err(e) if e.is_cancelled() => "stopped".into(),
                    Err(e) => format!("it panicked: {e}"),
                }
            }
        }
    }
}

impl Drop for Unready {
    fn drop(&mut self) {
        match self {
            #[cfg(target_os = "linux")]
            Unready::Process(Some(child)) => drop(child.start_kill()),
            #[cfg(windows)]
            Unready::Launched(Some(_)) => {
                if let Some(launcher) = crate::launcher::current() {
                    launcher.stop_successor();
                }
            }
            Unready::InProcess(Some(task)) => {
                task.abort();
                crate::systemd::abandon_takeover();
            }
            _ => {}
        }
    }
}

/// The new engine as it starts, before it's ready.
struct Started {
    unready: Unready,
    /// What it is, for the asker: `/usr/bin/ductus (pid 4242)`, `a new engine in this process`.
    what: String,
    link: Link<ToNew, ToOld>,
    /// In this process: whether it runs releases (Some), for the words if it fails late.
    in_process: Option<bool>,
}

/// The new engine, ready: this engine stops now.
pub struct Successor {
    pid: u32,
    version: String,
    /// Its instance, when it said (engines from 1.2.2 do).
    instance: Option<String>,
    link: Link<ToNew, ToOld>,
    requested: Requested,
    /// In this process: the new engine's task.
    next: Option<Next>,
    /// Where this engine's requests arrive, kept until it handed over: a request meanwhile is told
    /// so, and then its control socket is the new engine's alone (`windows::listen` ends with it).
    requests: Option<mpsc::Receiver<Requested>>,
}

/// An engine started in this process that took over: `crate::run` waits for it once the engine it
/// took over from ended.
pub(crate) struct Next {
    pub(crate) task: tokio::task::JoinHandle<Result<crate::Ended>>,
    /// Folder mode or release mode, for the words if it fails.
    pub(crate) releases: bool,
}

impl Successor {
    pub fn pid(&self) -> u32 {
        self.pid
    }

    pub fn version(&self) -> &str {
        &self.version
    }

    /// The new engine's instance, to pass the interfaces to (None: an engine before 1.2.2).
    pub fn instance(&self) -> Option<&str> {
        self.instance.as_deref()
    }

    /// In this process (an in-process handover).
    pub fn in_process(&self) -> bool {
        self.next.is_some()
    }

    /// After this engine stopped and let go of its interfaces (`stop_took`: since its workers
    /// began to stop): tell the new engine (a new process: make it the service's first), and wait
    /// until it sends; then answer whoever asked. In this process: the new engine, for `crate::run`.
    pub(crate) async fn released(mut self, stop_took: Duration) -> Option<Next> {
        let next = self.next.take();
        let new = match &next {
            None => {
                crate::systemd::main_pid(self.pid);
                format!("the new engine (pid {})", self.pid)
            }
            Some(_) => "the new engine (in this process)".to_string(),
        };
        let released = ToNew::Released { stop_ms: stop_took.as_millis() as u64 };
        if let Err(e) = self.link.send(released).await {
            let text = format!("{new} went away before this one let go: {e}");
            self.requested.done(false, text).await;
            return next;
        }
        self.requested
            .say(format!(
                "this engine stopped in {} and let go of its interfaces: the new one takes them",
                took(stop_took)
            ))
            .await;
        let again = match &next {
            None if cfg!(windows) => "the service starts it again (its log says how it went)",
            None => "systemd restarts it if it exits with an error (`journalctl -u ductus`)",
            Some(Next { releases: true, .. }) => "the release that ran before starts again in this process",
            Some(Next { releases: false, .. }) => "the engine starts again in this process on the project as it is",
        };
        let version = self.version.clone();
        let text = match tokio::time::timeout(RUNNING_WITHIN, self.link.receive()).await {
            Ok(Ok(Some(ToOld::Running { sending_paused_ms }))) => {
                let paused = took(Duration::from_millis(sending_paused_ms));
                let to = match &next {
                    None => format!("ductus {version} (pid {})", self.pid),
                    Some(_) => format!("a new engine in this process (ductus {version})"),
                };
                let text = format!("handed over to {to}: receiving never stopped, sending paused {paused}");
                self.requested.done(true, text).await;
                return next;
            }
            Ok(Ok(Some(ToOld::Failed(error)))) => {
                format!("{new} couldn't take the interfaces after this one let go:\n{error}\n{again}")
            }
            Ok(_) => format!("{new} went away after this one let go: {again}"),
            Err(_) => format!("{new} didn't say it runs within {RUNNING_WITHIN:?} of this one letting go: see its log"),
        };
        self.requested.done(false, text).await;
        next
    }
}

/// Run a handover request up to the point of no return: the new engine is ready (Some), or it
/// failed and this engine goes on (None, the asker told why).
async fn start(mut requested: Requested, engine: &Engine, how: &How) -> Option<Successor> {
    let here = format!("This engine (pid {}, ductus {}) goes on.", std::process::id(), env!("CARGO_PKG_VERSION"));
    if !matches!(engine.drain_state(), crate::control::DrainState::Accepting) {
        let text = format!(
            "the engine is draining: a new engine would take messages again. Resume it (`ductus resume`) or stop it first. {here}"
        );
        requested.done(false, text).await;
        return None;
    }
    let me = Predecessor {
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION").into(),
        instance: engine.instance.clone(),
        asked: requested.request.asked.clone(),
        standby: false,
    };
    let began = Instant::now();
    let started = match how {
        #[cfg(target_os = "linux")]
        How::Process => linux::spawn(&requested.request, &me).await,
        #[cfg(windows)]
        How::Launched { .. } => windows::spawn(&me).await,
        How::InProcess { rebuild, stop } => in_process(rebuild, stop.clone(), me, engine.releases.is_some()).await,
        How::InPlaceOnly { .. } => Err(anyhow::anyhow!("this engine takes no handovers (`ductus dev`)")),
    };
    let mut started = match started {
        Ok(s) => s,
        Err(e) => {
            requested.done(false, format!("couldn't start the new engine: {e:#}. {here}")).await;
            return None;
        }
    };
    let reads = "it reads the project, migrates the database and loads every interface's code while this one runs";
    requested.say(format!("started {}: {reads}", started.what)).await;
    let limit = Duration::from_secs(requested.request.timeout_secs.max(1));
    let said = tokio::time::timeout(limit, started.link.receive()).await;
    let failure = match said {
        Ok(Ok(Some(ToOld::Ready { pid, version, warnings, instance, .. }))) => {
            for warning in warnings {
                requested.say(warning).await;
            }
            let who = match started.in_process {
                None => format!("ductus {version} (pid {pid})"),
                Some(_) => format!("the new engine (ductus {version}, in this process)"),
            };
            requested
                .say(format!(
                    "{who} is ready after {} and receives beside this one: stopping this one",
                    took(began.elapsed())
                ))
                .await;
            // From here it's the service's engine to be: never stopped with this one.
            let next = match &mut started.unready {
                #[cfg(target_os = "linux")]
                Unready::Process(child) => {
                    drop(child.take());
                    None
                }
                #[cfg(windows)]
                Unready::Launched(ended) => {
                    drop(ended.take());
                    None
                }
                Unready::InProcess(task) => {
                    let releases = started.in_process.unwrap_or_default();
                    task.take().map(|task| Next { task, releases })
                }
            };
            return Some(Successor { pid, version, instance, link: started.link, requested, next, requests: None });
        }
        Ok(Ok(Some(ToOld::Failed(error)))) => {
            started.unready.end().await;
            format!("the new engine can't take over:\n{error}")
        }
        Ok(Ok(Some(ToOld::Running { .. }))) | Ok(Err(_)) | Ok(Ok(None)) => {
            let how = started.unready.end().await;
            let log = if started.in_process.is_some() { "this engine's log" } else { ITS_LOG };
            format!("the new engine ended ({how}) before it was ready: {log} says why")
        }
        Err(_) => {
            drop(started);
            format!(
                "the new engine wasn't ready within {limit:?} and was stopped (a long migration needs `ductus handover --timeout`)"
            )
        }
    };
    // Lanes the new engine added for a change of `ordering`: gone again where it stored nothing,
    // so this engine's resends don't go to lanes it doesn't read.
    let interfaces = engine.interfaces();
    let queued: Vec<(String, &crate::lanes::Lanes)> =
        interfaces.iter().filter(|i| i.intake.is_some()).map(|i| (i.config.name.clone(), i.lanes.as_ref())).collect();
    let kept = crate::lanes::take_back(&engine.store, &queued).await.map(|k| format!("\n{k}")).unwrap_or_default();
    requested.done(false, format!("{failure}{kept}\n{here}")).await;
    None
}

/// Start a new engine as a task in this process, with its settings read again, on copies of
/// this engine's sockets, and tell it who it takes over from.
async fn in_process(
    rebuild: &Rebuild,
    stop: Option<tokio_util::sync::CancellationToken>,
    me: Predecessor,
    releases: bool,
) -> Result<Started> {
    let Restart { root, database_url, mut options } = rebuild().context("reading the engine's settings again")?;
    let (to_old, from_new) = mpsc::unbounded_channel();
    let (to_new, from_old) = mpsc::unbounded_channel();
    let takeover = Takeover::with(Link::Channel(to_old, from_old), true);
    options.takeover = Some(takeover.clone());
    // The service manager's stop reaches whichever engine runs.
    options.stop_request = stop;
    crate::systemd::begin_takeover();
    let task = tokio::spawn(crate::run_one(root, database_url, options));
    let mut link = Link::Channel(to_new, from_new);
    // It can't have gone yet unless it failed at once: what it said is still in the channel.
    let _ = link.send(ToNew::From(me)).await;
    Ok(Started {
        unready: Unready::InProcess(Some(task)),
        what: "a new engine in this process".into(),
        link,
        in_process: Some(releases),
    })
}

/// The new engine's side of the conversation.
pub struct Takeover {
    link: tokio::sync::Mutex<Link<ToOld, ToNew>>,
    from: tokio::sync::OnceCell<Predecessor>,
    /// It said it runs: a later failure is its own (systemd's or `crate::run`'s to start again),
    /// not the takeover's.
    running: AtomicBool,
    in_process: bool,
}

impl Takeover {
    fn with(link: Link<ToOld, ToNew>, in_process: bool) -> Arc<Self> {
        Arc::new(Self {
            link: tokio::sync::Mutex::new(link),
            from: Default::default(),
            running: false.into(),
            in_process,
        })
    }

    /// From the descriptor in `DUCTUS_TAKEOVER` (a new process the old engine started).
    pub fn new(fd: i32) -> Result<Arc<Self>> {
        #[cfg(target_os = "linux")]
        return Ok(Self::with(Link::Socket(linux::takeover_pair(fd)?), false));
        #[cfg(not(target_os = "linux"))]
        {
            let _ = fd;
            bail!("`DUCTUS_TAKEOVER` is for a handover to a new process, which is Linux's")
        }
    }

    /// Started by ductus-service.exe beside the service's engine: None when there's none to take
    /// over from.
    #[cfg(windows)]
    pub fn launched() -> Option<Arc<Self>> {
        Some(Self::with(Link::Launcher(crate::launcher::current()?.predecessor()?), false))
    }

    /// In the same process as the engine it takes over from.
    pub fn in_process(&self) -> bool {
        self.in_process
    }

    /// Who is being taken over from (the old engine's first word).
    pub async fn predecessor(&self) -> Result<Predecessor> {
        self.from
            .get_or_try_init(|| async {
                match self.link.lock().await.receive().await? {
                    Some(ToNew::From(p)) => Ok(p),
                    _ => bail!("the engine to take over from didn't say who it is"),
                }
            })
            .await
            .cloned()
    }

    /// Ready: the old engine stops now (and tells the asker `warnings` first). `instance`: this
    /// engine's, which the old one passes its interfaces to.
    pub async fn ready(&self, took: Duration, warnings: Vec<String>, instance: &str) -> Result<()> {
        let ready = ToOld::Ready {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
            took_ms: took.as_millis() as u64,
            warnings,
            instance: Some(instance.to_string()),
        };
        self.link.lock().await.send(ready).await.context("telling the engine to take over from")
    }

    /// Wait until the old engine let go: how long its stop took (None: it went away without a
    /// word; its claims went with its lock).
    pub async fn released(&self) -> Option<Duration> {
        match self.link.lock().await.receive().await {
            Ok(Some(ToNew::Released { stop_ms })) => Some(Duration::from_millis(stop_ms)),
            _ => None,
        }
    }

    /// It holds the interfaces and sends.
    pub async fn running(&self, sending_paused: Duration) {
        self.running.store(true, Ordering::SeqCst);
        let running = ToOld::Running { sending_paused_ms: sending_paused.as_millis() as u64 };
        let _ = self.link.lock().await.send(running).await;
    }

    /// The takeover failed (this engine ends): why, for the old engine to report. Nothing once it
    /// said it runs.
    pub async fn failed(&self, error: &str) {
        if !self.running.load(Ordering::SeqCst) {
            let _ = self.link.lock().await.send(ToOld::Failed(error.to_string())).await;
        }
    }
}

/// `ductus handover` and `ductus reload`: ask the engine listening at `path`, passing each line it
/// says as it goes to `say`. `ok` once the new engine runs (a reload: once applied, or nothing to
/// apply); not, with why, when it couldn't (the running engine goes on).
pub async fn ask(path: &Path, request: &Request, say: impl FnMut(&str)) -> Result<Done> {
    #[cfg(any(target_os = "linux", windows))]
    return system::ask(path, request, say).await;
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        let _ = (path, request, say);
        bail!("the control socket is Linux's and the Windows service's")
    }
}

/// Where `ductus handover` and `ductus reload` look for the engine when nothing names its socket:
/// the package's, the Windows service's.
pub fn default_control() -> PathBuf {
    #[cfg(windows)]
    let default = windows::CONTROL;
    #[cfg(not(windows))]
    let default = "/run/ductus/control";
    control_path().unwrap_or_else(|| default.into())
}

/// Whether there's a control socket at `path` to ask. On Windows also whether this account may: a
/// person without an elevated shell asks the API instead.
pub async fn reachable(path: &Path) -> bool {
    #[cfg(windows)]
    return windows::reachable(path).await;
    #[cfg(not(windows))]
    path.exists()
}

/// One asker on the control socket: read what it asks, and pass it on unless another handover is
/// under way.
#[cfg(any(target_os = "linux", windows))]
async fn take(mut asker: system::Lined, tx: mpsc::Sender<Requested>, busy: Arc<AtomicBool>) {
    let request = match tokio::time::timeout(Duration::from_secs(5), asker.receive::<Request>()).await {
        Ok(Ok(Some(request))) => request,
        _ => return,
    };
    let requested = Requested { request, asker: Some(Reply::Socket(asker)) };
    if busy.load(Ordering::SeqCst) {
        return requested.done(false, "another handover is under way".into()).await;
    }
    if let Err(mpsc::error::TrySendError::Full(r) | mpsc::error::TrySendError::Closed(r)) = tx.try_send(requested) {
        r.done(false, "another handover is under way".into()).await;
    }
}

/// The asker's side, connected: ask, pass on each line said, and return how it ended.
#[cfg(any(target_os = "linux", windows))]
async fn converse(mut engine: system::Lined, request: &Request, mut say: impl FnMut(&str)) -> Result<Done> {
    engine.send(request).await.context("asking the engine")?;
    loop {
        match engine.receive::<Answer>().await.context("reading the engine's answer")? {
            Some(Answer::Progress(text)) => say(&text),
            Some(Answer::Done { ok, text, report, pid }) => return Ok(Done { ok, text, report, pid }),
            None => bail!("the engine closed the connection without an answer: see {ITS_LOG}"),
        }
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::fs::PermissionsExt;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
    use tokio::net::UnixStream;
    use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};

    /// One JSON value per line, both ways.
    pub(super) struct Lined {
        read: Lines<BufReader<OwnedReadHalf>>,
        write: OwnedWriteHalf,
    }

    impl Lined {
        fn new(stream: UnixStream) -> Self {
            let (read, write) = stream.into_split();
            Self { read: BufReader::new(read).lines(), write }
        }

        pub(super) async fn send<T: Serialize>(&mut self, value: &T) -> io::Result<()> {
            let mut line = serde_json::to_vec(value).map_err(io::Error::other)?;
            line.push(b'\n');
            self.write.write_all(&line).await
        }

        /// The next value; None once the other side closed.
        pub(super) async fn receive<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
            match self.read.next_line().await? {
                None => Ok(None),
                Some(line) => serde_json::from_str(&line).map(Some).map_err(io::Error::other),
            }
        }

        /// Without waiting (from a `Drop`): what fits in the socket's buffer now.
        pub(super) fn try_send<T: Serialize>(&self, value: &T) {
            let mut line = serde_json::to_vec(value).unwrap_or_default();
            line.push(b'\n');
            let _ = self.write.try_write(&line);
        }
    }

    /// Listen at `path` (a stale socket left by an engine that's gone is replaced). Only this
    /// engine's own user (or root) may ask: the socket is 0600, and each asker's user is checked.
    /// Returns a sender for requests from inside the engine, and where all requests arrive.
    pub(super) fn listen(
        path: &Path,
        busy: Arc<AtomicBool>,
    ) -> Result<(mpsc::Sender<Requested>, mpsc::Receiver<Requested>)> {
        let _ = std::fs::remove_file(path);
        let listener = tokio::net::UnixListener::bind(path)
            .with_context(|| format!("listening for `ductus handover` at {}", path.display()))?;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .with_context(|| format!("making {} private", path.display()))?;
        // One at a time: a request while another is under way is told so.
        let (tx, rx) = mpsc::channel(1);
        let inside = tx.clone();
        // SAFETY: geteuid has no preconditions.
        let me = unsafe { libc::geteuid() };
        tokio::spawn(async move {
            loop {
                // Until the engine lets go of its requests (a standby that took over, a handover
                // in this process): the next listener on the path is another engine's.
                let accepted = tokio::select! {
                    accepted = listener.accept() => accepted,
                    _ = tx.closed() => return,
                };
                let stream = match accepted {
                    Ok((stream, _)) => stream,
                    Err(e) => {
                        tracing::warn!(error = %e, "the control socket couldn't take a connection");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                };
                if !stream.peer_cred().is_ok_and(|c| c.uid() == me || c.uid() == 0) {
                    continue; // dropped: closed without a word
                }
                tokio::spawn(take(Lined::new(stream), tx.clone(), busy.clone()));
            }
        });
        Ok((inside, rx))
    }

    /// After a failure: wait a little for the new process to exit (it says why first), else kill
    /// it. How it ended, in words.
    pub(super) async fn end(child: Option<tokio::process::Child>) -> String {
        let Some(mut child) = child else { return "gone".into() };
        let status = match tokio::time::timeout(Duration::from_secs(10), child.wait()).await {
            Ok(status) => status,
            Err(_) => {
                let _ = child.start_kill();
                child.wait().await
            }
        };
        match status {
            Ok(s) => match (s.code(), std::os::unix::process::ExitStatusExt::signal(&s)) {
                (Some(code), _) => format!("exit code {code}"),
                (None, Some(signal)) => format!("signal {signal}"),
                _ => s.to_string(),
            },
            Err(e) => e.to_string(),
        }
    }

    /// Start the binary now on disk with this engine's arguments, its listening sockets and a
    /// socket pair, and tell it who it takes over from.
    pub(super) async fn spawn(request: &Request, me: &Predecessor) -> Result<Started> {
        let path = executable()?;
        let (ours, theirs) = std::os::unix::net::UnixStream::pair().context("making the socket pair")?;
        let sockets = crate::systemd::handover_sockets().context("copying the listening sockets")?;
        let listen: Vec<String> = sockets.iter().map(|(name, fd)| format!("{name}={}", fd.as_raw_fd())).collect();
        let mut command = tokio::process::Command::new(&path);
        command.args(std::env::args_os().skip(1)).stdin(std::process::Stdio::null());
        if let Some(environment) = &request.environment {
            command.env_clear().envs(environment.iter().cloned());
        }
        // systemd's: these were for this process (MAINPID, the sockets it passed, the watchdog's
        // pid), and its notify socket, watchdog and hangs folder are the service's (the unit's, not
        // whatever `ductus reload --with-environment` read).
        for name in [
            "MAINPID",
            "LISTEN_PID",
            "LISTEN_FDS",
            "LISTEN_FDNAMES",
            "NOTIFY_SOCKET",
            "WATCHDOG_PID",
            "WATCHDOG_USEC",
            crate::hangs::DIR_VAR,
        ] {
            command.env_remove(name);
        }
        for name in ["NOTIFY_SOCKET", "WATCHDOG_USEC", crate::hangs::DIR_VAR] {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command.env("DUCTUS_TAKEOVER", theirs.as_raw_fd().to_string()).env("DUCTUS_LISTEN_FDS", listen.join(" "));
        let inherited: Vec<RawFd> = sockets.iter().map(|(_, fd)| fd.as_raw_fd()).chain([theirs.as_raw_fd()]).collect();
        // SAFETY: runs in the child between fork and exec: fcntl is async-signal-safe, and the
        // vector was made before the fork (iterating it allocates nothing).
        unsafe {
            command.pre_exec(move || {
                for fd in &inherited {
                    if libc::fcntl(*fd, libc::F_SETFD, 0) < 0 {
                        return Err(io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        let child = command.spawn().with_context(|| format!("starting {}", path.display()))?;
        drop((sockets, theirs)); // the child has its own copies now
        let what = format!("{} (pid {})", path.display(), child.id().unwrap_or_default());
        // Stopped if anything below fails.
        let unready = Unready::Process(Some(child));
        ours.set_nonblocking(true)?;
        let mut link = Link::Socket(Lined::new(UnixStream::from_std(ours)?));
        // A new engine whose project doesn't load says why and exits at once, possibly before this
        // line is written (CI saw "Broken pipe" instead of the reason): what it said is still in the
        // pair for `start` to read, so a closed pair isn't the failure to report here.
        if let Err(e) = link.send(ToNew::From(me.clone())).await
            && !matches!(e.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset)
        {
            return Err(e).context("telling the new engine who it takes over from");
        }
        Ok(Started { unready, what, link, in_process: None })
    }

    /// The new engine's end of the socket pair, from the descriptor in `DUCTUS_TAKEOVER`.
    pub(super) fn takeover_pair(fd: RawFd) -> Result<Lined> {
        // SAFETY: the old engine passed this descriptor (one end of its socket pair) to this
        // process and named it in DUCTUS_TAKEOVER; nothing else here knows it.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let stream = std::os::unix::net::UnixStream::from(fd);
        stream.set_nonblocking(true).context("the takeover's socket pair")?;
        // SAFETY: fcntl on a descriptor this process owns.
        let flags = unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_GETFD) };
        if flags < 0 {
            bail!(
                "DUCTUS_TAKEOVER doesn't name an open descriptor: `run` takes it only from a running engine's handover"
            );
        }
        // SAFETY: as above; not passed on to any later child.
        unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_SETFD, flags | libc::FD_CLOEXEC) };
        Ok(Lined::new(UnixStream::from_std(stream)?))
    }

    pub(super) async fn ask(path: &Path, request: &Request, say: impl FnMut(&str)) -> Result<super::Done> {
        let stream = UnixStream::connect(path).await.map_err(|e| match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => anyhow::anyhow!(
                "no engine answers at {} ({e}): is it running? (Engines before 0.6.6.3 have no control socket: restart those.)",
                path.display()
            ),
            io::ErrorKind::PermissionDenied => {
                anyhow::anyhow!("{}: {e}: run it as the engine's user (ductus) or root", path.display())
            }
            _ => anyhow::anyhow!("connecting to {}: {e}", path.display()),
        })?;
        converse(Lined::new(stream), request, say).await
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// What `spawn` relies on when a new engine fails at once: it said why and closed before
        /// the old engine's first line, and the reason can still be read after it. That line may
        /// meet a closed pair or go through first (CI saw both: `spawn` takes either).
        #[tokio::test]
        async fn a_new_engine_that_failed_at_once_is_still_heard() {
            let (old, new) = UnixStream::pair().unwrap();
            let mut new = Lined::new(new);
            new.send(&ToOld::Failed("unknown field `bogus`".into())).await.unwrap();
            drop(new);
            let mut old = Lined::new(old);
            let me = Predecessor {
                pid: 1,
                version: "0".into(),
                instance: "i".into(),
                asked: Asked::default(),
                standby: false,
            };
            let sent = old.send(&ToNew::From(me)).await;
            let closed = |e: &io::Error| matches!(e.kind(), io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset);
            assert!(sent.as_ref().err().is_none_or(closed), "{sent:?}");
            let said = old.receive::<ToOld>().await.unwrap();
            assert!(matches!(said, Some(ToOld::Failed(why)) if why.contains("bogus")));
        }
    }
}

#[cfg(test)]
mod ready_tests {
    use super::*;

    /// The old engine passes its interfaces to the new one by the instance its `Ready` names
    /// (1.2.2); an engine before 1.2.2 names none, and the old engine releases them as before.
    #[test]
    fn a_ready_names_the_new_engine_from_1_2_2_and_older_ones_still_read() {
        let older = r#"{"ready":{"pid":7,"version":"1.1.10","took_ms":900,"warnings":[]}}"#;
        let Ok(ToOld::Ready { instance, .. }) = serde_json::from_str::<ToOld>(older) else {
            panic!("an older Ready reads")
        };
        assert_eq!(instance, None);
        let newer = ToOld::Ready {
            pid: 8,
            version: "1.2.2".into(),
            took_ms: 1,
            warnings: Vec::new(),
            instance: Some("abc-1".into()),
        };
        let text = serde_json::to_string(&newer).unwrap();
        let Ok(ToOld::Ready { instance, .. }) = serde_json::from_str::<ToOld>(&text) else { panic!("{text}") };
        assert_eq!(instance.as_deref(), Some("abc-1"));
    }

    /// A waiting standby hands over saying so (1.2.10): the new engine stands by in its place. An
    /// engine before says nothing of it: a running engine, taken over from as before.
    #[test]
    fn a_standby_that_hands_over_says_so_and_older_engines_are_running_ones() {
        let older = r#"{"from":{"pid":7,"version":"1.2.9","instance":"i-1","asked":{}}}"#;
        let Ok(ToNew::From(from)) = serde_json::from_str::<ToNew>(older) else { panic!("an older From reads") };
        assert!(!from.standby);
        let standby = ToNew::From(Predecessor {
            pid: 8,
            version: "1.2.10".into(),
            instance: "i-2".into(),
            asked: Asked::default(),
            standby: true,
        });
        let text = serde_json::to_string(&standby).unwrap();
        assert!(text.contains(r#""standby":true"#), "{text}");
        let Ok(ToNew::From(from)) = serde_json::from_str::<ToNew>(&text) else { panic!("{text}") };
        assert!(from.standby && from.pid == 8);
    }
}
