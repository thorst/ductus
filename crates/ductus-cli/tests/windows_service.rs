//! The Windows service without the service manager: `ductus-service.exe --foreground` runs real
//! engines under traffic, and the test is the service manager (lines on its stdin) and the
//! installer (which file the next engine starts from). The installed service itself:
//! `scripts/demo-windows.ps1`.
#![cfg(windows)]

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const DUCTUS: &str = env!("CARGO_BIN_EXE_ductus");

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn wait_until(what: &str, seconds: u64, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(seconds);
    while !done() {
        assert!(Instant::now() < until, "not within {seconds} s: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Killed at the end, however the test ends (the launcher's engines go with it: its job).
struct Running(Child);

impl Running {
    /// Its end (a sender that's refused goes on trying for ever: the limit).
    fn ends_within(&mut self, seconds: u64) {
        wait_until("the process ended", seconds, || self.0.try_wait().unwrap().is_some());
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Site {
    dir: tempfile::TempDir,
    db: String,
    control: String,
    mllp: u16,
    receiver: u16,
}

impl Site {
    fn new(db: String) -> Self {
        // Beside the binary: the "installed" engines are links to it, on the same drive.
        let dir = tempfile::tempdir_in(Path::new(DUCTUS).parent().unwrap()).unwrap();
        let control = format!(r"\\.\pipe\{}", dir.path().file_name().unwrap().to_string_lossy());
        Self { dir, db, control, mllp: free_port(), receiver: free_port() }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    /// The engine's own log files (one a day).
    fn engine_log(&self) -> String {
        let files = std::fs::read_dir(self.path("logs")).unwrap().map(|f| f.unwrap().path());
        files
            .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("ductus"))
            .map(|p| std::fs::read_to_string(p).unwrap_or_default())
            .collect()
    }

    /// As the installer does: a version in a folder of its own, which the next engine runs.
    fn install(&self, version: &str) -> PathBuf {
        let folder = self.path("engines").join(version);
        std::fs::create_dir_all(&folder).unwrap();
        let engine = folder.join("ductus.exe");
        std::fs::hard_link(DUCTUS, &engine).unwrap();
        std::fs::write(self.path("engine.txt"), engine.to_str().unwrap()).unwrap();
        engine
    }

    fn ductus(&self, args: &[&str]) -> (bool, String) {
        let out = Command::new(DUCTUS).args(args).env("DUCTUS_DATABASE_URL", &self.db).output().unwrap();
        let said = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.success(), said)
    }

    fn start(&self, args: &[&str], log: &str) -> Running {
        let out = File::create(self.path(log)).unwrap();
        Running(Command::new(DUCTUS).args(args).stdout(out.try_clone().unwrap()).stderr(out).spawn().unwrap())
    }

    fn send(&self, count: u32, offset: u32, log: &str) -> Running {
        let to = format!("127.0.0.1:{}", self.mllp);
        let (count, offset) = (count.to_string(), offset.to_string());
        let args = ["gen", "--to", &to, "--count", &count, "--offset", &offset, "--patients", "60"];
        self.start(&[&args[..], &["--connections", "2", "--rate", "200"]].concat(), log)
    }

    /// The process that listens for `ductus handover`: the engine in charge.
    fn engine(&self) -> u32 {
        let find = ductus_runtime::handover::windows::engine_at(Path::new(&self.control));
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async { tokio::time::timeout(Duration::from_secs(5), find).await })
            .unwrap_or(Ok(0))
            .unwrap_or(0)
    }
}

/// Stop every thread of process `pid` where it is: a hung engine, as far as anything outside it
/// can tell (it never runs again: the launcher ends it).
fn suspend(pid: u32) {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::Threading::{OpenThread, SuspendThread, THREAD_SUSPEND_RESUME};
    let mut suspended = 0;
    // SAFETY: a snapshot of the system's threads, walked with an entry of the size it says; each
    // handle opened is checked and closed.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        assert_ne!(snapshot, INVALID_HANDLE_VALUE, "{}", std::io::Error::last_os_error());
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == pid {
                let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                if !thread.is_null() {
                    if SuspendThread(thread) != u32::MAX {
                        suspended += 1;
                    }
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
    }
    assert!(suspended > 0, "no thread of pid {pid} could be suspended");
}

/// The pid in `(pid N)` after `after` in what a command said.
fn pid_in(said: &str, after: &str) -> u32 {
    let rest = &said[said.find(after).unwrap_or_else(|| panic!("no `{after}` in: {said}"))..];
    let digits = &rest[rest.find("(pid ").unwrap_or_else(|| panic!("no pid after `{after}`: {said}")) + 5..];
    digits.split(')').next().unwrap().parse().unwrap_or_else(|_| panic!("not a pid after `{after}`: {said}"))
}

#[test]
fn the_service_goes_on_through_an_upgrade_a_bad_version_a_crash_and_a_hang() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let launcher = Path::new(DUCTUS).with_file_name("ductus-service.exe");
    assert!(launcher.exists(), "{} isn't built: `cargo build -p ductus-service`", launcher.display());
    let site = Site::new(db);
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let name = format!("launcher-test-{nanos}");
    let config = format!(
        "name: {name}\nsource: {{ mllp: {{ host: 127.0.0.1, port: {} }} }}\nordering: {{ key: PID-3.1, partitions: 8 }}\ndestinations: {{ receiver: {{ mllp: {{ host: 127.0.0.1, port: {} }} }} }}\n",
        site.mllp, site.receiver
    );
    let yaml = site.path("project").join("interfaces").join(&name).join("interface.yaml");
    std::fs::create_dir_all(yaml.parent().unwrap()).unwrap();
    std::fs::write(&yaml, &config).unwrap();

    let _sink = site.start(&["sink", "--port", &site.receiver.to_string()], "sink.log");
    let received = |n: u32| {
        wait_until(&format!("the receiver has {n}: {}", site.read("sink.log")), 60, || {
            site.read("sink.log").contains(&format!("unique {n} "))
        })
    };
    let first = site.install("1.0.0-aaaa");
    let mut service = Running(
        Command::new(&launcher)
            .arg("--foreground")
            .arg(&first)
            .args(["--root", site.path("project").to_str().unwrap(), "--threads", "1"])
            .args(["--api-listen", &format!("127.0.0.1:{}", free_port())])
            .env("DUCTUS_SERVICE_ENGINE_FILE", site.path("engine.txt"))
            .env("DUCTUS_LOG_DIR", site.path("logs"))
            .env("DUCTUS_CONTROL", &site.control)
            .env("DUCTUS_DATABASE_URL", &site.db)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let mut states = BufReader::new(service.0.stdout.take().unwrap()).lines().map(Result::unwrap);
    assert_eq!(states.next().as_deref(), Some("Running"), "{}\n{}", site.read("logs/service.log"), site.engine_log());
    wait_until("the engine answers", 10, || site.engine() != 0);
    let old = site.engine();

    // An upgrade under traffic: the engine installed now starts beside the one that runs.
    let second = site.install("1.0.1-bbbb");
    let mut sender = site.send(600, 0, "gen-upgrade.log");
    std::thread::sleep(Duration::from_secs(1));
    let (ok, out) = site.ductus(&["handover", "--control", &site.control, "-m", "1.0.1"]);
    assert!(ok, "{out}\n{}\n{}", site.read("logs/service.log"), site.engine_log());
    assert!(out.contains(second.to_str().unwrap()), "from the new version's file: {out}");
    assert!(out.contains("receiving never stopped, sending paused"), "{out}");
    // The new engine's pid from the answer, not the control pipe: Windows names the pipe's first
    // process for as long as any instance is open, and the old engine's may still be when the new
    // one opens its own (`handover::windows::engine_at`; seen in CI and here, the old pid for good).
    let new = pid_in(&out, "handed over to ductus ");
    assert_ne!(new, old, "{out}");
    sender.ends_within(60);
    let sent = site.read("gen-upgrade.log");
    assert!(sent.contains("rejected 0, refused 0,"), "{sent}");
    received(600);
    // The old version's folder can go: nothing runs from it.
    wait_until("the old engine ended", 40, || std::fs::remove_file(&first).is_ok());

    // A version that can't start is refused, and the engine that runs goes on.
    std::fs::write(&yaml, format!("{config}bogus: true\n")).unwrap();
    let (ok, out) = site.ductus(&["handover", "--control", &site.control]);
    assert!(!ok && out.contains("the new engine can't take over") && out.contains("unknown field `bogus`"), "{out}");
    assert!(out.contains(&format!("This engine (pid {new}")) && out.contains("goes on."), "{out}");
    std::fs::write(&yaml, &config).unwrap();

    // A crash under traffic: senders wait on the ports the service kept, none is refused.
    let mut sender = site.send(800, 1000, "gen-crash.log");
    std::thread::sleep(Duration::from_secs(1));
    let killed = Command::new("taskkill").args(["/F", "/PID", &new.to_string()]).output().unwrap();
    assert!(killed.status.success(), "{killed:?}");
    sender.ends_within(60);
    let sent = site.read("gen-crash.log");
    assert!(sent.contains("rejected 0, refused 0,"), "{sent}\n{}", site.read("logs/service.log"));
    received(1400);
    let log = site.read("logs/service.log");
    assert!(log.contains("starting it again in 1 s; senders wait"), "{log}");
    wait_until("the engine started again answers", 10, || site.engine() != 0);

    // A hang: every thread of the engine stopped where it is. The launcher hears nothing more
    // from it (`WATCHDOG=1`), ends it after 30 s, and starts it again as after a crash.
    let hung = site.engine();
    suspend(hung);
    let ended = format!("the engine with pid {hung} hasn't said it works for 30 s: it's hung, ending it");
    wait_until(&format!("the launcher ends the hung engine: {}", site.read("logs/service.log")), 50, || {
        site.read("logs/service.log").contains(&ended)
    });
    wait_until("the engine started again answers", 20, || ![0, hung].contains(&site.engine()));
    let log = site.read("logs/service.log");
    assert!(log.contains(&format!("the engine with pid {hung} ended: hung: silent for 30 s")), "{log}");
    let mut sender = site.send(100, 2000, "gen-hang.log");
    sender.ends_within(60);
    received(1500);
    // What it left (1.2.10): a dump of the hung process (its threads' stacks), and the record of
    // the hang, which the engine started again took at its start (`ductus_runtime::hangs`).
    assert!(log.contains("a dump of it is in"), "{log}");
    let hangs = site.path("logs").join("hangs");
    let dumps: Vec<_> = std::fs::read_dir(&hangs)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("hang-"))
        .collect();
    assert_eq!(dumps.len(), 1, "{dumps:?}");
    assert!(dumps[0].metadata().unwrap().len() > 10_000, "a dump with the threads' stacks");
    let history = std::fs::read_to_string(hangs.join("history")).unwrap_or_default();
    assert_eq!(history.lines().filter(|l| l.ends_with(" watchdog")).count(), 1, "{history}");
    assert!(!hangs.join("new").exists(), "taken by the engine's start");

    // The service manager's stop: clean, said to be on purpose, and the ports close.
    let marker = site.path("logs").join("stopped");
    assert!(!marker.exists());
    writeln!(service.0.stdin.as_mut().unwrap(), "stop").unwrap();
    service.ends_within(60);
    let rest: Vec<String> = states.collect();
    assert_eq!(rest.last().map(String::as_str), Some("Stopped(0)"), "{rest:?}");
    assert_eq!(service.0.wait().unwrap().code(), Some(0));
    assert!(marker.exists());
    assert!(std::net::TcpStream::connect(("127.0.0.1", site.mllp)).is_err(), "nothing listens");
}

/// What a start that fails leaves: the engine's own exit code, no second try, and the ports closed.
#[test]
fn a_start_that_fails_ends_the_service_with_the_engine_s_code() {
    let Ok(db) = std::env::var("DUCTUS_TEST_DATABASE_URL") else { return };
    let launcher = Path::new(DUCTUS).with_file_name("ductus-service.exe");
    let site = Site::new(db);
    let engine = site.install("1.0.0-aaaa");
    let out = Command::new(&launcher)
        .arg("--foreground")
        .arg(&engine)
        .args(["--root", site.path("no-such-project").to_str().unwrap()])
        .env("DUCTUS_LOG_DIR", site.path("logs"))
        .env("DUCTUS_CONTROL", &site.control)
        .env("DUCTUS_DATABASE_URL", &site.db)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1), "{out:?}\n{}", site.read("logs/service.log"));
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "Stopped(1)");
    assert!(site.engine_log().contains("the engine could not start"), "{}", site.engine_log());
}

/// By hand, `run --service` says what it's for.
#[test]
fn the_service_s_engine_is_not_started_by_hand() {
    let out = Command::new(DUCTUS).args(["run", "--service"]).env_remove("DUCTUS_LAUNCHER").output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && said.contains("Start-Service Ductus"), "{said}");
}

/// The installer's step where there is no service to hand over: nothing to do, and no complaint.
#[test]
fn the_installers_step_without_a_service_does_nothing() {
    let installed = Command::new("sc.exe").args(["query", "Ductus"]).output().unwrap().status.success();
    if installed {
        println!("skipped: this computer has a Ductus service, which this would touch");
        return;
    }
    let out = Command::new(env!("CARGO_BIN_EXE_ductus")).args(["service", "upgraded"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}
