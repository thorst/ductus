//! See the library's documentation (`lib.rs`).
//!
//!   ductus-service.exe [ARGS]                       under the service manager; ARGS go to the engine
//!   ductus-service.exe --foreground ENGINE [ARGS]   in a terminal or a test: lines on stdin are the
//!                                                   service manager (`stop`, `control 128`), and
//!                                                   stdout says the states it would be told

#[cfg(not(windows))]
fn main() {
    eprintln!("ductus-service is the Windows service's program; on Linux systemd runs the engine");
    std::process::exit(2);
}

#[cfg(windows)]
fn main() {
    windows::main();
}

#[cfg(windows)]
mod windows {
    use ductus_service::NAME;
    use ductus_service::launcher::{Config, End, Event, Log, State, run};
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
    use std::sync::mpsc::channel;
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;
    use windows_service::service::{
        ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
    };
    use windows_service::service_control_handler::{self, ServiceControlHandlerResult, ServiceStatusHandle};
    use windows_service::{define_windows_service, service_dispatcher};

    /// How long a start or stop may go without a progress report before the manager gives up on us.
    const PROGRESS: Duration = Duration::from_secs(30);
    /// How large `service.log` may be at a start before it's set aside.
    const LOG_LIMIT: u64 = 5 << 20;
    /// What this process ends with when it gave up.
    const GAVE_UP: i32 = 70;

