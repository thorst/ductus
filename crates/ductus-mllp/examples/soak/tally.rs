//! The judgement: every record of the journal, in order, against what must be true.

use crate::journal::{Record, What};
use crate::plan::{FAILS_EVERY, Kind, Lane, Plan};

/// One message at one moment, for the lists in the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Case {
    pub lane: u16,
    pub seq: u32,
    /// Milliseconds into the run.
    pub at: u32,
}

/// How many cases of a kind are kept to be shown (all are counted).
const KEPT: usize = 10_000;

/// A count, and its first cases.
#[derive(Debug, Default)]
pub struct Cases {
    pub count: u64,
    pub kept: Vec<Case>,
}

impl Cases {
    fn add(&mut self, r: &Record) {
        self.count += 1;
        if self.kept.len() < KEPT {
            self.kept.push(Case { lane: r.lane, seq: r.seq, at: r.at });
        }
    }
}

#[derive(Debug)]
pub struct Tally {
    pub lanes: Vec<Lane>,
    /// Per lane: how many were acknowledged (they're sent in order, so also the next number).
    pub acked: Vec<u32>,
    /// Per lane: a bit for each message that arrived.
    seen: Vec<Vec<u64>>,
    /// Per patient: the highest number that arrived, plus 1.
    last: Vec<u32>,
    /// Different messages that arrived.
    pub arrived: u64,
    /// Arrived again.
    pub repeated: Cases,
    /// Arrived for the first time after a later message of the same patient.
    pub out_of_order: Cases,
    /// Arrived with another patient or body than was sent.
    pub damaged: Cases,
    /// Arrived although the feed's code throws on them.
    pub should_have_failed: Cases,
    /// Not sent by any feed.
    pub strangers: Cases,
    /// Acknowledged after more than one try.
    pub retried: u64,
}

impl Tally {
    pub fn new(plan: &Plan) -> Self {
        let lanes = plan.lanes();
        let patients = lanes.last().map_or(0, |l| l.first_patient + l.patients);
        Self {
            acked: vec![0; lanes.len()],
            seen: vec![Vec::new(); lanes.len()],
            last: vec![0; patients as usize],
            lanes,
            arrived: 0,
            repeated: Cases::default(),
            out_of_order: Cases::default(),
            damaged: Cases::default(),
            should_have_failed: Cases::default(),
            strangers: Cases::default(),
            retried: 0,
        }
    }

    pub fn add(&mut self, r: &Record) {
        let lane = usize::from(r.lane);
        match r.what {
            What::Acked { tries } => {
                self.acked[lane] = r.seq + 1;
                self.retried += u64::from(tries > 1);
            }
            What::Arrived { whole } => {
                if !whole {
                    self.damaged.add(r);
                }
                let (word, bit) = (r.seq as usize / 64, 1u64 << (r.seq % 64));
                let seen = &mut self.seen[lane];
                if seen.len() <= word {
                    seen.resize(word + 1, 0);
                }
                if seen[word] & bit != 0 {
                    self.repeated.add(r);
                    return;
                }
                seen[word] |= bit;
                self.arrived += 1;
                if self.lanes[lane].fails(r.seq) {
                    self.should_have_failed.add(r);
                }
                let last = &mut self.last[self.lanes[lane].patient(r.seq) as usize];
                if r.seq + 1 < *last {
                    self.out_of_order.add(r);
                } else {
                    *last = r.seq + 1;
                }
            }
            What::Stranger => self.strangers.add(r),
            What::Started | What::Down(_) | What::Ended => {}
        }
    }

    pub fn acked_total(&self) -> u64 {
        self.acked.iter().map(|n| u64::from(*n)).sum()
    }

    /// How many each lane had acknowledged: its numbers from 0 up to this.
    pub fn acked_by_lane(&self) -> impl Iterator<Item = (&Lane, u32)> {
        self.lanes.iter().zip(self.acked.iter().copied())
    }

    /// Acknowledged messages whose code throws on purpose.
    pub fn failed_on_purpose(&self) -> u64 {
        let failing = self.lanes.iter().zip(&self.acked).filter(|(l, _)| l.kind == Kind::Failing);
        failing.map(|(_, n)| u64::from(n / FAILS_EVERY)).sum()
    }

    /// Acknowledged messages still to arrive. (One can arrive before its ACK is recorded: a moment
    /// later it counts on both sides.)
    pub fn waiting(&self) -> u64 {
        (self.acked_total() + self.should_have_failed.count).saturating_sub(self.failed_on_purpose() + self.arrived)
    }

    /// Acknowledged, should have arrived, hasn't: on its way, or lost. Lane and number.
    pub fn missing(&self) -> Vec<(u16, u32)> {
        let mut missing = Vec::new();
        for ((lane, acked), seen) in self.lanes.iter().zip(&self.acked).zip(&self.seen) {
            for seq in 0..*acked {
                let there = seen.get(seq as usize / 64).is_some_and(|w| w & (1 << (seq % 64)) != 0);
                if !there && !lane.fails(seq) {
                    missing.push((lane.id, seq));
                }
            }
        }
        missing
    }

    pub fn line(&self) -> String {
        format!(
            "acked {} | arrived {} | not yet {} | repeated {} | out of order {} | damaged {} | strangers {}",
            self.acked_total(),
            self.arrived,
            self.waiting(),
            self.repeated.count,
            self.out_of_order.count,
            self.damaged.count,
            self.strangers.count + self.should_have_failed.count,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::tests::plan;

    fn acked(lane: u16, seq: u32) -> Record {
        Record { what: What::Acked { tries: 1 }, lane, seq, at: 0, took: 0 }
    }

    fn arrived(lane: u16, seq: u32) -> Record {
        Record { what: What::Arrived { whole: true }, lane, seq, at: 0, took: 0 }
    }

    #[test]
    fn lost_repeated_and_out_of_order_are_told_apart() {
        // Lane 0 is one patient: any later message overtaking an earlier one is out of order.
        let mut t = Tally::new(&plan());
        for seq in 0..5 {
            t.add(&acked(0, seq));
        }
        for seq in [0, 2, 1, 2, 2] {
            t.add(&arrived(0, seq));
        }
        assert_eq!(t.arrived, 3);
        assert_eq!(t.repeated.count, 2);
        assert_eq!(t.out_of_order.kept, [Case { lane: 0, seq: 1, at: 0 }]);
        assert_eq!(t.missing(), [(0, 3), (0, 4)]);
        assert_eq!(t.waiting(), 2);
    }

    #[test]
    fn different_patients_may_overtake_each_other() {
        let mut t = Tally::new(&plan());
        let lane = t.lanes[1].clone();
        let other = (1..).find(|s| lane.patient(*s) != lane.patient(0)).unwrap();
        t.add(&arrived(1, other));
        t.add(&arrived(1, 0));
        assert_eq!(t.out_of_order.count, 0);
    }

    #[test]
    fn a_message_whose_code_throws_is_rightly_missing() {
        let mut t = Tally::new(&plan());
        let lane = t.lanes.iter().find(|l| l.kind == Kind::Failing).unwrap().id;
        for seq in 0..FAILS_EVERY {
            t.add(&acked(lane, seq));
            if seq < FAILS_EVERY - 1 {
                t.add(&arrived(lane, seq));
            }
        }
        assert_eq!((t.missing().len(), t.failed_on_purpose(), t.waiting()), (0, 1, 0));
        t.add(&arrived(lane, FAILS_EVERY - 1));
        assert_eq!((t.should_have_failed.count, t.waiting()), (1, 0));
    }
}
