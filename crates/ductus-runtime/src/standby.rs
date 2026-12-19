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
/// stop signal, or an error). `make` gives the start's arguments, read again before each start
/// (an env file changed while it waited is read then).
pub async fn standby(make: impl Fn() -> Result<(PathBuf, String, EngineOptions)>) -> Result<()> {
    let failover = extensions::get().failover.clone().ok_or_else(|| anyhow::anyhow!(NOT_IN_THIS_BUILD))?;
    // The engines the last start found running the interfaces: waited on, whatever their environment.
    let mut owners: Vec<String> = Vec::new();
    loop {
        let (root, database_url, mut options) = make()?;
        options.standby = true;
        let store = Store::connect(&database_url, 2).await?;
        let instance = audit::new_instance();
        let host = audit::host_name();
        let me = NewEngine {
            instance: &instance,
            host: &host,
            pid: std::process::id(),
            version: env!("CARGO_PKG_VERSION"),
            environment: &options.env,
            standby: true,
            cluster: None,
            pools: &[],
            role: None,
        };
        // Listed as a standby while it waits; the lock goes, and the record with it, before the start.
        let lock = store.lock_engine(&me, None).await.context("recording this standby")?;
        let env = options.env.clone();
        tracing::info!(environment = %env, "standby: waiting until nothing runs environment {env} (no API or listener until then)");
        let waited = tokio::select! {
            waited = failover.wait(&store, &env, &owners) => waited,
            signal = crate::stop_signal() => {
                tracing::info!(signal, "standby: stopped while waiting");
                let _ = store.release_engine(&instance).await;
                lock.release().await;
                return Ok(());
            }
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
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            ended => return ended,
        }
    }
}
