//! What a run sends, and when: worked out from its settings alone, so the sender, the receiver, the
//! report and a restart of any of them agree without talking to each other.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Every how many messages the `failing` feed's code throws on purpose (they're quarantined, and
/// must not arrive).
pub const FAILS_EVERY: u32 = 10;

/// A run's settings, kept as `plan.json` in its folder.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Plan {
    /// When the run started, in Unix milliseconds: the schedule counts from it.
    pub started_ms: i64,
    /// Feeds (systems that send); the project has three interfaces more ([`Plan::interfaces`]).
    pub feeds: u16,
    /// Messages a second outside the bursts, and in them.
    pub rate: f64,
    pub burst_rate: f64,
    /// Every `cycle_s` seconds, the last `burst_s` of them are a burst.
    pub cycle_s: f64,
    pub burst_s: f64,
    /// One receiver is down for `down_for_s` seconds, `down_at_s` into every `down_every_s`.
    pub down_every_s: f64,
    pub down_at_s: f64,
    pub down_for_s: f64,
    /// Feed N connects to this port + N on the engine.
    pub engine_port: u16,
    /// The receiver's ports: this one (MLLP), the next (MLLP, the one that goes down), and the
    /// one after it (HTTP).
    pub receive_port: u16,
}

/// How a feed's messages travel: real engines run more than MLLP to MLLP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The big ADT feed: an interface with threads of its own, 30% of it one patient's.
    Main,
    /// MLLP in, MLLP out, on the shared pool: nearly every interface.
    Plain,
    /// Its receiver is down for a while every day.
    Down,
    /// Its code throws on some messages.
    Failing,
    /// JSON over HTTP, both ways.
    Http,
    /// Written to a file by one interface, picked up by another.
    File,
    /// Its code writes to a database and reads the answer.
    Database,
    /// Routed into a second interface.
    Route,
}

impl Kind {
    pub fn of(feed: u16) -> Self {
        match feed {
            0 => Kind::Main,
            1 => Kind::Down,
            2 => Kind::Failing,
            3 | 4 => Kind::Http,
            5 | 6 => Kind::File,
            7 | 8 => Kind::Database,
            9 => Kind::Route,
            _ => Kind::Plain,
        }
    }

    /// The feed's part of all messages; `None`: an equal part of what the others leave.
    fn share(self) -> Option<f64> {
        match self {
            Kind::Main => Some(0.60),
            Kind::Down | Kind::Http | Kind::Database | Kind::Route => Some(0.015),
            Kind::Failing | Kind::File => Some(0.002),
            Kind::Plain => None,
        }
    }

    /// Whether `soak project --archive` keeps its messages: most of the load, and the feed whose
    /// receiver goes down (its messages are still waiting when the archive reaches them).
    pub fn archives(self) -> bool {
        matches!(self, Kind::Main | Kind::Down)
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Main => "adt-main",
            Kind::Plain => "feed",
            Kind::Down => "receiver-down",
            Kind::Failing => "failing-code",
            Kind::Http => "http",
            Kind::File => "file",
            Kind::Database => "database",
            Kind::Route => "route",
        }
    }
}

/// The main feed's connections beside the one that carries its busiest patient.
const MAIN_CONNECTIONS: u16 = 16;
/// The busiest patient's part of the main feed.
const HOT: f64 = 0.3;
/// The fewest feeds that give one of each kind.
pub const FEWEST_FEEDS: u16 = 11;

/// One connection and its messages, numbered from 0. A patient's messages all travel on one lane,
/// so "in order" means something.
#[derive(Debug, Clone)]
pub struct Lane {
    pub id: u16,
    pub feed: u16,
    pub kind: Kind,
    /// Its part of all messages.
    pub share: f64,
    pub patients: u32,
    /// Its patients' numbers start here (no two lanes share a patient).
    pub first_patient: u32,
}

impl Lane {
    /// A number of this message's own, the same each time.
    pub fn seed(&self, seq: u32) -> u64 {
        mix((u64::from(self.id) << 32) | u64::from(seq))
    }

    pub fn patient(&self, seq: u32) -> u32 {
        self.first_patient + (self.seed(seq) % u64::from(self.patients)) as u32
    }

    /// Whether this message's transform throws on purpose: it's quarantined, so it must not arrive.
    pub fn fails(&self, seq: u32) -> bool {
        self.kind == Kind::Failing && seq % FAILS_EVERY == FAILS_EVERY - 1
    }
}

