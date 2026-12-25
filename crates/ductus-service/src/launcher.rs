//! The launcher: one engine runs (`main`), at times another starts beside it (`next`) or one it
//! replaced is ending. One thread does everything, on what arrives (`Event`): the service
//! manager's wishes, the engines' words, an engine's end.
//!
//! **An engine that crashes is started again here**, on the sockets kept, so senders wait a few
//! seconds instead of being refused (as under systemd). Crashing is ending without saying so first
//! (`EXIT_STATUS=`): the exit code alone can't tell, since Task Manager and `taskkill` end a
//! process with 1, an engine's own code for an error. After `CRASHES` in `WITHIN` the launcher gives up: it ends as a crashed service
//! does, and the service's recovery settings (the installer's: again after a minute, twice) take
//! it from there. An engine that ends by itself with an error on the service's own start isn't
//! started again: the cause needs a person, as before there was a launcher.
//!
//! **An engine that hangs is ended here (1.1.0)**, and so started again as one that crashed: one
//! that said `WATCHDOG=1` (once it runs, every 10 s) and then is silent for `protocol::WATCHDOG`
//! (30 s). Hung, it would keep its database sessions, and with them its interfaces, a cluster's
//! lanes and a standby's turn, however long it hangs. Not while the service stops (a stop may take
//! its time), and not an engine that never said it (one older than the watchdog).
//!
//! **What a hang leaves (1.1.0)**, in the hangs folder (`Config::hangs`, given to the engine as
//! `DUCTUS_HANGS`): a dump of the hung process (`hang-<time>-<pid>.dmp`: its threads' stacks and
//! modules, not its memory, so small and without the messages it held; the newest `DUMPS_KEPT`),
//! written before it's ended, and a line in `new` (`<unix time> watchdog`), which the next engine
//! takes at its start to say, alert and cap (`ductus_runtime::hangs`): the same line systemd's
//! unit writes on Linux.

use crate::protocol::{self, PIPES, ToEngine, ToLauncher, WATCHDOG};
use crate::{eventlog, pipe, sockets};
use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::windows::io::{AsHandle, AsRawHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{CREATE_NO_WINDOW, GetCurrentProcess, TerminateProcess};

/// The engine's exit code for an error that another try may not meet (0: it stopped; 3: another
/// engine runs its interfaces, `ductus_runtime::ownership::REFUSED_EXIT`).
const FAILED: i32 = 1;

/// This many crashes within `WITHIN` and the launcher gives up.
const CRASHES: usize = 5;
const WITHIN: Duration = Duration::from_secs(600);
/// How long an engine that was replaced may go on answering what it has in hand once the one that
/// replaced it ended.
const ENDING: Duration = Duration::from_secs(35);
/// Dumps of hung engines kept in the hangs folder (the newest; each a few MB).
const DUMPS_KEPT: usize = 3;
/// Where the engine finds the hangs folder (`ductus_runtime::hangs::DIR_VAR`).
const HANGS_VAR: &str = "DUCTUS_HANGS";

pub struct Config {
    /// The engine to run: asked at every start, so an upgrade is what runs next.
    pub engine: Box<dyn Fn() -> PathBuf>,
    /// Given to it after `run --service`.
    pub args: Vec<OsString>,
    pub log: Log,
    /// The hangs folder: what a hang leaves (`hang-*.dmp`, `new`), and the engine's stall reports.
    pub hangs: PathBuf,
}

/// What the service manager is told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Running,
    Stopping,
}

/// How the service ended.
#[derive(Debug, PartialEq, Eq)]
pub enum End {
    /// The engine stopped, with this exit code of its own.
    Stopped(i32),
    /// It can't be kept running: the service ends as one that crashed.
    GaveUp,
}

pub enum Event {
    Stop { on_purpose: bool },
    Control(u32),
    Said(u64, ToLauncher),
    Ended(u64, i32),
}

/// The launcher's log (`service.log`): its own few lines, and whatever an engine prints to its
/// console, such as V8's last words before it ends the process.
pub struct Log(File);

impl Log {
    pub fn new(file: File) -> Self {
        Self(file)
    }

    pub fn say(&self, text: &str) {
        // SAFETY: fills in a plain structure.
        let t = unsafe {
            let mut t = std::mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
            t
        };
        let at = format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
        );
        let _ = (&self.0).write_all(format!("{at} {text}\r\n").as_bytes());
    }
}

