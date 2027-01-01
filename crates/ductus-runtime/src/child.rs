//! `isolation: process`: an interface's code runs in a child process of its own (`ductus isolate`,
//! hidden), so what kills a process there (V8 out of memory past the runaway guard, a crash in
//! native code) ends that child, not the engine and every other interface with it.
//!
//! The engine starts one child per such interface (its one worker thread: `workers` must be 1) and
//! talks to it in JSON lines: requests on the child's stdin, answers on its stdout; the child's log
//! lines (its code's `console` among them) come on its stderr and go into the engine's log. When
//! the child ends, the messages in it are retried once a new one runs (back-off 1 s doubling to
//! 30 s); one that was in it at its last three ends is quarantined, as the likely cause.
//!
//! The child loads the interface from the project on disk. It must be the code the engine
//! recorded: a restarted child whose files differ (edited without a reload) isn't used; the
//! messages wait until a reload or deploy starts the new code.

use anyhow::{Context, Result, anyhow, bail};
use ductus_core::InterfaceConfig;
use ductus_script::{Cause, CodeFile, Runaway};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{ChildStdin, ChildStdout};
use tokio::sync::{mpsc, oneshot};

/// A message in the child at this many of its ends in a row is quarantined.
const ENDS_TO_QUARANTINE: u32 = 3;
const FIRST_BACKOFF: Duration = Duration::from_secs(1);
const MAX_BACKOFF: Duration = Duration::from_secs(30);

/// Engine to child: run `function` (its index in `config.functions()`) on `input`.
#[derive(Serialize, Deserialize)]
struct Request {
    id: u64,
    function: usize,
    input: String,
    meta: Option<String>,
}

/// Child to engine, one per line.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Said {
    /// The code loaded: the files it loaded (as `Isolate::code_files` has them, less the hashes,
    /// which the engine computes).
    Ready(Vec<File>),
    /// It didn't load (the child ends).
    Failed(String),
    /// A request's answer: what the function returned.
    Done { id: u64, output: Option<String> },
    /// It threw (`{e:#}`: the markers and stack, as in the engine).
    Threw { id: u64, error: String },
    /// It ran away and was stopped.
    RanAway { id: u64, cause: Stopped },
}

#[derive(Serialize, Deserialize)]
struct File {
    path: PathBuf,
    text: String,
    imports: Vec<PathBuf>,
}

#[derive(Serialize, Deserialize, Clone, Copy)]
#[serde(rename_all = "snake_case")]
enum Stopped {
    TimeoutMs(u64),
    HeapMb(usize),
}

/// Where a transform's answer goes.
type Answer = oneshot::Sender<Result<Option<String>>>;

/// What a transform waits for.
struct Asked {
    function: usize,
    input: String,
    meta: Option<String>,
    answer: Answer,
}

/// An interface's child, as its workers hold it. Dropped by the last of them (the interface
/// replaced, removed or the engine stopping): the child is let go.
pub(crate) struct Process {
    asked: mpsc::UnboundedSender<Asked>,
}

impl Process {
    /// Start `config`'s child in environment `env` and wait for its code to load: the files it
    /// loaded (its code version's). Call on a worker thread (a `LocalSet`).
    pub(crate) async fn start(config: &InterfaceConfig, env: &str) -> Result<(Rc<Process>, Vec<CodeFile>)> {
        let launch =
            Launch { interface: config.name.clone(), root: absolute(config.project_root()), env: env.to_string() };
        let (running, files) = launch.spawn().await?;
        let (asked, waiting) = mpsc::unbounded_channel();
        let hashes = files.iter().map(|f| f.hash).collect();
        tokio::task::spawn_local(supervise(launch, running, hashes, waiting));
        Ok((Rc::new(Process { asked }), files))
    }

    /// Run `function` on `input` in the child, as `Script::transform` does in an isolate.
    pub(crate) async fn transform(&self, function: usize, input: &str, meta: Option<&str>) -> Result<Option<String>> {
        let (answer, answered) = oneshot::channel();
        let asked = Asked { function, input: input.to_string(), meta: meta.map(str::to_string), answer };
        self.asked.send(asked).map_err(|_| anyhow!("{} its code's process has stopped", ductus_script::TRANSIENT))?;
        answered.await.map_err(|_| anyhow!("{} its code's process has stopped", ductus_script::TRANSIENT))?
    }
}

/// `root` as an absolute path: the engine's own may be `.`, and the process list should say which
/// project a child runs.
fn absolute(root: &Path) -> PathBuf {
    std::path::absolute(root).unwrap_or_else(|_| root.to_path_buf())
}

/// How to start an interface's child.
struct Launch {
    interface: String,
    root: PathBuf,
    env: String,
}