/// splitmix64: the same number in, the same out.
pub fn mix(n: u64) -> u64 {
    let n = n.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let n = (n ^ (n >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let n = (n ^ (n >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    n ^ (n >> 31)
}

impl Plan {
    pub fn check(&self) -> Result<()> {
        if self.feeds < FEWEST_FEEDS {
            bail!("a run needs at least {FEWEST_FEEDS} feeds (one of each kind, and a plain one)");
        }
        if self.rate <= 0.0 || self.burst_rate <= 0.0 {
            bail!("the rates must be above 0");
        }
        if self.burst_s < 0.0 || self.cycle_s <= self.burst_s {
            bail!("a burst must be shorter than the cycle it's in");
        }
        if self.down_every_s <= 0.0 || self.down_at_s + self.down_for_s > self.down_every_s {
            bail!("the receiver's outage must end within the period it repeats in");
        }
        Ok(())
    }

    pub fn load(dir: &Path) -> Result<Self> {
        let path = dir.join("plan.json");
        let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
        serde_json::from_str(&text).with_context(|| format!("{} isn't a run's plan", path.display()))
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        let path = dir.join("plan.json");
        std::fs::write(&path, serde_json::to_string_pretty(self)? + "\n")
            .with_context(|| format!("writing {}", path.display()))
    }

    /// Interfaces in the project: a feed each, and the second halves of the two file feeds and the route.
    pub fn interfaces(&self) -> u16 {
        self.feeds + 3
    }

    pub fn lanes(&self) -> Vec<Lane> {
        let named: f64 = (0..self.feeds).filter_map(|f| Kind::of(f).share()).sum();
        let plain = (0..self.feeds).filter(|f| Kind::of(*f) == Kind::Plain).count() as f64;
        let mut lanes: Vec<Lane> = Vec::new();
        let mut first_patient = 0;
        let mut add = |feed, share, patients| {
            lanes.push(Lane { id: lanes.len() as u16, feed, kind: Kind::of(feed), share, patients, first_patient });
            first_patient += patients;
        };
        for feed in 0..self.feeds {
            match Kind::of(feed).share() {
                Some(share) if feed == 0 => {
                    add(feed, share * HOT, 1);
                    for _ in 0..MAIN_CONNECTIONS {
                        add(feed, share * (1.0 - HOT) / f64::from(MAIN_CONNECTIONS), 125);
                    }
                }
                Some(share) => add(feed, share, 20),
                None => add(feed, (1.0 - named) / plain, 5),
            }
        }
        lanes
    }

    /// Messages due in all by `t` seconds into the run.
    pub fn total(&self, t: f64) -> f64 {
        let quiet = self.cycle_s - self.burst_s;
        let cycles = (t / self.cycle_s).floor();
        let rest = t - cycles * self.cycle_s;
        cycles * self.per_cycle() + rest.min(quiet) * self.rate + (rest - quiet).max(0.0) * self.burst_rate
    }

    fn per_cycle(&self) -> f64 {
        (self.cycle_s - self.burst_s) * self.rate + self.burst_s * self.burst_rate
    }

    /// When the `n`th message of all is due, in seconds into the run: `total`'s inverse.
    pub fn time_of(&self, n: f64) -> f64 {
        let quiet = self.cycle_s - self.burst_s;
        let cycles = (n / self.per_cycle()).floor();
        let rest = n - cycles * self.per_cycle();
        let within = if rest <= quiet * self.rate {
            rest / self.rate
        } else {
            quiet + (rest - quiet * self.rate) / self.burst_rate
        };
        cycles * self.cycle_s + within
    }

    /// When a lane's message is due, in milliseconds into the run. Each lane starts at a point of
    /// its own, or a thousand feeds would all send in the same instant.
    pub fn due_ms(&self, lane: &Lane, seq: u32) -> i64 {
        let phase = (f64::from(lane.id) * 0.618_034).fract();
        (self.time_of((f64::from(seq) + phase) / lane.share) * 1000.0) as i64
    }

    /// Whether the receiver that goes down is down at `t` seconds, and how long until that changes.
    pub fn down(&self, t: f64) -> (bool, f64) {
        let t = t.rem_euclid(self.down_every_s);
        let (from, to) = (self.down_at_s, self.down_at_s + self.down_for_s);
        if t < from {
            (false, from - t)
        } else if t < to {
            (true, to - t)
        } else {
            (false, self.down_every_s - t + from)
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn plan() -> Plan {
        Plan {
            started_ms: 0,
            feeds: 998,
            rate: 76.4,
            burst_rate: 600.0,
            cycle_s: 3600.0,
            burst_s: 300.0,
            down_every_s: 86400.0,
            down_at_s: 36000.0,
            down_for_s: 3600.0,
            engine_port: 20000,
            receive_port: 30000,
        }
    }

    #[test]
    fn the_designs_load() {
        let plan = plan();
        assert_eq!(plan.interfaces(), 1001);
        assert!((plan.total(86400.0) / 86400.0 - 120.0).abs() < 0.1, "120 a second on average");
        let lanes = plan.lanes();
        assert!((lanes.iter().map(|l| l.share).sum::<f64>() - 1.0).abs() < 1e-9);
        assert!(lanes.iter().enumerate().all(|(i, l)| usize::from(l.id) == i));
        // Every lane sends at least once an hour, the quiet part alone.
        assert!(lanes.iter().all(|l| l.share * plan.rate * 3300.0 > 1.0));
        // No patient on two lanes.
        assert!(lanes.windows(2).all(|w| w[0].first_patient + w[0].patients == w[1].first_patient));
    }

    #[test]
    fn a_message_is_due_when_the_total_reaches_it() {
        let plan = plan();
        for t in [0.0, 1.5, 3299.0, 3301.0, 3600.0, 90_000.0] {
            assert!((plan.time_of(plan.total(t)) - t).abs() < 1e-6, "{t}");
        }
        let lanes = plan.lanes();
        assert!((1..2000).all(|s| plan.due_ms(&lanes[0], s) >= plan.due_ms(&lanes[0], s - 1)));
    }

    #[test]
    fn the_outage_repeats() {
        let plan = plan();
        assert_eq!(plan.down(0.0), (false, 36000.0));
        assert_eq!(plan.down(36000.0), (true, 3600.0));
        assert_eq!(plan.down(39600.0), (false, 86400.0 - 3600.0));
        assert_eq!(plan.down(86400.0 + 36001.0), (true, 3599.0));
    }
}
