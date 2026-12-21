//! A destination's receiver failing, as its workers on this engine see it (1.2.8): when its
//! messages go to its `fallback:` instead, when the receiver is tried again meanwhile, and how long
//! nothing has been delivered (`hold_after`).
//!
//! One `Outage` per destination, shared by its workers (every slot) and kept across a deploy in
//! place (it lives in `DestinationStats`). In memory only: each engine (each cluster member)
//! judges its own sends, and a restart starts from "the receiver works" (the first send tells).
//!
//! - **Failing.** The receiver's first failure since a send there last worked starts the outage;
//!   a send there that works ends it, whichever worker made it.
//! - **On the fallback.** Once it has failed for `fallback.after`, messages go to the fallback.
//!   The receiver is tried again with a real message at most every `retry` back-off (doubling from
//!   `initial_backoff` to `max_backoff`), by one worker at a time; a failed try sends that message
//!   to the fallback at once, so a down receiver costs one try per back-off, not one per message.
//! - **Stuck.** Nothing delivered anywhere (receiver or fallback) since the first failure: what
//!   `hold_after` measures. Any send that works ends it.

use chrono::{DateTime, Utc};
use ductus_core::config::Retry;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Who a destination's `hold_after` pause is by (`destination_activity.paused_by`): its health
/// says it as held by the engine, a stall that needs a person, not a person's pause.
pub const HELD_BY: &str = "engine";

/// Where a worker sends the message in hand (`Outage::route`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Receiver,
    Fallback,
}

/// A destination on its fallback now, as its health says it.
#[derive(Debug, Clone, PartialEq)]
pub struct OnFallback {
    /// Since the receiver's first failure.
    pub since: DateTime<Utc>,
    /// Messages sent to the fallback since then.
    pub sent: u64,
}

#[derive(Debug, Default)]
pub struct Outage {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// The receiver's first failure since a send there last worked.
    failing: Option<(Instant, DateTime<Utc>)>,
    /// The first failure since anything was last delivered (receiver or fallback).
    stuck: Option<Instant>,
    /// When the receiver may be tried again while on the fallback, and the wait after that one.
    retry_at: Option<Instant>,
    retry_wait: Duration,
    /// Messages sent to the fallback in this outage.
    sent: u64,
}

impl Outage {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Where the message in hand goes at `now`: the receiver, unless it has failed for `after`
    /// (`None`: no fallback) and isn't due to be tried again.
    pub fn route(&self, after: Option<Duration>, retry: &Retry, now: Instant) -> Route {
        let mut s = self.state();
        let Some((failing, _)) = s.failing else { return Route::Receiver };
        if after.is_none_or(|after| now.duration_since(failing) < after) {
            return Route::Receiver;
        }
        match s.retry_at {
            // Just switched: the receiver is tried again after the first back-off.
            None => {
                s.retry_wait = retry.initial_backoff;
                s.retry_at = Some(now + s.retry_wait);
                Route::Fallback
            }
            Some(at) if now >= at => {
                s.retry_wait = (s.retry_wait * 2).min(retry.max_backoff);
                s.retry_at = Some(now + s.retry_wait);
                Route::Receiver
            }
            Some(_) => Route::Fallback,
        }
    }

    /// Whether messages go to the fallback at `now` (it has failed for `after`): after a failed
    /// try of the receiver, the message goes there at once.
    pub fn past(&self, after: Duration, now: Instant) -> bool {
        self.state().failing.is_some_and(|(failing, _)| now.duration_since(failing) >= after)
    }

    /// A send to the receiver failed.
    pub fn failed(&self, now: Instant) {
        let mut s = self.state();
        s.failing.get_or_insert((now, Utc::now()));
        s.stuck.get_or_insert(now);
    }

    /// A send to the fallback failed: the outage goes on, and nothing was delivered.
    pub fn fallback_failed(&self, now: Instant) {
        self.state().stuck.get_or_insert(now);
    }

    /// A send to the receiver worked: the outage, if any, is over.
    pub fn delivered(&self) {
        let mut s = self.state();
        if s.failing.is_some() || s.stuck.is_some() {
            *s = State::default();
        }
    }

    /// A send to the fallback worked.
    pub fn fallback_delivered(&self) {
        let mut s = self.state();
        s.stuck = None;
        s.sent += 1;
    }

