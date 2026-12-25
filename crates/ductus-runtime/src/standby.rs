//! A standby (1.2.2, `ductus run --standby`): automatic failover between servers.
//!
//! Run the same project on two (or more) servers, each with `--standby`. The first to start finds
//! nothing running its environment and starts as any engine does; the others wait. When the
//! running engine ends (a crash at once, a stop, a vanished host within ~25 s: its database lock
//! goes with its session), a standby starts: an ordinary start, reading the project, the release
//! and the settings as they are then, which claims the interfaces in the start's one transaction.
//! The engine that ended, started again by its service manager, finds them run and waits in turn.
//!
//! **Waiting costs nothing**: no engine runs, no API listens, no listener is open (so a load
//! balancer's health check sends nothing here), and the database is asked nothing until the lock
//! comes free (`Store::wait_for_locks`: a blocked `pg_advisory_lock`). A standby is still a live
//! engine to the database, marked standby (`engines.standby`), so `ductus upgrade --check` and the
//! others list it.
//!
//! **What it waits for is the official build's** (`extensions::Failover`, with its license); the
//! community edition refuses `--standby` and runs a standby started by hand (high-availability.md).
//!
//! A start that finds the interfaces run after all (a handover passed them to a new engine in the
//! meantime: `Owner::pass`) is `NotYet`: nothing recorded, back to waiting. So is an engine of the
//! pair that another took over from while it was cut off (the fence, `Ownership::fenced`).
//!
//! **Under a service manager (1.2.10)** a waiting standby is a started service: it tells systemd
//! or the Windows service it's ready (`STATUS=standing by …`), so `systemctl start` and
//! `Start-Service` return. The service's stop ends the wait (`EngineOptions::stop_request`, on
//! Windows). An upgrade or a reload reaches it over the control socket or pipe
//! (`handover::StandbyControl`): a new standby on the binary installed now takes its place. A
//! standby started by a handover reads who it replaces first: another standby, and it stands by in
//! its place; a running engine (a standby that had taken over, upgraded), and it takes over as any
//! new engine does.

use crate::{EngineOptions, audit, extensions, ownership};
use anyhow::{Context, Result};
use ductus_store::{NewEngine, Store};
use std::path::PathBuf;
use std::time::Duration;

/// What the community edition says to `--standby`.
pub const NOT_IN_THIS_BUILD: &str = "`--standby` (automatic failover) is in the official build (getductus.com): the \
     community edition runs a standby server started by hand when the running one fails (see the high availability \
     guide), with the same project and database";

