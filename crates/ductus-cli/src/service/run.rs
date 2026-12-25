//! `ductus run --service`: the engine as the Windows service runs it.
//!
//! The service manager runs `ductus-service.exe` (the crate `ductus-service`), which starts this
//! and stays: it keeps the listening sockets between engines, starts the next one beside this one
//! for a handover (an upgrade, a deploy), and starts one again after a crash. Here it's
//! `ductus run` connected to it (`ductus_runtime::launcher`), with logs in files, since a service
//! has no console, and what Windows tools watch also in the Event Log (`eventlog.rs`).
//!
//! The service manager's Stop, Shutdown and Preshutdown are the clean stop a signal asks for on
//! Linux. A Stop (a person, `Stop-Service`, the installer) leaves a `stopped` file in the log
//! folder; the next start removes it. An upgrade that finds it leaves the service stopped: an
//! engine stopped on purpose stays stopped. Windows shutting down leaves none.
//!
//! With `--standby` (the official build's automatic failover, 1.2.10) the service runs while the
//! standby waits (`ductus_runtime::standby`): it says it's running, Stop ends the wait, and an
//! upgrade or a reload replaces it with a standby on the version installed now.
//!
//! `paramchange` (`sc.exe control Ductus paramchange`) is a reload, as `systemctl reload` is on
//! Linux: the project as it is now applied in place where it can (`ductus_runtime::reload`), else
//! by the handover. Control 128 (`sc.exe control Ductus 128`) is always the handover, without an
//! answer: `ductus handover` asks over the control pipe and says how it went.

use super::eventlog::{self, EventLogLayer};
use crate::RunArgs;
use anyhow::{Context, Result};
use ductus_runtime::launcher::{self, Asked};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use tokio_util::sync::CancellationToken;

/// `sc.exe control Ductus paramchange`.
const PARAM_CHANGE: u32 = 6;
/// The service's own control code for the full handover (user-defined codes are 128-255).
const HANDOVER: u32 = 128;

/// Run the engine for ductus-service.exe; the process's exit code (0, 1, or 3 for a refused
/// start), which it passes on to the service manager.
pub fn run(args: RunArgs) -> Result<i32> {
    let pipes = std::env::var(launcher::PIPES).ok().context(
        "`--service` is for the Windows service, which ductus-service.exe runs (`Start-Service Ductus`); in a \
         terminal use `ductus run` (or `ductus dev`)",
    )?;
    let logs = log_to_files(context(&args))?;
    // Cancelled once: every engine in the process heeds it.
    let stop = CancellationToken::new();
    let asked = {
        let stop = stop.clone();
        move |asked| match asked {
            Asked::Stop { on_purpose } => {
                if !stop.is_cancelled() {
                    tracing::info!(on_purpose, "the service manager asked the service to stop");
                    if on_purpose {
                        mark_stopped(true);
                    }
                    stop.cancel();
                }
            }
            Asked::Control(PARAM_CHANGE) => {
                ductus_runtime::handover::reload("the service manager (paramchange)");
            }
            Asked::Control(HANDOVER) => {
                ductus_runtime::handover::handover("the service manager (control 128)");
            }
            Asked::Control(code) => tracing::debug!(code, "a control this version doesn't know"),
        }
    };
    let launcher = launcher::connect(&pipes, asked)?;
    let takeover = launcher.takeover();
    if !takeover {
        mark_stopped(false);
    }

    let reached_running = Arc::new(AtomicBool::new(false));
    let reached = reached_running.clone();
    let runtime = ductus_runtime::runtime()?;
    let standby = args.standby;
    let result = runtime.block_on(async {
        // Each start's settings (a standby's are read again before each start it makes): the
        // service's stop, the engine to take over from (the first start only: the launcher passes
        // it once), and when it's running.
        let make = || {
            let (root, database_url, mut options) = args.clone().parts()?;
            options.stop_request = Some(stop.clone());
            options.takeover = ductus_runtime::handover::Takeover::launched();
            let reached = reached.clone();
            options.on_started = Some(Box::new(move || reached.store(true, Ordering::SeqCst)));
            Ok((root, database_url, options))
        };
        if standby {
            // A standby (the official build's automatic failover): the service runs while it
            // waits, and its engine starts once nothing else runs this environment.
            return ductus_runtime::standby::standby(make).await;
        }
        let (root, database_url, options) = make()?;
        ductus_runtime::run(&root, &database_url, options).await
    });
    let started = reached_running.load(Ordering::SeqCst);
    // Said once, with the event it is in the Event Log (`eventlog::map`).
    let failed = if started { eventlog::ENDED_ON_ERROR } else { eventlog::COULD_NOT_START };
    let exit = match &result {
        Ok(()) => 0,
        // Another engine runs these interfaces: the same code as on Linux. Not started again, so it
        // waits for a person, as it should.
        Err(e) if e.is::<ductus_runtime::ownership::Refused>() => {
            tracing::error!(error = %e, "{failed}");
            ductus_runtime::ownership::REFUSED_EXIT
        }
        // Ended for hanging too often: the service stays stopped, for a person (1.2.10).
        Err(e) if e.is::<ductus_runtime::hangs::HungTooOften>() => {
            tracing::error!(error = %e, "{failed}");
            ductus_runtime::hangs::HUNG_EXIT
        }
        // It never was the service's engine: the one that runs goes on, and says why this one
        // couldn't take over.
        Err(e) if takeover && !started => {
            tracing::warn!(error = %format!("{e:#}"), "this engine couldn't take over: it ends");
            1
        }
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "{failed}");
            1
        }
    };
    // Not a crash: the service doesn't start the engine again.
    if let Err(e) = launcher.notify(&format!("EXIT_STATUS={exit}")) {
        tracing::debug!(error = %e, "ductus-service.exe is gone");
    }
    // The last lines written, and no waiting for a thread that won't end.
    runtime.shutdown_background();
    drop(logs);
    Ok(exit)
}

