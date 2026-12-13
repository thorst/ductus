//! The engine's side of `ductus-service.exe`, which runs it as the Windows service (the crate
//! `ductus-service` says what that does and why): its words arrive on a thread of their own, ours
//! go out as lines. What systemd is to the engine on Linux: `systemd` keeps the listening sockets
//! there, and `handover` has it start the next engine.

use anyhow::{Context, Result, anyhow, bail};
use ductus_service::protocol::{self, ToEngine, ToLauncher};
use ductus_service::{pipe, sockets};
use serde_json::Value;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::{Mutex, OnceLock};
use tokio::sync::{mpsc, oneshot, watch};

pub use ductus_service::protocol::PIPES;

static LAUNCHER: OnceLock<Launcher> = OnceLock::new();

/// The launcher this engine runs under (None: not the Windows service).
pub fn current() -> Option<&'static Launcher> {
    LAUNCHER.get()
}

/// What the service manager wants, passed on by the launcher.
pub enum Asked {
    /// `on_purpose`: a person or the installer asked, not Windows shutting down.
    Stop { on_purpose: bool },
    /// A control code (`sc.exe control Ductus <code>`).
    Control(u32),
}

/// The answer to `StartSuccessor`: its process and file, or why it couldn't be started.
type Begun = Result<(u32, String), String>;

pub struct Launcher {
    pid: u32,
    takeover: bool,
    write: Mutex<std::fs::File>,
    /// The sockets kept for this engine, until `systemd` takes them.
    kept: Mutex<Vec<(String, TcpListener)>>,
    /// Who waits for the answer to `StartSuccessor`.
    starting: Mutex<Option<oneshot::Sender<Begun>>>,
    /// Where the other engine's words go; dropped once it's gone.
    peer: Mutex<Option<mpsc::UnboundedSender<Value>>>,
    /// The words of the engine taken over from, until `predecessor` takes them.
    from: Mutex<Option<mpsc::UnboundedReceiver<Value>>>,
    /// How the engine started beside this one ended.
    ended: Mutex<watch::Sender<Option<String>>>,
}

/// The engine started beside this one.
pub struct Successor {
    pub pid: u32,
    pub engine: String,
    pub words: mpsc::UnboundedReceiver<Value>,
    pub ended: watch::Receiver<Option<String>>,
}

/// Connect to the launcher over the pipes named in `DUCTUS_LAUNCHER`: call once, before anything
/// else starts a process or listens. `asked` gets the service manager's wishes on the launcher's
/// thread; a launcher that's gone is a stop.
pub fn connect(pipes: &str, asked: impl Fn(Asked) + Send + 'static) -> Result<&'static Launcher> {
    let (read, write) = pipe::inherited(pipes).context("the pipes to ductus-service.exe")?;
    let mut lines = BufReader::new(read).lines();
    let hello = lines.next().transpose().context("reading from ductus-service.exe")?.unwrap_or_default();
    let Some(ToEngine::Hello { pid, version, takeover, sockets: described }) = protocol::read(&hello) else {
        bail!("ductus-service.exe didn't say hello (got {hello:?})");
    };
    let mut kept = Vec::with_capacity(described.len());
    for (name, socket) in described {
        let socket = sockets::open(&socket).with_context(|| format!("the listening socket {name}"))?;
        kept.push((name, socket));
    }
    let (words, from) = mpsc::unbounded_channel();
    let launcher = Launcher {
        pid,
        takeover,
        write: write.into(),
        kept: kept.into(),
        starting: None.into(),
        peer: takeover.then_some(words).into(),
        from: takeover.then_some(from).into(),
        ended: watch::channel(None).0.into(),
    };
    if LAUNCHER.set(launcher).is_err() {
        bail!("connected to ductus-service.exe already");
    }
    let launcher = current().context("just set")?;
    tracing::debug!(pid, version, takeover, "run by ductus-service.exe");
    std::thread::Builder::new().name("launcher".into()).spawn(move || {
        for line in lines.map_while(Result::ok) {
            // A word of a later launcher's: skipped.
            if let Some(word) = protocol::read(&line) {
                launcher.hear(word, &asked);
            }
        }
        tracing::error!("ductus-service.exe is gone: stopping");
        asked(Asked::Stop { on_purpose: false });
    })?;
    Ok(launcher)
}

impl Launcher {
    fn hear(&self, word: ToEngine, asked: &impl Fn(Asked)) {
        let answer = |started| {
            if let Some(waiting) = self.starting.lock().unwrap().take() {
                let _ = waiting.send(started);
            }
        };
        match word {
            ToEngine::Hello { .. } => {}
            ToEngine::Stop { on_purpose } => asked(Asked::Stop { on_purpose }),
            ToEngine::Control(code) => asked(Asked::Control(code)),
            ToEngine::Successor { pid, engine } => answer(Ok((pid, engine))),
            ToEngine::SuccessorFailed(why) => answer(Err(why)),
            ToEngine::SuccessorEnded(how) => {
                self.ended.lock().unwrap().send_replace(Some(how));
                *self.peer.lock().unwrap() = None;
            }
            ToEngine::PeerGone => *self.peer.lock().unwrap() = None,
            ToEngine::Peer(value) => {
                if let Some(words) = self.peer.lock().unwrap().as_ref() {
                    let _ = words.send(value);
                }
            }
        }
    }

    fn say(&self, word: ToLauncher) -> io::Result<()> {
        self.write.lock().unwrap().write_all(protocol::line(&word).as_bytes())
    }

    /// Whether this engine takes over from one that runs.
    pub fn takeover(&self) -> bool {
        self.takeover
    }

    /// The words of the engine taken over from (once).
    pub fn predecessor(&self) -> Option<mpsc::UnboundedReceiver<Value>> {
        self.from.lock().unwrap().take()
    }

    /// The sockets kept for this engine, by name (once).
    pub fn sockets(&self) -> Vec<(String, TcpListener)> {
        std::mem::take(&mut self.kept.lock().unwrap())
    }

    /// Have the launcher keep a copy of this listening socket.
    pub fn store(&self, name: &str, listener: &TcpListener) -> io::Result<()> {
        let socket = sockets::duplicate(listener, self.pid)?;
        self.say(ToLauncher::Store { name: name.into(), socket })
    }

    pub fn remove(&self, name: &str) -> io::Result<()> {
        self.say(ToLauncher::Remove { name: name.into() })
    }

    /// systemd's words: `READY=1`, `STOPPING=1`, `MAINPID=…`.
    pub fn notify(&self, state: &str) -> io::Result<()> {
        self.say(ToLauncher::Notify(state.into()))
    }

    /// Say `value` to the other engine.
    pub fn peer(&self, value: Value) -> io::Result<()> {
        self.say(ToLauncher::Peer(value))
    }

    /// Start the engine installed now beside this one.
    pub async fn start_successor(&self) -> Result<Successor> {
        let (answer, answered) = oneshot::channel();
        let (heard, words) = mpsc::unbounded_channel();
        let (over, ended) = watch::channel(None);
        *self.starting.lock().unwrap() = Some(answer);
        *self.peer.lock().unwrap() = Some(heard);
        *self.ended.lock().unwrap() = over;
        self.say(ToLauncher::StartSuccessor).context("asking ductus-service.exe")?;
        let (pid, engine) = answered.await.context("ductus-service.exe is gone")?.map_err(|why| anyhow!(why))?;
        Ok(Successor { pid, engine, words, ended })
    }

    pub fn stop_successor(&self) {
        let _ = self.say(ToLauncher::StopSuccessor);
    }
}