/// Wait, start, and wait again when the start finds the interfaces run, until the engine stops (a
/// stop signal, the service's stop, a new standby taking this one's place, or an error). `make`
/// gives the start's arguments, read again before each start (an env file changed while it waited
/// is read then); only the first may carry a takeover (a handover started this process).
pub async fn standby(make: impl Fn() -> Result<(PathBuf, String, EngineOptions)>) -> Result<()> {
    let (root, database_url, mut options) = make()?;
    // A waiting standby is watched too (it says it works once it waits): a hang before this start
    // is said, and capped, before it waits (`run` finds it taken already).
    crate::hangs::start()?;
    // Started by a handover: who it replaces decides what this is.
    let mut replacing = None;
    if let Some(takeover) = options.takeover.clone() {
        let from = takeover.predecessor().await?;
        if !from.standby {
            // A running engine hands over to this one (a standby that had taken over, upgraded or
            // reloaded): an ordinary takeover, as any new engine's.
            return crate::run(&root, &database_url, options).await;
        }
        tracing::info!(from = from.pid, version = %from.version, "standby: taking the place of the standby that ran here");
        options.takeover = None;
        replacing = Some(takeover);
    }
    let Some(failover) = extensions::get().failover.clone() else {
        if let Some(takeover) = &replacing {
            takeover.failed(NOT_IN_THIS_BUILD).await;
        }
        anyhow::bail!(NOT_IN_THIS_BUILD);
    };
    // The engines the last start found running the interfaces: waited on, whatever their environment.
    let mut owners: Vec<String> = Vec::new();
    let mut first = Some((root, database_url, options));
    loop {
        let (root, database_url, mut options) = match first.take() {
            Some(parts) => parts,
            None => make()?,
        };
        options.takeover = None;
        options.standby = true;
        let stop = options.stop_request.clone();
        let instance = audit::new_instance();
        let env = options.env.clone();
        let waiting = stand_by(&database_url, &instance, &env).await;
        let (store, lock) = match waiting {
            Ok(waiting) => waiting,
            Err(e) => {
                if let Some(takeover) = &replacing {
                    takeover.failed(&format!("{e:#}")).await;
                }
                return Err(e);
            }
        };
        // Asked for a handover while it waits (an upgrade, a reload), it hands this place over.
        let mut control = crate::handover::StandbyControl::listen();
        if let Some(takeover) = replacing.take() {
            takeover.ready(Duration::ZERO, Vec::new(), &instance).await?;
            // The standby replaced passes the service to this one, then ends.
            if tokio::time::timeout(Duration::from_secs(30), takeover.released()).await.is_err() {
                tracing::warn!("standby: the standby replaced didn't say it let go within 30 s: going on");
            }
            crate::systemd::promote();
        }
        crate::systemd::ready(&format!("standing by: takes environment {env} over when the engine running it ends"));
        tracing::info!(environment = %env, "{}", crate::events::STANDING_BY);
        let ended = tokio::select! {
            waited = failover.wait(&store, &env, &owners) => Some(waited),
            signal = stopped(stop.as_ref()) => {
                tracing::info!(signal, "standby: stopped while waiting");
                None
            }
            () = handed_over(control.as_mut(), &instance) => {
                tracing::info!("standby: a new standby stands by in this one's place: this one ends");
                None
            }
        };
        drop(control);
        let Some(waited) = ended else {
            let _ = store.release_engine(&instance).await;
            lock.release().await;
            return Ok(());
        };
        let _ = store.forget_engine(&instance).await;
        lock.release().await;
        drop(store);
        waited?;
        tracing::info!("standby: starting, to take over environment {env}");
        match crate::run(&root, &database_url, options).await {
            Err(e) if e.downcast_ref::<ownership::NotYet>().is_some() => {
                tracing::info!(reason = %e, "standby: another engine runs the interfaces; waiting again");
                owners = e.downcast_ref::<ownership::NotYet>().map(|n| n.owners.clone()).unwrap_or_default();
                // A moment, so an engine that keeps ending doesn't make this spin.
                tokio::select! {
                    () = tokio::time::sleep(Duration::from_secs(1)) => {}
                    _ = stopped(stop.as_ref()) => return Ok(()),
                }
            }
            ended => return ended,
        }
    }
}

/// Record this standby (listed as one while it waits; the lock goes, and the record with it,
/// before its start).
async fn stand_by(database_url: &str, instance: &str, env: &str) -> Result<(Store, ductus_store::EngineLock)> {
    let store = Store::connect(database_url, 2).await?;
    let host = audit::host_name();
    let me = NewEngine {
        instance,
        host: &host,
        pid: std::process::id(),
        version: env!("CARGO_PKG_VERSION"),
        environment: env,
        standby: true,
        cluster: None,
        pools: &[],
        role: None,
    };
    let lock = store.lock_engine(&me, None).await.context("recording this standby")?;
    Ok((store, lock))
}

/// A stop: a signal, or the service manager's (Windows: `stop_request`).
async fn stopped(stop: Option<&tokio_util::sync::CancellationToken>) -> &'static str {
    match stop {
        Some(stop) => tokio::select! {
            signal = crate::stop_signal() => signal,
            () = stop.cancelled() => "the service manager's stop",
        },
        None => crate::stop_signal().await,
    }
}

/// Resolves once a new standby took this one's place; never without a control socket.
async fn handed_over(control: Option<&mut crate::handover::StandbyControl>, instance: &str) {
    match control {
        Some(control) => control.handed_over(instance).await,
        None => std::future::pending().await,
    }
}
