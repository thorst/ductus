//! The queue check (0.8.4): every 30 s, one statement asks which of this engine's destinations
//! have a message waiting, and wakes only their workers.
//!
//! A worker reads its queue when ingest wakes it (a message stored by this engine: never missed),
//! when a held lane opens, and at its first read. What another process writes doesn't wake it: a
//! route from an interface another engine on the same database runs, or a delivery put back by a
//! command outside the engine. Until 0.8.4 each worker re-read its queue every 30 s for that: an
//! idle engine with 1,001 interfaces sent ~2,000 statements a minute and used 1–2% of a core
//! doing it (`ductus bench --budget` found it). Now it is one statement each 30 s whatever the
//! number of interfaces, one index probe per destination in it, and the same 30 s at most before
//! such a message is read.
//!
//! The same tick ends key pauses whose `until` has passed (1.1), from memory: no statement unless
//! one is due.

use crate::control::Engine;
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

/// How often: the longest a message written by another process waits for its worker.
pub(crate) const EVERY: Duration = Duration::from_secs(30);

/// Check every `EVERY` until the engine's run ends (started beside the start, once the
/// interfaces are this engine's).
pub(crate) fn start(engine: &Arc<Engine>) {
    let weak = Arc::downgrade(engine);
    tokio::spawn(engine.ended.clone().run_until_cancelled_owned(async move {
        let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + EVERY, EVERY);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            let Some(engine) = weak.upgrade() else { return };
            check(&engine).await;
        }
    }));
}

/// One check: the destinations with something waiting have their workers woken (a busy worker
/// keeps the wake-up and reads again when it's done).
pub(crate) async fn check(engine: &Engine) {
    // Key pauses past their `until` (in memory: no statement unless one is).
    engine.resume_expired_keys().await;
    let destinations = engine.kept.destinations();
    if destinations.is_empty() {
        return;
    }
    let ids: Vec<_> = destinations.iter().map(|(id, _, _)| *id).collect();
    match engine.store.destinations_waiting(&ids).await {
        Ok(waiting) => {
            let waiting: HashSet<_> = waiting.into_iter().collect();
            for (id, wake, index) in &destinations {
                if waiting.contains(id) {
                    wake.destination(*index);
                }
            }
        }
        // The database is unreachable: the workers' own reads say so; tried again next time.
        Err(e) => tracing::debug!(error = %format!("{e:#}"), "queue check failed"),
    }
}
