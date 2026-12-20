//! Traffic (1.2.7, Hotspots' Traffic): where an interface's latest messages went, by lane, worker,
//! key and cluster member. Backlog hotspots (`crate::hotspots`) say where messages *wait*; this
//! says where they *arrive*, which is what decides it: each lane is sent by one worker per
//! destination, one message at a time, so a lane that gets most of the messages is sent no faster
//! than one worker sends, however many lanes and members the interface has. Usually one key
//! sending far more than the rest (a batch of results for one patient, a test patient), or a key
//! that reads the same for every message (a facility code where the MRN was meant). Pure: the
//! messages come from the store.

use crate::hotspots::Layout;
use crate::monitor::{Hotspot, LanesSeen, count, human};
use chrono::{DateTime, Utc};
use std::collections::HashMap;

/// One message received: its lane and ordering key.
#[derive(Debug, Clone, PartialEq)]
pub struct Arrival<'a> {
    pub lane: i32,
    /// None without an ordering key; `""` when it read empty.
    pub key: Option<&'a str>,
    pub received_at: DateTime<Utc>,
}

/// A lane or worker and the messages it got.
#[derive(Debug, Clone, PartialEq)]
pub struct Share {
    /// The lane as stored, or the worker.
    pub at: i32,
    pub messages: u64,
}

/// One of the busiest keys.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyShare {
    pub key: String,
    pub messages: u64,
    /// The lane its messages went to (a key's messages share one lane, unless `ordering` changed
    /// among them: the newest).
    pub lane: i32,
}

/// A cluster member and what the lanes it reads got.
#[derive(Debug, Clone, PartialEq)]
pub struct MemberShare {
    pub instance: String,
    pub host: String,
    /// Lanes leased to it, of the interface's.
    pub lanes: u32,
    pub messages: u64,
}

/// Where an interface's latest messages went.
#[derive(Debug, Clone, PartialEq)]
pub struct Traffic {
    /// Messages looked at.
    pub seen: u64,
    /// The oldest and newest of them.
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    /// The interface has an ordering key (without one, every message is in one lane).
    pub keyed: bool,
    /// Of those, keys that read empty: they're all in the empty key's lane (*keyless*), and aren't
    /// counted in `lanes`, `workers` or `keys`.
    pub empty: u64,
    /// Messages per lane, most first (lanes that got none aren't listed).
    pub lanes: Vec<Share>,
    /// Messages per worker (lane `l` is worker `l % workers`'s), most first.
    pub workers: Vec<Share>,
    /// The busiest keys, most first.
    pub keys: Vec<KeyShare>,
    /// How many different keys there were.
    pub distinct_keys: u64,
    /// In a cluster: messages per member, by the lanes each reads, most first.
    pub members: Vec<MemberShare>,
    /// In a cluster: messages in lanes no member reads yet.
    pub unread: u64,
    /// The busiest lane, as `monitor.hotspot` judges it (the newest `ordering`'s lanes).
    pub busiest: Option<LanesSeen>,
    /// `monitor.hotspot` would call it a hotspot, given this many messages.
    pub hot: bool,
    /// In operations' words: "1,000 messages in 4 min (4.0 a second) over 14 of 16 lanes; the
    /// busiest, lane 7, carried 64% (an even share is 6%); one key carried 61%".
    pub summary: String,
}

