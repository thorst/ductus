//! Deployments scheduled for a time (1.1.4, `ductus deploy --at`): the engine running releases
//! keeps the next one's time and sleeps until then. Nothing polls: with nothing scheduled it reads
//! the table once, beside its start, then waits until a schedule or a cancel through its API wakes
//! it; with one waiting, it reads again when that's due (at the latest an hour on, so a clock moved
//! by hand is caught up with).
//!
//! When one is due it's claimed (`waiting` → `running`, so of two engines only one runs it) and
//! deployed as `POST /deployments` from whoever scheduled it (`api::deployments::run_scheduled`),
//! then marked `done` or `failed` with what came of it. One more than 15 minutes late (no engine
//! ran here then) is `missed`, never deployed late: a time chosen for a quiet hour isn't a quiet
//! hour later. A deploy by the handover ends in the new engine, which marks it done when it runs
//! the release; one left `running` 40 minutes is marked failed (the engine stopped mid-way).

use crate::control::Engine;
use chrono::Utc;
use ductus_store::{Audit, By, Scheduled};
use std::sync::{Arc, LazyLock};
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// Later than this, a scheduled deployment is missed rather than run.
pub const MISSED_AFTER: Duration = Duration::from_secs(15 * 60);
/// A deployment still `running` this long after its time was left by an engine that stopped.
const STRANDED_AFTER: Duration = Duration::from_secs(40 * 60);
/// The longest it sleeps before reading the next one again.
const AT_MOST: Duration = Duration::from_secs(60 * 60);
/// After the database couldn't be read.
const RETRY: Duration = Duration::from_secs(30);

/// Every engine's scheduler in this process sees a change (a version, so a wake while it was
/// reading isn't lost).
static WOKEN: LazyLock<tokio::sync::watch::Sender<u64>> = LazyLock::new(|| tokio::sync::watch::Sender::new(0));

/// Something was scheduled or cancelled: read the next one again.
pub fn wake() {
    WOKEN.send_modify(|n| *n = n.wrapping_add(1));
}

/// Start the scheduler beside the start (release mode only; folder mode has nothing to deploy).
pub fn spawn(engine: Arc<Engine>, stopping: CancellationToken) {
    if engine.releases.is_none() {
        return;
    }
    tokio::spawn(run(engine, stopping));
}

async fn run(engine: Arc<Engine>, stopping: CancellationToken) {
    let mut woken = WOKEN.subscribe();
    let mut tidied = false;
    loop {
        let wait = match engine.releases.as_ref().and_then(|r| r.project()) {
            None => None,
            Some(project) => {
                if !tidied {
                    tidied = tidy(&engine, &project).await;
                }
                match engine.store.next_scheduled(&engine.environment, &project).await {
                    Ok(None) => None,
                    Ok(Some(s)) => match (s.at - Utc::now()).to_std() {
                        Ok(ahead) => Some(ahead.min(AT_MOST)),
                        Err(_) => {
                            due(&engine, &s).await;
                            continue;
                        }
                    },
                    Err(e) => {
                        tracing::error!(error = %format!("{e:#}"), "couldn't read the scheduled deployments: trying again in 30 s");
                        Some(RETRY)
                    }
                }
            }
        };
        let sleep = async {
            match wait {
                Some(wait) => tokio::time::sleep(wait).await,
                None => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = stopping.cancelled() => return,
            _ = woken.changed() => {}
            _ = sleep => {}
        }
    }
}

/// At the start: a deployment a handover left `running` is done when this engine runs its
/// release; one left longer than `STRANDED_AFTER` failed. True when it could read them.
async fn tidy(engine: &Arc<Engine>, project: &str) -> bool {
    let running = engine.releases.as_ref().and_then(|r| r.running()).map(|r| r.hex());
    let rows = match engine.store.scheduled_deployments(&engine.environment, project, 0).await {
        Ok(rows) => rows,
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), "couldn't read the scheduled deployments");
            return false;
        }
    };
    for s in rows.iter().filter(|s| s.state == "running") {
        let release = s.request["release"].as_str();
        if release.is_some() && release == running.as_deref() {
            let outcome = format!(
                "deployed by the handover: release {} runs here",
                crate::release::short(&running.clone().unwrap_or_default())
            );
            if let Err(e) = engine.store.finish_scheduled(s.id, "done", &outcome, None, None).await {
                tracing::error!(error = %format!("{e:#}"), id = s.id, "couldn't record a scheduled deployment's end");
            }
        }
    }
    if let Err(e) =
        engine.store.fail_stranded_scheduled(&engine.environment, project, STRANDED_AFTER.as_secs_f64()).await
    {
        tracing::error!(error = %format!("{e:#}"), "couldn't close scheduled deployments left running");
    }
    true
}

/// A deployment whose time has come: run it, or (too late) mark it missed.
async fn due(engine: &Arc<Engine>, s: &Scheduled) {
    match engine.store.claim_scheduled(s.id).await {
        Ok(true) => {}
        Ok(false) => return, // another engine took it, or it was cancelled a moment ago
        Err(e) => {
            tracing::error!(error = %format!("{e:#}"), id = s.id, "couldn't claim a scheduled deployment");
            tokio::time::sleep(RETRY).await;
            return;
        }
    }
    let late = (Utc::now() - s.at).to_std().unwrap_or_default();
    let (state, outcome, deployment, audit) = if late > MISSED_AFTER {
        let outcome = format!(
            "missed: no engine ran in `{}` at {} (it was {} late, more than {}): never deployed late; schedule it \
             again",
            engine.environment,
            s.at,
            crate::api::deployments::span(late),
            crate::api::deployments::span(MISSED_AFTER)
        );
        tracing::warn!(id = s.id, at = %s.at, by = %s.by_name, "a scheduled deployment was missed: no engine ran here at its time");
        ("missed", outcome, None, true)
    } else {
        tracing::info!(id = s.id, at = %s.at, by = %s.by_name, "running a scheduled deployment");
        let ran = crate::api::deployments::run_scheduled(engine, s).await;
        match ran.state {
            "done" => tracing::info!(id = s.id, outcome = %ran.outcome, "scheduled deployment done"),
            _ => tracing::warn!(id = s.id, outcome = %ran.outcome, "a scheduled deployment failed"),
        }
        (ran.state, ran.outcome, ran.deployment, false)
    };
    let subject = format!("scheduled deployment {}", s.id);
    let detail = serde_json::json!({
        "environment": engine.environment, "at": s.at.to_rfc3339(), "by": s.by_name, "outcome": outcome,
    });
    let missed = Audit::new(By::engine(), "release.schedule_missed").subject(&subject).detail(detail).failed();
    let row = audit.then_some(&missed);
    if let Err(e) = engine.store.finish_scheduled(s.id, state, &outcome, deployment, row).await {
        tracing::error!(error = %format!("{e:#}"), id = s.id, "couldn't record a scheduled deployment's end");
    }
}