struct Engine {
    pid: u32,
    to: Sender<ToEngine>,
    process: OwnedHandle,
    ready: bool,
    /// It said it ends by itself (`EXIT_STATUS=`).
    ending: bool,
    /// Started by a handover or after a crash, not by the service's own start.
    again: bool,
    /// When it last said it still works (`WATCHDOG=1`); None: it never did.
    fed: Option<Instant>,
    /// Ended here for being silent that long.
    hung: bool,
}

impl Engine {
    fn tell(&self, value: ToEngine) {
        let _ = self.to.send(value); // an engine that ended: its `Ended` is on its way
    }

    fn kill(&self) {
        // SAFETY: a handle to the process this launcher started.
        unsafe { TerminateProcess(self.process.as_raw_handle(), 1) };
    }
}

struct Launcher<'a> {
    config: &'a Config,
    events: Sender<Event>,
    report: &'a dyn Fn(State),
    engines: HashMap<u64, Engine>,
    started: u64,
    main: Option<u64>,
    /// Started beside `main`, not taken over yet.
    next: Option<u64>,
    /// The two engines of the latest handover: each one's `Peer` goes to the other.
    pair: Option<(u64, u64)>,
    sockets: BTreeMap<String, TcpListener>,
    crashes: Vec<Instant>,
    restart_at: Option<Instant>,
    stopping: bool,
}

/// Run the service: start the engine and serve `arrivals` until it ended. `events` is their sending
/// side, where the service manager's wishes also go.
pub fn run(config: &Config, events: Sender<Event>, arrivals: &Receiver<Event>, report: &dyn Fn(State)) -> End {
    if let Err(e) = end_with_this_process() {
        config.log.say(&format!("an engine would outlive this process if it were killed: {e}"));
    }
    let mut launcher = Launcher {
        config,
        events,
        report,
        engines: HashMap::new(),
        started: 0,
        main: None,
        next: None,
        pair: None,
        sockets: BTreeMap::new(),
        crashes: Vec::new(),
        restart_at: None,
        stopping: false,
    };
    let end = launcher.serve(arrivals);
    launcher.sockets.clear();
    // One that was replaced may still be answering a request.
    let until = Instant::now() + ENDING;
    while !launcher.engines.is_empty() {
        match arrivals.recv_timeout(until.saturating_duration_since(Instant::now())) {
            Ok(Event::Ended(id, _)) => drop(launcher.engines.remove(&id)),
            Ok(_) => {}
            Err(_) => break, // it ends with this process
        }
    }
    end
}

