//! `ductus service upgraded`: the installer's last step of an upgrade, run by the version it just
//! installed while the old one still runs. The running engine hands over to the new one (nothing is
//! refused, `ductus_runtime::handover`); once this succeeded the installer removes the old version's
//! folder. A failure makes the installer undo everything it did, and the old engine never stopped.

use super::eventlog::{self, Kind as Event};
use super::{NAME, STOPPED_MARKER, account, messages as id, run};
use anyhow::{Context, Result, bail};
use ductus_runtime::handover;
use std::ffi::OsStr;
use std::time::{Duration, Instant};
use windows_service::service::{Service, ServiceAccess, ServiceState};
use windows_service::service_manager::{ServiceManager, ServiceManagerAccess};
use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

/// How long the engine that handed over may take to end: it answers what it has in hand first.
const ENDS_WITHIN: Duration = Duration::from_secs(60);

pub async fn upgraded(timeout: Duration) -> Result<()> {
    let manager = ServiceManager::local_computer(None::<&str>, ServiceManagerAccess::CONNECT)
        .context("connecting to the service manager")?;
    let service = match manager.open_service(NAME, ServiceAccess::QUERY_STATUS | ServiceAccess::START) {
        Ok(s) => s,
        Err(windows_service::Error::Winapi(e)) if e.raw_os_error() == Some(account::NO_SUCH_SERVICE) => return Ok(()),
        Err(e) => return Err(e).context("opening the Ductus service"),
    };
    let result = put_in_charge(&service, timeout).await;
    if let Err(e) = &result {
        let text = format!("version: {}\nerror: {e:#}", env!("CARGO_PKG_VERSION"));
        eventlog::write(Event::Error, id::UPGRADE_UNDONE, &[&text]);
    }
    result
}

async fn put_in_charge(service: &Service, timeout: Duration) -> Result<()> {
    let until = Instant::now() + timeout;
    let state = loop {
        match service.query_status()?.current_state {
            ServiceState::StartPending | ServiceState::StopPending if Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            state => break state,
        }
    };
    if state != ServiceState::Running {
        // Stopped on purpose, it stays stopped; otherwise (it had failed) the new version is tried,
        // as a start: how that goes isn't the installer's to wait for.
        if !run::log_dir().join(STOPPED_MARKER).exists() && super::data_dir().join("ductus.env").exists() {
            let _ = service.start(&[] as &[&OsStr]);
        }
        return Ok(());
    }
    let control = handover::default_control();
    // Only for engines before 1.0.0, whose answer doesn't say their pid: the pipe may name an
    // engine that handed over earlier (`engine_at`).
    let named = handover::windows::engine_at(&control)
        .await
        .with_context(|| format!("asking the running engine to hand over, at {}", control.display()))?;
    let request = handover::Request {
        timeout_secs: timeout.as_secs(),
        asked: handover::Asked {
            by: Some("the Windows installer".into()),
            reason: Some(format!("upgrade to Ductus {}", env!("CARGO_PKG_VERSION"))),
            ..Default::default()
        },
        ..Default::default()
    };
    let done = handover::ask(&control, &request, |line| println!("{line}")).await?;
    if !done.ok {
        bail!("{}", done.text);
    }
    println!("{}", done.text);
    let old = done.pid.unwrap_or(named);
    tokio::task::spawn_blocking(move || wait_for_end(old)).await?;
    Ok(())
}

/// Wait until the process `pid` ended. One that takes longer keeps its file, which Windows then
/// removes at the next restart of the computer: not a reason to undo the upgrade.
fn wait_for_end(pid: u32) {
    // SAFETY: plain calls; the handle is checked, waited on and closed.
    unsafe {
        let process = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if !process.is_null() {
            if WaitForSingleObject(process, ENDS_WITHIN.as_millis() as u32) != WAIT_OBJECT_0 {
                println!("the engine that handed over (pid {pid}) still runs: its folder goes later");
            }
            CloseHandle(process);
        }
    }
}