/// A child that loaded its code.
struct Running {
    child: tokio::process::Child,
    stdin: ChildStdin,
    stdout: Lines<BufReader<ChildStdout>>,
}

impl Launch {
    /// Start a child and wait until its code has loaded.
    async fn spawn(&self) -> Result<(Running, Vec<CodeFile>)> {
        let program = this_program()?;
        let mut child = tokio::process::Command::new(program)
            .arg("isolate")
            .arg("--root")
            .arg(&self.root)
            .arg("--env")
            .arg(&self.env)
            .arg("--interface")
            .arg(&self.interface)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("starting its code's process")?;
        let (Some(stdin), Some(stdout), Some(stderr)) = (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            bail!("its code's process has no pipes");
        };
        tokio::task::spawn_local(relay(self.interface.clone(), stderr));
        let mut stdout = BufReader::new(stdout).lines();
        loop {
            let Some(line) = stdout.next_line().await.context("reading from its code's process")? else {
                let status = child.wait().await.map(|s| s.to_string()).unwrap_or_else(|e| e.to_string());
                bail!("its code's process ended before its code loaded ({status}); the lines before say why");
            };
            match serde_json::from_str::<Said>(&line) {
                Ok(Said::Ready(files)) => {
                    let files = files
                        .into_iter()
                        .map(|f| CodeFile {
                            hash: sha2::Sha256::digest(&f.text).into(),
                            path: f.path,
                            text: f.text,
                            imports: f.imports,
                        })
                        .collect();
                    return Ok((Running { child, stdin, stdout }, files));
                }
                Ok(Said::Failed(error)) => bail!("{error}"),
                _ => tracing::warn!(interface = %self.interface, %line, "its code's process said something unexpected"),
            }
        }
    }
}

/// The running binary, to start again as the child. On Linux `/proc/self/exe`: the binary this
/// engine runs even after an upgrade has replaced the file.
fn this_program() -> Result<PathBuf> {
    if cfg!(target_os = "linux") {
        return Ok(PathBuf::from("/proc/self/exe"));
    }
    std::env::current_exe().context("finding the ductus binary to start its code's process")
}

/// The child's log lines (`LEVEL target: message`, no time), into the engine's log at their level.
async fn relay(interface: String, stderr: tokio::process::ChildStderr) {
    let mut lines = BufReader::new(stderr).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let (level, rest) = line.trim_start().split_once(' ').unwrap_or(("INFO", line.as_str()));
        let rest = rest.trim_start();
        match level {
            "ERROR" => tracing::error!(%interface, "{rest}"),
            "WARN" => tracing::warn!(%interface, "{rest}"),
            "DEBUG" => tracing::debug!(%interface, "{rest}"),
            "TRACE" => tracing::trace!(%interface, "{rest}"),
            _ => tracing::info!(%interface, "{rest}"),
        }
    }
}

/// A message's identity across its retries (the same function on the same input).
fn key(function: usize, input: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::hash::DefaultHasher::new();
    (function, input).hash(&mut hasher);
    hasher.finish()
}