impl Launcher<'_> {
    fn say(&self, text: &str) {
        self.config.log.say(text);
    }

    fn serve(&mut self, arrivals: &Receiver<Event>) -> End {
        match self.start(false) {
            Ok(id) => self.main = Some(id),
            Err(e) => return self.give_up(&e),
        }
        loop {
            let event = match [self.restart_at, self.silent_at()].into_iter().flatten().min() {
                None => arrivals.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => arrivals.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            let end = match event {
                Ok(Event::Stop { on_purpose }) => self.stop(on_purpose),
                Ok(Event::Control(code)) => {
                    match self.main.and_then(|id| self.engines.get(&id)) {
                        Some(engine) => engine.tell(ToEngine::Control(code)),
                        None => self.say(&format!("control {code} ignored: no engine runs (it's being started again)")),
                    }
                    None
                }
                Ok(Event::Said(id, word)) => {
                    self.said(id, word);
                    None
                }
                Ok(Event::Ended(id, code)) => self.ended(id, code),
                Err(RecvTimeoutError::Timeout) if self.restart_at.is_some_and(|at| at <= Instant::now()) => {
                    self.restart_at = None;
                    match self.start(true) {
                        Ok(id) => {
                            self.main = Some(id);
                            None
                        }
                        Err(e) => Some(self.give_up(&e)),
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    self.end_if_silent();
                    None
                }
                // Never: `self.events` is one of its senders.
                Err(RecvTimeoutError::Disconnected) => Some(End::GaveUp),
            };
            if let Some(end) = end {
                return end;
            }
        }
    }

    /// When the service's engine will have been silent for `WATCHDOG`.
    fn silent_at(&self) -> Option<Instant> {
        let engine = self.main.and_then(|id| self.engines.get(&id)).filter(|_| !self.stopping)?;
        Some(engine.fed? + WATCHDOG)
    }

    /// It's hung: end it (its `Ended` follows, and it's started again as one that crashed).
    fn end_if_silent(&mut self) {
        if self.silent_at().is_none_or(|at| at > Instant::now()) {
            return;
        }
        let Some(engine) = self.main.and_then(|id| self.engines.get_mut(&id)) else { return };
        (engine.fed, engine.hung) = (None, true);
        let pid = engine.pid;
        let at = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        // Before it's ended: where each thread was is what says why it hung.
        let dumped = dump(engine.process.as_raw_handle(), pid, &self.config.hangs, at);
        engine.kill();
        self.say(&format!(
            "the engine with pid {pid} hasn't said it works for {} s: it's hung, ending it",
            WATCHDOG.as_secs()
        ));
        match dumped {
            Ok(path) => self.say(&format!("a dump of it is in {}", path.display())),
            Err(e) => self.say(&format!("couldn't write a dump of it: {e}")),
        }
        if let Err(e) = record(&self.config.hangs, at) {
            self.say(&format!(
                "couldn't record the hang in {} (the next engine won't report it): {e}",
                self.config.hangs.display()
            ));
        }
    }

    fn give_up(&self, why: &str) -> End {
        self.say(&format!("giving up: {why}"));
        eventlog::write(eventlog::GAVE_UP, why);
        End::GaveUp
    }

    /// Start the engine installed now, beside `main` if one runs.
    fn start(&mut self, again: bool) -> Result<u64, String> {
        let path = (self.config.engine)();
        let takeover = self.main.is_some();
        let failed = |e: io::Error| format!("couldn't start {}: {e}", path.display());
        let (theirs_read, mut ours_write) = io::pipe().map_err(failed)?;
        let (ours_read, theirs_write) = io::pipe().map_err(failed)?;
        pipe::inherit(&theirs_read, true).map_err(failed)?;
        pipe::inherit(&theirs_write, true).map_err(failed)?;
        let output = || self.config.log.0.try_clone().map_or_else(|_| Stdio::null(), Stdio::from);
        let mut command = Command::new(&path);
        // Where what a hang leaves is, unless the service's environment says.
        if std::env::var_os(HANGS_VAR).is_none() {
            command.env(HANGS_VAR, &self.config.hangs);
        }
        let mut child = command
            .args(["run", "--service"])
            .args(&self.config.args)
            .env(PIPES, pipe::name(&theirs_read, &theirs_write))
            .stdin(Stdio::null())
            .stdout(output())
            .stderr(output())
            // A console of its own, unseen, which what it starts (the type checker) shares.
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(failed)?;
        drop((theirs_read, theirs_write));
        let pid = child.id();
        let process = child.as_handle().try_clone_to_owned().map_err(failed)?;
        let mut kept = Vec::with_capacity(self.sockets.len());
        for (name, socket) in &self.sockets {
            match sockets::duplicate(socket, pid) {
                Ok(described) => kept.push((name.clone(), described)),
                Err(e) => {
                    // Without it the engine would find its own port in use.
                    let _ = child.kill();
                    return Err(format!("couldn't pass {name} to the engine started (pid {pid}): {e}"));
                }
            }
        }
        self.say(&format!(
            "started {} (pid {pid}){}",
            path.display(),
            match (takeover, kept.len()) {
                (true, n) => format!(" beside the running engine, on its {n} listening sockets"),
                (false, 0) => String::new(),
                (false, n) => format!(" on the {n} listening sockets kept for it"),
            }
        ));

        self.started += 1;
        let id = self.started;
        let (to, words) = channel::<ToEngine>();
        // Each engine: a thread that writes to it (it may be slow to read), one that reads, one
        // that waits for its end.
        std::thread::spawn(move || {
            while let Ok(word) = words.recv() {
                if ours_write.write_all(protocol::line(&word).as_bytes()).is_err() {
                    break;
                }
            }
        });
        let (events, (heard, all_heard)) = (self.events.clone(), channel::<()>());
        std::thread::spawn(move || {
            for line in BufReader::new(ours_read).lines() {
                let Ok(line) = line else { break };
                if let Some(word) = protocol::read(&line)
                    && events.send(Event::Said(id, word)).is_err()
                {
                    break;
                }
            }
            drop(heard);
        });
        let events = self.events.clone();
        std::thread::spawn(move || {
            let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
            // Its last words first.
            let _ = all_heard.recv_timeout(Duration::from_secs(2));
            let _ = events.send(Event::Ended(id, code));
        });
        let engine = Engine { pid, to, process, ready: false, ending: false, again, fed: None, hung: false };
        engine.tell(ToEngine::Hello {
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION").into(),
            takeover,
            sockets: kept,
        });
        self.engines.insert(id, engine);
        Ok(id)
    }

    fn stop(&mut self, on_purpose: bool) -> Option<End> {
        self.stopping = true;
        self.restart_at = None;
        match self.main.and_then(|id| self.engines.get(&id)) {
            Some(engine) => {
                engine.tell(ToEngine::Stop { on_purpose });
                None
            }
            None => Some(End::Stopped(0)),
        }
    }

    fn said(&mut self, from: u64, word: ToLauncher) {
        if let ToLauncher::Peer(value) = word {
            let other = match self.pair {
                Some((a, b)) if a == from => b,
                Some((a, b)) if b == from => a,
                _ => return,
            };
            if let Some(engine) = self.engines.get(&other) {
                engine.tell(ToEngine::Peer(value));
            }
            return;
        }
        // Everything else is the service's engine's to say (systemd's `NotifyAccess=main`).
        if self.main != Some(from) {
            return;
        }
        match word {
            ToLauncher::Store { name, socket } => match sockets::open(&socket) {
                Ok(socket) => drop(self.sockets.insert(name, socket)),
                Err(e) => self.say(&format!("couldn't keep the listening socket {name}: {e}")),
            },
            ToLauncher::Remove { name } => drop(self.sockets.remove(&name)),
            ToLauncher::Notify(words) => words.lines().for_each(|word| self.notified(from, word)),
            ToLauncher::StartSuccessor => {
                let started = if self.next.is_some() || self.stopping {
                    Err("another engine is starting, or the service stops".to_string())
                } else {
                    self.start(true)
                };
                let answer = match started {
                    Ok(id) => {
                        self.next = Some(id);
                        self.pair = Some((from, id));
                        let engine = (self.config.engine)().display().to_string();
                        ToEngine::Successor { pid: self.engines[&id].pid, engine }
                    }
                    Err(e) => {
                        self.say(&e);
                        ToEngine::SuccessorFailed(e)
                    }
                };
                if let Some(engine) = self.engines.get(&from) {
                    engine.tell(answer);
                }
            }
            ToLauncher::StopSuccessor => {
                if let Some(next) = self.next.and_then(|id| self.engines.get(&id)) {
                    next.kill();
                }
            }
            ToLauncher::Peer(_) => {}
        }
    }

    fn notified(&mut self, from: u64, word: &str) {
        if word == "READY=1" {
            if let Some(engine) = self.engines.get_mut(&from) {
                engine.ready = true;
                self.config.log.say(&format!("the engine runs (pid {})", engine.pid));
            }
            if !self.stopping {
                (self.report)(State::Running);
            }
        } else if word == "STOPPING=1" {
            // Its own doing too (`ductus drain --stop`): however it ends now, the service stopped.
            self.stopping = true;
            (self.report)(State::Stopping);
        } else if word == "WATCHDOG=1" {
            if let Some(engine) = self.engines.get_mut(&from) {
                engine.fed = Some(Instant::now());
            }
        } else if word.starts_with("EXIT_STATUS=") {
            if let Some(engine) = self.engines.get_mut(&from) {
                engine.ending = true;
            }
        } else if let Some(pid) = word.strip_prefix("MAINPID=")
            && let Some(next) = self.next
            && self.engines.get(&next).is_some_and(|e| e.pid.to_string() == pid)
        {
            self.say(&format!("handed over: the service's engine is pid {pid} now"));
            (self.main, self.next) = (Some(next), None);
            // A stop asked meanwhile went to the one that let go.
            if self.stopping
                && let Some(engine) = self.engines.get(&next)
            {
                engine.tell(ToEngine::Stop { on_purpose: false });
            }
        }
    }

    fn ended(&mut self, id: u64, code: i32) -> Option<End> {
        let engine = self.engines.remove(&id)?;
        let how = match engine.hung {
            true => format!("hung: silent for {} s, ended by the service", WATCHDOG.as_secs()),
            false => exit(code),
        };
        self.say(&format!("the engine with pid {} ended: {how}", engine.pid));
        if let Some((a, b)) = self.pair
            && (a == id || b == id)
        {
            self.pair = None;
            let other = if a == id { b } else { a };
            if let Some(other) = self.engines.get(&other) {
                other.tell(match self.next == Some(id) {
                    true => ToEngine::SuccessorEnded(how.clone()),
                    false => ToEngine::PeerGone,
                });
            }
        }
        if self.next == Some(id) {
            self.next = None;
        }
        if self.main != Some(id) {
            return None;
        }
        self.main = None;
        // One starting beside it was taking over from it: a plain start replaces both.
        if let Some(next) = self.next.take()
            && let Some(next) = self.engines.get(&next)
        {
            next.kill();
        }
        // One that ends by itself ends the service; so does one that ended before it could say so (an
        // option or a setting it can't read). Unless it failed where an engine had been running: the
        // service was fine a moment ago, so it's tried again.
        let first = !engine.ready && !engine.again;
        let own = match engine.ending {
            true => code != FAILED || engine.ready || first,
            false => first && (0..=0xFF).contains(&code),
        };
        if self.stopping || own {
            return Some(End::Stopped(code));
        }
        let now = Instant::now();
        self.crashes.retain(|at| now.duration_since(*at) < WITHIN);
        self.crashes.push(now);
        let what = format!("pid: {}\nended: {how}", engine.pid);
        if first {
            return Some(self.give_up(&format!("the engine crashed before it was running.\n{what}")));
        }
        let crashes = self.crashes.len();
        if crashes >= CRASHES {
            return Some(self.give_up(&format!("the engine crashed {crashes} times within 10 minutes.\n{what}")));
        }
        let wait = Duration::from_secs(1 << (crashes - 1));
        self.say(&format!("starting it again in {} s; senders wait", wait.as_secs()));
        eventlog::write(eventlog::RESTARTED, &format!("{what}\nstarted again in: {} s", wait.as_secs()));
        self.restart_at = Some(now + wait);
        None
    }
}

/// Write a dump of the process (its threads' stacks and modules) to the hangs folder, keeping the
/// newest `DUMPS_KEPT`.
fn dump(process: std::os::windows::io::RawHandle, pid: u32, dir: &std::path::Path, at: u64) -> io::Result<PathBuf> {
    use windows_sys::Win32::System::Diagnostics::Debug::{
        MiniDumpNormal, MiniDumpWithThreadInfo, MiniDumpWithUnloadedModules, MiniDumpWriteDump,
    };
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("hang-{at}-{pid}.dmp"));
    let file = File::create(&path)?;
    // SAFETY: handles to the process this launcher started and to the file just made.
    let ok = unsafe {
        MiniDumpWriteDump(
            process,
            pid,
            file.as_raw_handle(),
            MiniDumpNormal | MiniDumpWithThreadInfo | MiniDumpWithUnloadedModules,
            std::ptr::null(),
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        let e = io::Error::last_os_error();
        drop(file);
        let _ = std::fs::remove_file(&path);
        return Err(e);
    }
    let mut dumps: Vec<PathBuf> = std::fs::read_dir(dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("hang-") && n.ends_with(".dmp"))
        })
        .collect();
    // `hang-<unix time>-<pid>`: by time (the same number of digits until the year 2286).
    dumps.sort();
    for old in dumps.iter().take(dumps.len().saturating_sub(DUMPS_KEPT)) {
        let _ = std::fs::remove_file(old);
    }
    Ok(path)
}

/// The line the next engine takes (`ductus_runtime::hangs`), as systemd's unit writes it on Linux.
fn record(dir: &std::path::Path, at: u64) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut new = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("new"))?;
    new.write_all(format!("{at} watchdog\n").as_bytes())
}

/// "exit code 1"; Windows' own codes (0xC0000005: an access violation) as they're looked up.
fn exit(code: i32) -> String {
    if (0..=0xFFFF).contains(&code) { format!("exit code {code}") } else { format!("exit code 0x{:08X}", code as u32) }
}

/// Put this process, and so everything it starts, in a job that ends with it: if the launcher is
/// killed, no engine is left running without a service.
fn end_with_this_process() -> io::Result<()> {
    // SAFETY: a new job with plain limits; its handle is never closed, so the job ends when this
    // process does.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = size_of_val(&limits) as u32;
        if SetInformationJobObject(job, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size) == 0
            || AssignProcessToJobObject(job, GetCurrentProcess()) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}