/// The log folder: `DUCTUS_LOG_DIR`, default `%ProgramData%\Ductus\logs` (where the installer
/// looks for the `stopped` marker).
pub fn log_dir() -> PathBuf {
    std::env::var_os("DUCTUS_LOG_DIR").map(PathBuf::from).unwrap_or_else(|| super::data_dir().join("logs"))
}

/// Leave (or remove) the marker that says the service was stopped on purpose.
fn mark_stopped(stopped: bool) {
    let marker = log_dir().join(super::STOPPED_MARKER);
    let result = if stopped {
        std::fs::write(&marker, format!("stopped by the service manager at {}\n", chrono::Local::now().to_rfc3339()))
    } else {
        match std::fs::remove_file(&marker) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        }
    };
    if let Err(e) = result {
        tracing::warn!(error = %e, marker = %marker.display(), "couldn't update the marker an upgrade reads to keep a stopped service stopped");
    }
}

/// What the Event Log's start event says besides the version: where the project and database are.
fn context(args: &RunArgs) -> String {
    let database = args.database_url.as_deref().map(without_login).unwrap_or_else(|| "(not set)".into());
    let project = match (&args.releases, &args.root) {
        (Some(releases), _) => format!("releases deployed here, unpacked into {}", releases.display()),
        (None, Some(root)) => root.display().to_string(),
        (None, None) => ".".into(),
    };
    format!("project: {project}\ndatabase: {database}\nenvironment: {}", args.env)
}

/// A database URL without its user and password: `postgres://host:5432/db`.
fn without_login(url: &str) -> String {
    let url = url.split('?').next().unwrap_or(url);
    match (url.find("://"), url.rfind('@')) {
        (Some(scheme), Some(at)) if at > scheme => format!("{}{}", &url[..scheme + 3], &url[at + 1..]),
        _ => url.to_string(),
    }
}

/// Daily log files in the log folder, the last 14 kept; what Windows tools watch also goes to the
/// Event Log.
fn log_to_files(context: String) -> Result<tracing_appender::non_blocking::WorkerGuard> {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;
    let dir = log_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("creating the log folder {}", dir.display()))?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("ductus")
        .filename_suffix("log")
        .max_log_files(14)
        .build(&dir)
        .with_context(|| format!("opening the log in {}", dir.display()))?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    // The filter applies to both: the Event Log only ever sees lines the files have.
    tracing_subscriber::registry()
        .with(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,sqlx=warn,rustls_platform_verifier=off,tiberius=error,script=debug".into()),
        )
        .with(tracing_subscriber::fmt::layer().with_ansi(false).with_writer(writer))
        .with(EventLogLayer::new(context))
        .init();
    // A panic in a service has no console to print to.
    std::panic::set_hook(Box::new(|info| tracing::error!("{info}")));
    Ok(guard)
}

#[cfg(test)]
mod tests {
    #[test]
    fn database_urls_are_said_without_their_login() {
        assert_eq!(
            super::without_login("postgres://u:secret@db1:5432/ductus?sslmode=verify-full"),
            "postgres://db1:5432/ductus"
        );
        assert_eq!(super::without_login("postgresql://db1/ductus"), "postgresql://db1/ductus");
    }
}