/// Serve the workers' requests through the child until they're all gone, starting a new child
/// when it ends.
async fn supervise(
    launch: Launch,
    mut running: Running,
    hashes: Vec<[u8; 32]>,
    mut waiting: mpsc::UnboundedReceiver<Asked>,
) {
    let name = launch.interface.as_str();
    // Each message in the child at its ends, by `key`: how many in a row.
    let mut ends: HashMap<u64, u32> = HashMap::new();
    let mut next = 0u64;
    loop {
        // By request id: the message's `key` and who waits for its answer.
        let mut pending: HashMap<u64, (u64, Answer)> = HashMap::new();
        let ended = loop {
            tokio::select! {
                asked = waiting.recv() => {
                    let Some(asked) = asked else {
                        // Every worker has ended: closing its stdin ends the child.
                        drop(running.stdin);
                        if tokio::time::timeout(Duration::from_secs(5), running.child.wait()).await.is_err() {
                            let _ = running.child.kill().await;
                        }
                        return;
                    };
                    next += 1;
                    let request = Request { id: next, function: asked.function, input: asked.input, meta: asked.meta };
                    let mut line = serde_json::to_string(&request).expect("a request is JSON");
                    line.push('\n');
                    pending.insert(next, (key(request.function, &request.input), asked.answer));
                    if let Err(e) = running.stdin.write_all(line.as_bytes()).await {
                        break format!("writing to it failed: {e}");
                    }
                }
                line = running.stdout.next_line() => {
                    let line = match line {
                        Ok(Some(line)) => line,
                        Ok(None) | Err(_) => {
                            let status = running.child.wait().await;
                            break status.map(|s| s.to_string()).unwrap_or_else(|e| e.to_string());
                        }
                    };
                    let (id, result) = match serde_json::from_str::<Said>(&line) {
                        Ok(Said::Done { id, output }) => (id, Ok(output)),
                        Ok(Said::Threw { id, error }) => (id, Err(anyhow!("{error}"))),
                        Ok(Said::RanAway { id, cause }) => {
                            let cause = match cause {
                                Stopped::TimeoutMs(ms) => Cause::Timeout(Duration::from_millis(ms)),
                                Stopped::HeapMb(mb) => Cause::Heap(mb),
                            };
                            (id, Err(Runaway { interface: None, cause }.into()))
                        }
                        _ => {
                            tracing::warn!(interface = %name, %line, "its code's process said something unexpected");
                            continue;
                        }
                    };
                    if let Some((key, answer)) = pending.remove(&id) {
                        ends.remove(&key);
                        let _ = answer.send(result);
                    }
                }
            }
        };
        // The child ended: what was in it waits for the next, unless it was in it every time.
        let mut blamed = 0;
        for (_, (key, answer)) in pending {
            let times = ends.entry(key).or_default();
            *times += 1;
            let error = if *times >= ENDS_TO_QUARANTINE {
                ends.remove(&key);
                blamed += 1;
                anyhow!(
                    "its code's process ended {ENDS_TO_QUARANTINE} times in a row with this message in it (last: {ended})"
                )
            } else {
                anyhow!(
                    "{} its code's process ended ({ended}); tried again once it's restarted",
                    ductus_script::TRANSIENT
                )
            };
            let _ = answer.send(Err(error));
        }
        if ends.len() > 10_000 {
            ends.clear(); // messages retried and since answered elsewhere, or gone: forget them
        }
        tracing::error!(interface = %name, %ended, quarantined = blamed, "its code's process ended; starting a new one");
        // Start the next. Meanwhile transforms fail as temporary, so the workers wait and retry.
        let mut backoff = FIRST_BACKOFF;
        running = loop {
            let wait = tokio::time::sleep(backoff);
            tokio::pin!(wait);
            loop {
                tokio::select! {
                    _ = &mut wait => break,
                    asked = waiting.recv() => match asked {
                        None => return,
                        Some(asked) => {
                            let _ = asked.answer.send(Err(anyhow!("{} its code's process is restarting", ductus_script::TRANSIENT)));
                        }
                    },
                }
            }
            backoff = (backoff * 2).min(MAX_BACKOFF);
            match launch.spawn().await {
                Ok((running, files)) if files.iter().map(|f| f.hash).eq(hashes.iter().copied()) => {
                    tracing::info!(interface = %name, "its code's process runs again");
                    break running;
                }
                Ok(_) => tracing::error!(
                    interface = %name,
                    "its code's files changed on disk since it was loaded: the new process isn't used; reload or deploy to run them (its messages wait)"
                ),
                Err(e) => {
                    tracing::error!(interface = %name, error = %format!("{e:#}"), "its code's process didn't start; trying again")
                }
            }
        };
    }
}

/// `ductus isolate`: the child's side. Loads `interface` from the project at `root` in environment
/// `env`, says it's ready, then answers requests until its stdin closes. Call on the engine's
/// multi-threaded runtime (lookups run there, the code on a thread of its own).
pub async fn serve(root: &Path, env: &str, interface: &str) -> Result<()> {
    let loaded = async {
        let env = ductus_core::Environment::load(root, env)?;
        let config = crate::load_interfaces(root, &env)?
            .into_iter()
            .find(|c| c.name == interface)
            .with_context(|| format!("no interface named `{interface}` in {}", root.join("interfaces").display()))?;
        let resources = ductus_core::Resources::load(root, &env)?;
        let settings = ductus_core::settings::Settings::load(root)?;
        let certificates = crate::tls::Certificates::load(&resources.certificates)?;
        let consoles = Arc::new(ductus_core::console::Consoles::new(env.console()));
        let shared = crate::services::SharedServices::new(env, &resources, &certificates)?
            .fetch_allow(settings.fetch_destinations()?)
            .lookups_of(&settings.lookups)
            .with_consoles(consoles);
        anyhow::Ok((config, Arc::new(shared), settings.isolates.heap_mb))
    };
    let (config, shared, heap_mb) = match loaded.await {
        Ok(loaded) => loaded,
        Err(e) => {
            say(&Said::Failed(format!("{e:#}"))).await?;
            return Ok(());
        }
    };
    let (done, result) = oneshot::channel();
    std::thread::Builder::new()
        .name(format!("{interface}-process"))
        .stack_size(crate::THREAD_STACK)
        .spawn(move || {
            let served = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(anyhow::Error::from)
                .and_then(|runtime| tokio::task::LocalSet::new().block_on(&runtime, run_code(config, shared, heap_mb)));
            let _ = done.send(served);
        })
        .context("starting the thread that runs the code")?;
    result.await.context("the code's thread ended without an answer")?
}

