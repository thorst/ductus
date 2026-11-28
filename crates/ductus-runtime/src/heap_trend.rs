//! Is an isolate keeping more and more? The advice beside its heap: "this code may keep something
//! per message".
//!
//! The signal is `old_live` (`ductus_script::Heap`): the old generation right after a full
//! collection, which is what the code still holds. Garbage never shows there, so per-message
//! objects don't move it; a module-level array or `Map` that gains an entry per message does.
//!
//! It is measured only at a full collection, and V8 runs those rarely: code that makes only
//! garbage ran none in 400,000 messages, and code keeping ~100 bytes per message ran one each time
//! its old generation doubled (at 5.7, 11.8, 22.3 MB, hours apart at a steady rate;
//! `what_keeps_does_per_hour` in ductus-script's tests). So the trend is over **readings** (each
//! full collection's), not over hours: the activity task (every 5 s already) notes a reading when
//! the isolate's full collections have moved since its last sample.
//!
//! It is **rising** when the last `READINGS` readings each rose over the one before, they span at
//! least `MIN_SPAN` (a fresh isolate filling up in its first minutes isn't a leak), it rose by at
//! least `MIN_RISE` and `MIN_RISE_PERCENT` in all (V8's own bookkeeping moves it by a few KB),
//! and traffic was steady between them (the slower interval allocated at least half as fast as
//! the faster: a rise during a ramp-up may be work in flight). A change in what the thread runs
//! (a deploy) starts over; a renewed isolate is watched afresh. It stays rising until a reading
//! that isn't higher: kept memory doesn't go away by itself.
//!
//! Nothing is stored: a restart starts over, which is right (a restart empties the heap too).

use chrono::{DateTime, Utc};
use ductus_script::{GcKind, Heap};
use std::collections::VecDeque;
use std::time::Duration;

/// Readings that must each rise over the one before.
const READINGS: usize = 3;
/// The least time from the first of them to the last.
pub const MIN_SPAN: Duration = Duration::from_secs(3 * 3600);
/// The least rise over them, in bytes, and as a share of where it started.
const MIN_RISE: u64 = 1 << 20;
const MIN_RISE_PERCENT: u64 = 10;

/// "Keeps" rose from `from` to `to` bytes over `hours` (whole hours, at least 3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rise {
    pub from: u64,
    pub to: u64,
    pub hours: u32,
}

/// "Keeps" as of a full collection, and the isolate's allocation counter then.
#[derive(Clone, Copy, Debug)]
struct Reading {
    at: DateTime<Utc>,
    kept: u64,
    allocated: u64,
}

/// One isolate's last few readings.
#[derive(Default)]
pub struct HeapTrend {
    /// Full collections as of the last sample (a new reading when they move).
    majors: Option<u64>,
    /// What the thread ran when the readings began.
    hosts: Vec<String>,
    readings: VecDeque<Reading>,
}

impl HeapTrend {
    /// A sample at `at`: the isolate's heap, and the interfaces it runs. True when this sample
    /// makes it start rising (to be said once in the log).
    pub fn sample(&mut self, at: DateTime<Utc>, heap: Heap, hosts: &[String]) -> bool {
        let was = self.rising().is_some();
        let majors = heap.collections[GcKind::Major as usize];
        if hosts != self.hosts.as_slice() {
            self.hosts = hosts.to_vec();
            self.readings.clear();
            // A collection before or during the change measured the old code: not a reading.
            self.majors = Some(majors);
            return false;
        }
        let moved = self.majors.is_some_and(|m| majors > m);
        self.majors = Some(majors);
        if moved && heap.old_live > 0 {
            self.readings.push_back(Reading { at, kept: heap.old_live, allocated: heap.allocated });
            while self.readings.len() > READINGS {
                self.readings.pop_front();
            }
        }
        !was && self.rising().is_some()
    }

