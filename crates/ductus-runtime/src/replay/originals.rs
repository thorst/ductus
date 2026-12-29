//! A period's originals, hot and archived (1.3.7b): what `ductus replay` runs through the code, in
//! id order whichever store each is in, so both versions produce their rows in the same order.
//!
//! The hot store is read a page at a time, the archive's index a day at a time (rows of ~50 bytes,
//! no payloads), and the two merged by id. A message in both is taken from the hot store, which has
//! what its destinations recorded; only a message left to the archive has its payload read there.
//! Nothing asks which partitions are dropped, so one dropped while the replay runs loses nothing.

use super::PAGE;
use anyhow::Result;
use chrono::{DateTime, NaiveTime, TimeDelta, Utc};
use ductus_store::{Archived, Original, Segments, Store};
use std::collections::VecDeque;

/// An original, and where it was read.
pub(super) struct Read {
    pub original: Original,
    /// From the archive, which keeps no record of what each destination did.
    pub archived: bool,
}

/// What the archive had that `next` didn't return, and what it did.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Counts {
    pub archived: u64,
    /// Only in the archive, and not read (`read_archive` off).
    pub left: u64,
    /// Past the archive's payload window.
    pub gone: u64,
}

pub(super) struct Originals {
    store: Store,
    interface: String,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    /// How many may still be returned (`--limit`).
    remaining: u64,
    /// Replay what only the archive has; off, it's counted (`Counts::left`).
    read_archive: bool,
    hot: VecDeque<Original>,
    hot_after: i64,
    hot_done: bool,
    archive: ByDay,
    segments: Segments,
    pub counts: Counts,
}

impl Originals {
    /// `archive_from`: the first month the interface's archive has anything in (None: no archive).
    pub fn new(
        store: Store,
        interface: String,
        (from, to): (DateTime<Utc>, DateTime<Utc>),
        limit: Option<u64>,
        archive_from: Option<DateTime<Utc>>,
        read_archive: bool,
    ) -> Self {
        Self {
            store,
            interface,
            from,
            to,
            remaining: limit.unwrap_or(u64::MAX),
            read_archive,
            hot: VecDeque::new(),
            hot_after: 0,
            hot_done: false,
            archive: ByDay::new(archive_from.map_or(to, |a| a.max(from)), to),
            segments: Segments::default(),
            counts: Counts::default(),
        }
    }

    /// The next messages, at most a page; none at the end.
    pub async fn next(&mut self) -> Result<Vec<Read>> {
        let mut out = Vec::new();
        while out.len() < PAGE as usize && self.remaining > 0 {
            if self.hot.is_empty() && !self.hot_done {
                let page = self.store.originals(&self.interface, self.from, self.to, self.hot_after, PAGE).await?;
                self.hot_done = page.len() < PAGE as usize;
                self.hot_after = page.last().map_or(self.hot_after, |m| m.id);
                self.hot.extend(page);
            }
            while self.archive.ready.is_empty()
                && let Some((from, to)) = self.archive.next_day()
            {
                let day = self.store.archived_between(&self.interface, from, to).await?;
                self.archive.add(day);
            }
            let (hot, archived) = (self.hot.front().map(|m| m.id), self.archive.ready.front().map(|a| a.message_id));
            match (hot, archived) {
                (None, None) => break,
                (Some(h), a) if a.is_none_or(|a| h <= a) => {
                    if a == Some(h) {
                        self.archive.ready.pop_front();
                    }
                    out.extend(self.hot.pop_front().map(|original| Read { original, archived: false }));
                    self.remaining -= 1;
                }
                _ => {
                    let Some(a) = self.archive.ready.pop_front() else { break };
                    if !self.read_archive {
                        self.counts.left += 1;
                        continue;
                    }
                    let Some(payload) = self.store.archived_payload(&a, &mut self.segments).await? else {
                        self.counts.gone += 1;
                        continue;
                    };
                    let original = Original { id: a.message_id, received_at: a.received_at, payload, origin: None };
                    out.push(Read { original, archived: true });
                    self.counts.archived += 1;
                    self.remaining -= 1;
                }
            }
        }
        Ok(out)
    }
}

/// The archive's rows, asked for a day at a time and handed out in id order. Ids and arrival times
/// can cross at a day's edge (a transaction that began before midnight and stored after another's),
/// so a day's rows are handed out only up to the next day's lowest id.
struct ByDay {
    next: DateTime<Utc>,
    to: DateTime<Utc>,
    waiting: Vec<Archived>,
    ready: VecDeque<Archived>,
}

impl ByDay {
    fn new(from: DateTime<Utc>, to: DateTime<Utc>) -> Self {
        Self { next: from, to, waiting: Vec::new(), ready: VecDeque::new() }
    }

    /// The next day to read (UTC days, cut to the period); None once every one was asked for.
    fn next_day(&mut self) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        if self.next >= self.to {
            self.ready.extend(std::mem::take(&mut self.waiting));
            return None;
        }
        let from = self.next;
        let midnight = (from + TimeDelta::days(1)).date_naive().and_time(NaiveTime::MIN).and_utc();
        self.next = midnight.min(self.to);
        Some((from, self.next))
    }

    /// `next_day`'s rows, in id order.
    fn add(&mut self, day: Vec<Archived>) {
        let Some(lowest) = day.first().map(|a| a.message_id) else { return };
        let later = self.waiting.partition_point(|a| a.message_id < lowest);
        self.ready.extend(self.waiting.drain(..later));
        self.waiting.extend(day);
        self.waiting.sort_unstable_by_key(|a| a.message_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(text: &str) -> DateTime<Utc> {
        text.parse().unwrap()
    }

    fn rows(ids: &[i64]) -> Vec<Archived> {
        ids.iter().map(|id| Archived { message_id: *id, ..Default::default() }).collect()
    }

    fn ready(d: &mut ByDay) -> Vec<i64> {
        d.ready.drain(..).map(|a| a.message_id).collect()
    }

    #[test]
    fn days_are_utc_days_cut_to_the_period() {
        let mut d = ByDay::new(at("2026-03-01T22:00:00Z"), at("2026-03-03T01:00:00Z"));
        let days: Vec<_> = std::iter::from_fn(|| d.next_day()).map(|(a, b)| (b - a).num_hours()).collect();
        assert_eq!(days, [2, 24, 1]);
        assert!(ByDay::new(at("2026-03-01T00:00:00Z"), at("2026-03-01T00:00:00Z")).next_day().is_none());
    }

    /// Ids that cross at midnight still come out in order, and the last day's come out at the end.
    #[test]
    fn rows_come_out_in_id_order_across_midnight() {
        let mut d = ByDay::new(at("2026-03-01T00:00:00Z"), at("2026-03-04T00:00:00Z"));
        d.next_day().unwrap();
        d.add(rows(&[1, 2, 5]));
        assert!(d.ready.is_empty(), "the next day may have a lower id than 5");
        d.next_day().unwrap();
        d.add(rows(&[4, 6]));
        assert_eq!(ready(&mut d), [1, 2]);
        d.next_day().unwrap();
        d.add(Vec::new());
        assert!(d.ready.is_empty());
        assert!(d.next_day().is_none());
        assert_eq!(ready(&mut d), [4, 5, 6]);
    }
}