    pub fn main() {
        let mut args = std::env::args_os().skip(1).peekable();
        if args.next_if(|a| a == "--foreground").is_some() {
            let Some(engine) = args.next() else {
                eprintln!("--foreground needs the engine's path");
                std::process::exit(2);
            };
            foreground(engine.into(), args.collect());
        }
        if args.peek().is_some_and(|a| a == "--version") {
            println!("ductus-service {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        if let Err(e) = service_dispatcher::start(NAME, ffi_service_main) {
            eprintln!(
                "ductus-service {}: the Windows service manager starts this (`Start-Service {NAME}`); in a \
                 terminal use `ductus run` or `ductus dev` ({e})",
                env!("CARGO_PKG_VERSION")
            );
            std::process::exit(1);
        }
    }

    fn foreground(engine: PathBuf, args: Vec<OsString>) -> ! {
        let (events, arrivals) = channel();
        let asked = events.clone();
        std::thread::spawn(move || {
            for line in std::io::stdin().lines().map_while(Result::ok) {
                let event = match line.trim().split_once(' ') {
                    Some(("control", code)) => code.parse().ok().map(Event::Control),
                    None if line.trim() == "stop" => Some(Event::Stop { on_purpose: true }),
                    _ => None,
                };
                if let Some(event) = event {
                    let _ = asked.send(event);
                }
            }
        });
        let log = match log_file() {
            Ok(file) => Log::new(file),
            Err(e) => {
                eprintln!("the log folder (DUCTUS_LOG_DIR): {e}");
                std::process::exit(2);
            }
        };
        // Read at each start: a test writes another path there, as the installer does in the registry.
        let installed = move || match std::env::var_os("DUCTUS_SERVICE_ENGINE_FILE") {
            Some(file) => std::fs::read_to_string(file).map_or_else(|_| engine.clone(), |p| p.trim().into()),
            None => engine.clone(),
        };
        let config = Config { engine: Box::new(installed), args, log, hangs: log_folder().join("hangs") };
        let end = run(&config, events, &arrivals, &|state| println!("{state:?}"));
        println!("{end:?}");
        std::process::exit(match end {
            End::Stopped(code) => code,
            End::GaveUp => GAVE_UP,
        })
    }

    define_windows_service!(ffi_service_main, service_main);

    const STARTING: u8 = 0;
    const RUNNING: u8 = 1;
    const STOPPING: u8 = 2;
    const DONE: u8 = 3;

    /// What the service manager was told last, told again while it waits (`PROGRESS`).
    struct Status {
        handle: OnceLock<ServiceStatusHandle>,
        phase: AtomicU8,
        checkpoint: AtomicU32,
    }

    impl Status {
        fn report(&self, exit: ServiceExitCode) {
            let Some(handle) = self.handle.get() else { return };
            let phase = self.phase.load(Ordering::SeqCst);
            let waiting = matches!(phase, STARTING | STOPPING);
            let _ = handle.set_service_status(ServiceStatus {
                service_type: ServiceType::OWN_PROCESS,
                current_state: match phase {
                    STARTING => ServiceState::StartPending,
                    RUNNING => ServiceState::Running,
                    STOPPING => ServiceState::StopPending,
                    _ => ServiceState::Stopped,
                },
                controls_accepted: match phase {
                    RUNNING => {
                        ServiceControlAccept::STOP
                            | ServiceControlAccept::SHUTDOWN
                            | ServiceControlAccept::PRESHUTDOWN
                            | ServiceControlAccept::PARAM_CHANGE
                    }
                    _ => ServiceControlAccept::empty(),
                },
                exit_code: exit,
                checkpoint: if waiting { self.checkpoint.fetch_add(1, Ordering::SeqCst) + 1 } else { 0 },
                wait_hint: if waiting { PROGRESS } else { Duration::ZERO },
                process_id: None,
            });
        }

        /// Forward only: a start's `Running` that comes after a stop was asked changes nothing.
        fn becomes(&self, phase: u8) {
            if self.phase.fetch_max(phase, Ordering::SeqCst) < phase {
                self.report(ServiceExitCode::Win32(0));
            }
        }
    }

    fn service_main(_: Vec<OsString>) {
        let (events, arrivals) = channel();
        let status = Arc::new(Status { handle: OnceLock::new(), phase: STARTING.into(), checkpoint: 0.into() });
        let (asked, told) = (events.clone(), status.clone());
        // Runs on the manager's thread: it only passes on.
        let handler = move |control| match control {
            ServiceControl::Stop | ServiceControl::Shutdown | ServiceControl::Preshutdown => {
                told.becomes(STOPPING);
                let _ = asked.send(Event::Stop { on_purpose: control == ServiceControl::Stop });
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::ParamChange => {
                let _ = asked.send(Event::Control(6));
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::UserEvent(code) => {
                let _ = asked.send(Event::Control(code.to_raw()));
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        };
        let Ok(handle) = service_control_handler::register(NAME, handler) else { std::process::exit(GAVE_UP) };
        let _ = status.handle.set(handle);
        status.report(ServiceExitCode::Win32(0));
        let ticking = status.clone();
        std::thread::spawn(move || {
            while ticking.phase.load(Ordering::SeqCst) != DONE {
                std::thread::sleep(PROGRESS / 3);
                if matches!(ticking.phase.load(Ordering::SeqCst), STARTING | STOPPING) {
                    ticking.report(ServiceExitCode::Win32(0));
                }
            }
        });

        let log = match log_file().or_else(|_| std::fs::File::options().write(true).open("NUL")) {
            Ok(file) => Log::new(file),
            Err(_) => std::process::exit(GAVE_UP),
        };
        let config = Config {
            engine: Box::new(installed_engine),
            args: std::env::args_os().skip(1).collect(),
            log,
            hangs: log_folder().join("hangs"),
        };
        let end = run(&config, events, &arrivals, &|state| {
            status.becomes(match state {
                State::Running => RUNNING,
                State::Stopping => STOPPING,
            })
        });
        match end {
            End::Stopped(code) => {
                status.phase.store(DONE, Ordering::SeqCst);
                status.report(match code {
                    0 => ServiceExitCode::Win32(0),
                    code => ServiceExitCode::ServiceSpecific(code as u32),
                });
            }
            // Without a word to the manager: a crash, so the service's recovery settings apply.
            End::GaveUp => std::process::exit(GAVE_UP),
        }
    }

    /// The engine to run: what the installer wrote (`HKLM\SOFTWARE\Ductus`, `Engine`, which only
    /// administrators may change), else ductus.exe beside this program.
    fn installed_engine() -> PathBuf {
        registry_engine().unwrap_or_else(|| {
            let here = std::env::current_exe().unwrap_or_default();
            here.parent().unwrap_or(Path::new(".")).join("ductus.exe")
        })
    }

    fn registry_engine() -> Option<PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let (key, value) = (wide(r"SOFTWARE\Ductus"), wide("Engine"));
        let mut text = vec![0u16; 1024];
        let mut bytes = (text.len() * 2) as u32;
        // SAFETY: NUL-terminated names and a buffer with its size in bytes.
        let failed = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                value.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                text.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        let length = (bytes as usize / 2).checked_sub(1).filter(|n| failed == 0 && *n > 0)?;
        Some(OsString::from_wide(&text[..length]).into())
    }

    /// The engine's log folder: `DUCTUS_LOG_DIR`, default `%ProgramData%\Ductus\logs`.
    fn log_folder() -> PathBuf {
        std::env::var_os("DUCTUS_LOG_DIR").map(PathBuf::from).unwrap_or_else(|| {
            let data = std::env::var_os("ProgramData").unwrap_or_else(|| r"C:\ProgramData".into());
            PathBuf::from(data).join("Ductus").join("logs")
        })
    }

    /// `service.log` in the engine's log folder, added to; a long one set aside first.
    fn log_file() -> std::io::Result<std::fs::File> {
        let folder = log_folder();
        std::fs::create_dir_all(&folder)?;
        let path = folder.join("service.log");
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_LIMIT) {
            let _ = std::fs::rename(&path, folder.join("service.1.log"));
        }
        std::fs::File::options().create(true).append(true).open(&path)
    }
}