    /// Rising over the last readings, as the module says; None otherwise.
    pub fn rising(&self) -> Option<Rise> {
        let r = &self.readings;
        if r.len() < READINGS {
            return None;
        }
        let each = r.iter().zip(r.iter().skip(1)).all(|(a, b)| b.kept > a.kept);
        let (first, last) = (r[0], r[READINGS - 1]);
        let span = (last.at - first.at).to_std().unwrap_or_default();
        let enough = last.kept.saturating_sub(first.kept) >= MIN_RISE.max(first.kept * MIN_RISE_PERCENT / 100);
        // Bytes allocated per second between each pair of readings.
        let rates: Vec<f64> = r
            .iter()
            .zip(r.iter().skip(1))
            .map(|(a, b)| {
                let secs = (b.at - a.at).to_std().unwrap_or_default().as_secs_f64().max(1.0);
                b.allocated.saturating_sub(a.allocated) as f64 / secs
            })
            .collect();
        let slowest = rates.iter().copied().fold(f64::INFINITY, f64::min);
        let fastest = rates.iter().copied().fold(0.0, f64::max);
        let steady = slowest > 0.0 && slowest * 2.0 >= fastest;
        (each && span >= MIN_SPAN && enough && steady).then_some(Rise {
            from: first.kept,
            to: last.kept,
            hours: (span.as_secs() / 3600) as u32,
        })
    }
}