    /// How long nothing has been delivered while sends fail, at `now`.
    pub fn stuck_for(&self, now: Instant) -> Option<Duration> {
        self.state().stuck.map(|stuck| now.duration_since(stuck))
    }

    /// The destination was held (`hold_after`): judged afresh once it's resumed.
    pub fn held(&self) {
        *self.state() = State::default();
    }

    /// On its fallback at `now` (it has failed for `after`): since when, and how many went there.
    pub fn on_fallback(&self, after: Duration, now: Instant) -> Option<OnFallback> {
        let s = self.state();
        let (failing, since) = s.failing?;
        (now.duration_since(failing) >= after).then_some(OnFallback { since, sent: s.sent })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn retry() -> Retry {
        Retry { max_attempts: None, initial_backoff: Duration::from_secs(1), max_backoff: Duration::from_secs(4) }
    }

    #[test]
    fn after_failing_for_a_while_messages_go_to_the_fallback_and_the_receiver_is_tried_again_by_backoff() {
        let (o, r, t0) = (Outage::default(), retry(), Instant::now());
        let after = Some(Duration::from_secs(10));
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert_eq!(o.route(after, &r, t0), Route::Receiver, "nothing failed yet");
        o.failed(t0);
        assert_eq!(o.route(after, &r, at(9)), Route::Receiver, "not failing long enough");
        assert!(!o.past(Duration::from_secs(10), at(9)));
        assert!(o.past(Duration::from_secs(10), at(10)));
        assert_eq!(o.route(after, &r, at(10)), Route::Fallback, "switched");
        assert_eq!(o.route(after, &r, at(10)), Route::Fallback);
        // Tried again after 1 s, then 2 s, 4 s, 4 s: the back-off, capped.
        assert_eq!(o.route(after, &r, at(11)), Route::Receiver);
        assert_eq!(o.route(after, &r, at(11)), Route::Fallback, "one worker at a time");
        assert_eq!(o.route(after, &r, at(12)), Route::Fallback);
        assert_eq!(o.route(after, &r, at(13)), Route::Receiver);
        assert_eq!(o.route(after, &r, at(16)), Route::Fallback);
        assert_eq!(o.route(after, &r, at(17)), Route::Receiver);
        assert_eq!(o.route(after, &r, at(21)), Route::Receiver, "capped at max_backoff");
        o.fallback_delivered();
        o.fallback_delivered();
        let on = o.on_fallback(Duration::from_secs(10), at(21)).expect("on the fallback");
        assert_eq!(on.sent, 2);
        // The receiver works again: back to it, and judged afresh.
        o.delivered();
        assert_eq!(o.route(after, &r, at(22)), Route::Receiver);
        assert!(o.on_fallback(Duration::from_secs(10), at(22)).is_none());
        o.failed(at(30));
        assert_eq!(o.route(after, &r, at(35)), Route::Receiver, "a new outage waits `after` again");
    }

    #[test]
    fn without_a_fallback_the_receiver_is_always_tried() {
        let (o, r, t0) = (Outage::default(), retry(), Instant::now());
        o.failed(t0);
        assert_eq!(o.route(None, &r, t0 + Duration::from_secs(3600)), Route::Receiver);
    }

    #[test]
    fn stuck_counts_from_the_first_failure_until_anything_is_delivered() {
        let (o, t0) = (Outage::default(), Instant::now());
        let at = |s: u64| t0 + Duration::from_secs(s);
        assert_eq!(o.stuck_for(t0), None);
        o.failed(t0);
        o.failed(at(5));
        assert_eq!(o.stuck_for(at(60)), Some(Duration::from_secs(60)));
        // The fallback took one: not stuck, though the receiver is still down.
        o.fallback_delivered();
        assert_eq!(o.stuck_for(at(61)), None);
        assert!(o.past(Duration::from_secs(30), at(61)), "still failing");
        o.fallback_failed(at(70));
        assert_eq!(o.stuck_for(at(100)), Some(Duration::from_secs(30)));
        o.held();
        assert_eq!(o.stuck_for(at(100)), None, "a hold starts afresh");
        assert!(!o.past(Duration::from_secs(30), at(100)));
    }
}