/// Where `arrivals` (an interface's latest messages, any order) went: `layout` its lanes and
/// workers, `readers` in a cluster which member reads each lane (`(lane, instance, host)`), the
/// `top` busiest keys, judged by `hotspot` (its `last` aside: these are the messages asked for).
pub fn traffic(
    arrivals: &[Arrival],
    layout: &Layout,
    readers: &[(i32, &str, &str)],
    top: usize,
    hotspot: &Hotspot,
) -> Traffic {
    let seen = arrivals.len() as u64;
    let from = arrivals.iter().map(|a| a.received_at).min();
    let to = arrivals.iter().map(|a| a.received_at).max();
    let keyed = arrivals.iter().any(|a| a.key.is_some());
    let counted: Vec<&Arrival> = arrivals.iter().filter(|a| a.key.is_none_or(|k| !k.is_empty())).collect();
    let empty = seen - counted.len() as u64;

    let mut lanes: HashMap<i32, u64> = HashMap::new();
    let mut workers: HashMap<i32, u64> = HashMap::new();
    let mut keys: HashMap<&str, (u64, i32, DateTime<Utc>)> = HashMap::new();
    for a in &counted {
        *lanes.entry(a.lane).or_default() += 1;
        if let Some(w) = layout.worker_of(a.lane) {
            *workers.entry(w as i32).or_default() += 1;
        }
        if let Some(k) = a.key {
            let e = keys.entry(k).or_insert((0, a.lane, a.received_at));
            e.0 += 1;
            if a.received_at >= e.2 {
                (e.1, e.2) = (a.lane, a.received_at);
            }
        }
    }
    let most_first = |m: HashMap<i32, u64>| {
        let mut v: Vec<Share> = m.into_iter().map(|(at, messages)| Share { at, messages }).collect();
        v.sort_by(|a, b| b.messages.cmp(&a.messages).then(a.at.cmp(&b.at)));
        v
    };
    let distinct_keys = keys.len() as u64;
    let mut keys: Vec<KeyShare> =
        keys.into_iter().map(|(k, (messages, lane, _))| KeyShare { key: k.to_string(), messages, lane }).collect();
    keys.sort_by(|a, b| b.messages.cmp(&a.messages).then_with(|| a.key.cmp(&b.key)));
    keys.truncate(top);

    let mut members: Vec<MemberShare> = Vec::new();
    let mut unread = 0;
    if !readers.is_empty() {
        let reader: HashMap<i32, usize> = readers
            .iter()
            .map(|&(lane, instance, host)| {
                let at = match members.iter().position(|m| m.instance == instance) {
                    Some(at) => at,
                    None => {
                        let m = MemberShare { instance: instance.into(), host: host.into(), lanes: 0, messages: 0 };
                        members.push(m);
                        members.len() - 1
                    }
                };
                members[at].lanes += 1;
                (lane, at)
            })
            .collect();
        for (lane, n) in &lanes {
            match reader.get(lane) {
                Some(&at) => members[at].messages += n,
                None => unread += n,
            }
        }
        members.sort_by(|a, b| b.messages.cmp(&a.messages).then_with(|| a.instance.cmp(&b.instance)));
    }

    // Judged as the alert judges it: the newest `ordering`'s lanes, keys that read.
    let newest = layout.generations.last().copied().unwrap_or((0, 1));
    let busiest = (keyed && newest.1 >= 2).then(|| {
        let in_newest = |l: i32| l >= newest.0 && i64::from(l) < i64::from(newest.0) + i64::from(newest.1);
        let total = counted.iter().filter(|a| in_newest(a.lane)).count() as u64;
        let (lane, most) = lanes
            .iter()
            .filter(|(l, _)| in_newest(**l))
            .fold((newest.0, 0), |b, (&l, &n)| if n > b.1 || (n == b.1 && l < b.0) { (l, n) } else { b });
        LanesSeen { lane: lane - newest.0, busiest: most, seen: total, lanes: newest.1 }
    });
    let hot = busiest.as_ref().is_some_and(|b| Hotspot { last: b.seen.max(1) as u32, ..*hotspot }.tripped(b));
    let lanes = most_first(lanes);
    let workers = most_first(workers);

    let mut parts = Vec::new();
    let span = match (from, to) {
        (Some(f), Some(t)) if t > f => {
            let secs = (t - f).num_milliseconds() as f64 / 1000.0;
            format!(" in {} ({} a second)", human((t - f).to_std().unwrap_or_default()), rate(seen as f64 / secs))
        }
        _ => String::new(),
    };
    let what = format!("{} message{}{span}", count(seen), if seen == 1 { "" } else { "s" });
    if seen == 0 {
        parts.push("nothing received yet".to_string());
    } else if !keyed {
        parts.push(format!("{what}, all in one lane: no `ordering.key`, so they're sent in one strict order"));
    } else {
        parts.push(format!("{what} over {} of {} lanes", lanes.len(), layout.lanes()));
        if let Some(b) = busiest.as_ref().filter(|b| b.seen > 0) {
            parts.push(format!(
                "the busiest, lane {}, carried {}% (an even share is {}%)",
                b.lane,
                b.busiest * 100 / b.seen,
                (100 / u64::from(b.lanes.max(1))).max(1)
            ));
        }
        if let Some(k) = keys.first().filter(|k| k.messages * 10 >= counted.len() as u64 && distinct_keys > 1) {
            parts.push(format!("one key carried {}%", k.messages * 100 / counted.len().max(1) as u64));
        }
        if empty > 0 {
            parts.push(format!("{} with an empty key (all in one lane)", count(empty)));
        }
    }
    if let Some(m) = members.first().filter(|_| members.len() > 1 && seen > 0) {
        parts.push(format!("{} on {} reads {}%", m.instance, m.host, m.messages * 100 / counted.len().max(1) as u64));
    }
    if unread > 0 {
        parts.push(format!("{} in lanes no member reads yet", count(unread)));
    }
    Traffic {
        seen,
        from,
        to,
        keyed,
        empty,
        lanes,
        workers,
        keys,
        distinct_keys,
        members,
        unread,
        busiest,
        hot,
        summary: parts.join("; "),
    }
}