/// What `GET /interfaces` says under an interface whose code runs in a rising isolate, `None`
/// when none is. `rising`: (thread, its rise, other interfaces on it) for each rising thread;
/// `threads`: all the threads the interface runs on.
pub fn advice(rising: &[(&str, Rise, usize)], threads: usize) -> Option<String> {
    let (thread, rise, others) = rising.iter().max_by_key(|(_, r, _)| r.to - r.from)?;
    let mb = |b: u64| format!("{:.1} MB", b as f64 / (1u64 << 20) as f64);
    let rose = format!("rose from {} to {} over {} hours of steady traffic", mb(rise.from), mb(rise.to), rise.hours);
    let look = "look for a module-level array or Map that gains an entry per message";
    Some(match (others, rising.len()) {
        (0, 1) if threads == 1 => {
            format!("the heap kept after each full collection {rose}: this code may keep something per message; {look}")
        }
        (0, n) => format!(
            "the heap kept after each full collection {rose} (thread {thread}; {n} of its {threads} threads rising): this code may keep something per message; {look}"
        ),
        (others, _) => format!(
            "the heap kept after each full collection on {thread} {rose}; that thread also runs {others} other interface{}, so it may be their code or this one's that keeps something per message ({look}); `isolation: dedicated` on a suspect shows its own",
            if *others == 1 { "" } else { "s" }
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1 << 20;

    /// An isolate sampled every minute, its counters moving as told.
    struct Feed {
        trend: HeapTrend,
        at: DateTime<Utc>,
        heap: Heap,
        hosts: Vec<String>,
        /// Allocated per hour from now on.
        per_hour: u64,
        started: bool,
    }

    impl Feed {
        /// Watched from its first sample (what it runs known, no full collection yet).
        fn new() -> Self {
            let mut f = Self {
                trend: HeapTrend::default(),
                at: DateTime::parse_from_rfc3339("2026-11-30T08:10:00Z").unwrap().to_utc(),
                heap: Heap::default(),
                hosts: vec!["adt".into()],
                per_hour: 500 * MB,
                started: false,
            };
            f.trend.sample(f.at, f.heap, &f.hosts);
            f
        }

        /// `hours` of samples, one a minute.
        fn run(&mut self, hours: f64) -> &mut Self {
            for _ in 0..(hours * 60.0) as u32 {
                self.at += chrono::Duration::minutes(1);
                self.heap.allocated += self.per_hour / 60;
                self.started |= self.trend.sample(self.at, self.heap, &self.hosts);
            }
            self
        }

        /// A full collection, after which the code keeps `kept`.
        fn full(&mut self, kept: u64) -> &mut Self {
            self.heap.collections[GcKind::Major as usize] += 1;
            self.heap.old_live = kept;
            self.run(1.0 / 60.0)
        }
    }

    #[test]
    fn a_leak_as_v8_measures_it_is_rising() {
        // As measured: a full collection each time the old generation doubles, hours apart.
        let mut f = Feed::new();
        f.run(0.5).full(5_900 * MB / 1000).run(2.0).full(12 * MB);
        assert!(f.trend.rising().is_none(), "two readings");
        f.run(3.0).full(22 * MB);
        assert!(f.started, "said once, when it started");
        assert_eq!(f.trend.rising(), Some(Rise { from: 5_900 * MB / 1000, to: 22 * MB, hours: 5 }));
        // Hours of nothing new: it stands (kept memory doesn't go away by itself).
        f.started = false;
        f.run(6.0);
        assert!(f.trend.rising().is_some() && !f.started);
        // A reading that isn't higher ends it.
        f.full(21 * MB);
        assert!(f.trend.rising().is_none());
    }

    #[test]
    fn what_isnt_a_leak() {
        // Garbage only: V8's own few KB between full collections.
        let mut f = Feed::new();
        f.full(3 * MB).run(2.0).full(3 * MB + 8_000).run(2.0).full(3 * MB + 20_000);
        assert!(f.trend.rising().is_none(), "rises each time, but by 20 KB in all");

        // Filling up after the start: three rising readings within minutes.
        let mut f = Feed::new();
        f.full(2 * MB).run(0.2).full(4 * MB).run(0.2).full(6 * MB);
        assert!(f.trend.rising().is_none(), "under 3 hours");

        // A ramp-up: four times the traffic between the second and third readings.
        let mut f = Feed::new();
        f.per_hour = 100 * MB;
        f.full(4 * MB).run(2.0).full(6 * MB);
        f.per_hour = 400 * MB;
        f.run(2.0).full(9 * MB);
        assert!(f.trend.rising().is_none(), "not steady");

        // Idle: nothing allocated, a full collection now and then (V8's memory reducer).
        let mut f = Feed::new();
        f.per_hour = 0;
        f.full(4 * MB).run(2.0).full(6 * MB).run(2.0).full(8 * MB);
        assert!(f.trend.rising().is_none(), "no traffic");

        // No full collection: nothing measured.
        let mut f = Feed::new();
        f.run(10.0);
        assert!(f.trend.readings.is_empty());
    }

    #[test]
    fn a_deploy_starts_over() {
        let mut f = Feed::new();
        f.full(4 * MB).run(2.0).full(6 * MB).run(2.0);
        // A deploy: the thread runs something else; the readings so far were the old code's.
        f.hosts.push("lab".into());
        f.full(8 * MB).run(2.0).full(10 * MB);
        assert!(f.trend.rising().is_none(), "the collection during the deploy isn't a reading");
        f.run(2.0).full(12 * MB);
        assert!(f.trend.rising().is_none(), "two readings since");
        f.run(2.0).full(14 * MB);
        assert_eq!(f.trend.rising(), Some(Rise { from: 10 * MB, to: 14 * MB, hours: 4 }));
    }

    #[test]
    fn the_advice_says_whose_heap_it_is() {
        let rise = Rise { from: 4 * MB, to: 7 * MB + MB / 2, hours: 3 };
        assert_eq!(advice(&[], 1), None);
        assert_eq!(
            advice(&[("adt-w0", rise, 0)], 1).unwrap(),
            "the heap kept after each full collection rose from 4.0 MB to 7.5 MB over 3 hours of steady traffic: this code may keep something per message; look for a module-level array or Map that gains an entry per message"
        );
        let small = Rise { to: 5 * MB, ..rise };
        let two = advice(&[("adt-w0", small, 0), ("adt-w2", rise, 0)], 4).unwrap();
        assert!(two.contains("to 7.5 MB") && two.contains("(thread adt-w2; 2 of its 4 threads rising)"), "{two}");
        let pool = advice(&[("pool-1", rise, 3)], 1).unwrap();
        assert!(
            pool.starts_with("the heap kept after each full collection on pool-1 rose from 4.0 MB")
                && pool.contains("also runs 3 other interfaces, so it may be their code or this one's")
                && pool.ends_with("`isolation: dedicated` on a suspect shows its own"),
            "{pool}"
        );
        assert!(advice(&[("pool-1", rise, 1)], 1).unwrap().contains("1 other interface, so"));
    }
}