/// Write one line to the engine.
async fn say(said: &Said) -> Result<()> {
    let mut line = serde_json::to_string(said).expect("JSON");
    line.push('\n');
    let mut stdout = tokio::io::stdout();
    stdout.write_all(line.as_bytes()).await?;
    stdout.flush().await?;
    Ok(())
}

/// On the code's thread: load it, then run each request in a task of its own (as a worker thread
/// runs its transforms: a slow lookup doesn't hold up the others).
async fn run_code(config: InterfaceConfig, shared: Arc<crate::services::SharedServices>, heap_mb: usize) -> Result<()> {
    let services = crate::services::EngineServices::new(shared, Default::default());
    let consoles = services.consoles();
    let mut isolate = ductus_script::Isolate::with_inspector(Some(Rc::new(services)), heap_mb, false);
    isolate.console_to_log(config.project_root(), consoles);
    let functions = config.functions();
    let loaded = isolate.add_functions(&ductus_script::Function::all(&functions), config.timeout).await;
    let (interface, ids) = match loaded {
        Ok(loaded) => loaded,
        Err(e) => return say(&Said::Failed(format!("{e:#}"))).await,
    };
    isolate.name_interface(interface, &config.name);
    let files = match isolate.code_files(&config.modules()) {
        Ok(files) => files,
        Err(e) => return say(&Said::Failed(format!("telling which files its code loaded: {e:#}"))).await,
    };
    isolate.forget_code_files();
    say(&Said::Ready(files.into_iter().map(|f| File { path: f.path, text: f.text, imports: f.imports }).collect()))
        .await?;

    let host = Rc::new(RefCell::new(isolate));
    let kick = Rc::new(tokio::sync::Notify::new());
    let interrupted = Rc::new(tokio::sync::watch::Sender::new(None));
    tokio::task::spawn_local(crate::worker::drive_event_loop(
        format!("{}-process", config.name),
        host.clone(),
        kick.clone(),
        interrupted.clone(),
    ));
    let scripts: Vec<Option<crate::worker::InIsolate>> = ids
        .iter()
        .map(|id| {
            Some(crate::worker::InIsolate {
                host: host.clone(),
                interface,
                function: (*id)?,
                kick: kick.clone(),
                interrupted: interrupted.clone(),
                loading: Default::default(),
            })
        })
        .collect();

    // One writer, so answers don't interleave.
    let (answers, mut written) = mpsc::unbounded_channel::<Said>();
    let writer = tokio::task::spawn_local(async move {
        while let Some(said) = written.recv().await {
            if say(&said).await.is_err() {
                return; // the engine is gone
            }
        }
    });
    let mut requests = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = requests.next_line().await? {
        let request: Request = serde_json::from_str(&line).context("reading the engine's request")?;
        let Some(Some(script)) = scripts.get(request.function).cloned() else {
            let _ = answers.send(Said::Threw { id: request.id, error: format!("no function {}", request.function) });
            continue;
        };
        let answers = answers.clone();
        tokio::task::spawn_local(async move {
            let id = request.id;
            let said = match script.transform(&request.input, request.meta.as_deref()).await {
                Ok(output) => Said::Done { id, output },
                Err(e) => match e.downcast_ref::<Runaway>() {
                    Some(runaway) => Said::RanAway {
                        id,
                        cause: match runaway.cause {
                            Cause::Timeout(budget) => Stopped::TimeoutMs(budget.as_millis() as u64),
                            Cause::Heap(mb) => Stopped::HeapMb(mb),
                        },
                    },
                    None => Said::Threw { id, error: format!("{e:#}") },
                },
            };
            let _ = answers.send(said);
        });
    }
    // The engine let go: what's in flight isn't wanted any more.
    drop(answers);
    writer.abort();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_said_reads_back() {
        let said = Said::RanAway { id: 7, cause: Stopped::TimeoutMs(250) };
        let line = serde_json::to_string(&said).unwrap();
        assert_eq!(line, r#"{"ran_away":{"id":7,"cause":{"timeout_ms":250}}}"#);
        assert!(matches!(
            serde_json::from_str(&line).unwrap(),
            Said::RanAway { id: 7, cause: Stopped::TimeoutMs(250) }
        ));
        let request = Request { id: 1, function: 0, input: "MSH|".into(), meta: None };
        assert_eq!(serde_json::to_string(&request).unwrap(), r#"{"id":1,"function":0,"input":"MSH|","meta":null}"#);
    }

    #[test]
    fn a_message_is_known_across_its_retries() {
        assert_eq!(key(0, "MSH|a"), key(0, "MSH|a"));
        assert_ne!(key(0, "MSH|a"), key(1, "MSH|a"));
        assert_ne!(key(0, "MSH|a"), key(0, "MSH|b"));
    }
}