/// A rate: whole above 10, one decimal below.
fn rate(x: f64) -> String {
    if x >= 10.0 { count(x.round() as u64) } else { format!("{x:.1}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_797_000_000 + s, 0).unwrap()
    }

    /// `n` messages of `key` in `lane`, one a second from `start`.
    fn arrivals<'a>(key: Option<&'a str>, lane: i32, n: usize, start: i64) -> Vec<Arrival<'a>> {
        (0..n).map(|i| Arrival { lane, key, received_at: at(start + i as i64) }).collect()
    }

    #[test]
    fn one_key_sending_most_messages_is_named_with_its_lane_and_worker() {
        // 16 lanes on 4 workers; one patient's 640 results in lane 7, 360 others spread out.
        let mut a = arrivals(Some("MRN1"), 7, 640, 0);
        let others: Vec<String> = (0..360).map(|i| format!("P{i}")).collect();
        for (i, k) in others.iter().enumerate() {
            a.push(Arrival { lane: (i % 16) as i32, key: Some(k), received_at: at(i as i64) });
        }
        let t = traffic(&a, &Layout::new(16, 4), &[], 10, &Hotspot::default());
        assert_eq!((t.seen, t.empty, t.distinct_keys), (1000, 0, 361));
        assert_eq!(t.lanes[0], Share { at: 7, messages: 640 + 23 }, "lane 7: its key and its share of the rest");
        assert_eq!(t.workers[0], Share { at: 3, messages: 663 + 23 + 22 + 22 }, "worker 3 has lanes 3, 7, 11, 15");
        assert_eq!(t.keys[0], KeyShare { key: "MRN1".into(), messages: 640, lane: 7 });
        assert_eq!(t.keys.len(), 10);
        let b = t.busiest.clone().unwrap();
        assert_eq!((b.lane, b.busiest, b.seen, b.lanes), (7, 663, 1000, 16));
        assert!(t.hot);
        assert_eq!(
            t.summary,
            "1,000 messages in 10 min (1.6 a second) over 16 of 16 lanes; the busiest, lane 7, carried 66% (an even share \
             is 6%); one key carried 64%"
        );
    }

    #[test]
    fn an_even_spread_isnt_hot_and_empty_keys_are_counted_apart() {
        let keys: Vec<String> = (0..800).map(|i| format!("P{i}")).collect();
        let mut a: Vec<Arrival> = keys
            .iter()
            .enumerate()
            .map(|(i, k)| Arrival { lane: (i % 8) as i32, key: Some(k), received_at: at(0) })
            .collect();
        a.extend(arrivals(Some(""), 3, 200, 0));
        let t = traffic(&a, &Layout::new(8, 8), &[], 10, &Hotspot::default());
        assert!(!t.hot);
        assert_eq!((t.empty, t.lanes.len(), t.lanes[0].messages), (200, 8, 100));
        assert_eq!(
            t.summary,
            "1,000 messages in 3 min (5.0 a second) over 8 of 8 lanes; the busiest, lane 0, carried 12% (an even \
             share is 12%); 200 with an empty key (all in one lane)"
        );
    }

    #[test]
    fn without_a_key_everything_is_one_lane() {
        let t = traffic(&arrivals(None, 0, 30, 0), &Layout::new(1, 1), &[], 10, &Hotspot::default());
        assert!(!t.hot && !t.keyed && t.busiest.is_none() && t.keys.is_empty());
        assert_eq!(
            t.summary,
            "30 messages in 29s (1.0 a second), all in one lane: no `ordering.key`, so they're sent in one strict order"
        );
        let t = traffic(&[], &Layout::new(16, 4), &[], 10, &Hotspot::default());
        assert_eq!((t.seen, t.summary.as_str()), (0, "nothing received yet"));
    }

    #[test]
    fn a_cluster_says_which_member_reads_the_busy_lanes() {
        let mut a = arrivals(Some("MRN1"), 0, 600, 0);
        a.extend(arrivals(Some("MRN2"), 1, 300, 0));
        a.extend(arrivals(Some("MRN3"), 3, 100, 0));
        // Lane 0 and 2 on a, lane 1 on b; lane 3 not leased yet.
        let readers = [(0, "a-1", "host-a"), (1, "b-1", "host-b"), (2, "a-1", "host-a")];
        let t = traffic(&a, &Layout::new(4, 4), &readers, 10, &Hotspot::default());
        assert_eq!(
            t.members,
            [
                MemberShare { instance: "a-1".into(), host: "host-a".into(), lanes: 2, messages: 600 },
                MemberShare { instance: "b-1".into(), host: "host-b".into(), lanes: 1, messages: 300 },
            ]
        );
        assert_eq!(t.unread, 100);
        assert!(t.summary.ends_with("; a-1 on host-a reads 60%; 100 in lanes no member reads yet"), "{}", t.summary);
    }

    #[test]
    fn old_lanes_count_but_only_the_newest_ordering_is_judged() {
        // `ordering` went from 4 lanes (0-3) to 8 (4-11): old lane 2 got a burst before the change.
        let layout = Layout { generations: vec![(0, 4), (4, 8)], workers: 4 };
        let mut a = arrivals(Some("OLD"), 2, 900, 0);
        let keys: Vec<String> = (0..160).map(|i| format!("P{i}")).collect();
        a.extend(keys.iter().enumerate().map(|(i, k)| Arrival {
            lane: 4 + (i % 8) as i32,
            key: Some(k),
            received_at: at(1000),
        }));
        let t = traffic(&a, &layout, &[], 10, &Hotspot::default());
        assert_eq!(t.lanes[0], Share { at: 2, messages: 900 });
        let b = t.busiest.unwrap();
        assert_eq!((b.seen, b.busiest, b.lanes), (160, 20, 8));
        assert!(!t.hot, "the old lane's burst is over: new messages are spread");
    }
}
