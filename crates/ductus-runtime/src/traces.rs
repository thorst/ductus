//! Traces of messages' journeys (`telemetry.otlp.traces` in ductus.yaml), sent with OTLP.
//!
//! A sampled message is one trace: a span for its receipt (until it's stored, so until its ACK),
//! one per destination from then until it's done there (the wait in the queue included), and under
//! that one per run of the destination's function and per try to send.
//!
//! **Nothing about a trace is stored or passed along.** A message's trace id, its receipt's span
//! id, each delivery's, and whether it's sampled at all are worked out from its id, so intake, each
//! worker, a resend next week and the engine after a restart all agree. `salt` (when this database's
//! first migration ran) keeps two databases' message 1 apart.
//!
//! **Off, it costs an `Option` check per message. On, it never holds a message up**: a sampled
//! message's spans go into a bounded queue that one task empties; a full queue loses spans, counted.
//! No span carries a payload, key or control id, and an error is said as the log says it (`Fault`).

use crate::fault::Fault;
use crate::otlp::{Otlp, proto};
use ductus_store::{MessageRef, Pending};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

/// Spans waiting to be pushed, at most (about 3 MB).
const QUEUE: usize = 8192;
/// Spans per push, at most, and how long the first of them waits for more.
const BATCH: usize = 1024;
const LINGER: Duration = Duration::from_secs(5);

pub struct Traces {
    /// A message whose hash is at most this is traced.
    threshold: u64,
    salt: OnceLock<u64>,
    queue: mpsc::Sender<proto::Span>,
    /// Taken by `start`.
    waiting: Mutex<Option<mpsc::Receiver<proto::Span>>>,
    pub sent: AtomicU64,
    /// Not sent: the queue was full, or the collector didn't take them.
    pub lost: AtomicU64,
}

/// What a hash is for, so one message's ids have nothing to do with each other.
#[derive(Clone, Copy)]
enum Use {
    TraceHigh = 1,
    /// Also what decides whether it's sampled, as a collector's own sampler would from a trace id.
    TraceLow,
    Receipt,
    Delivery,
}

/// splitmix64's finalizer: every bit of the input moves about half of the output's.
fn mix(x: u64) -> u64 {
    let x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    let x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn hash(salt: u64, what: Use, n: u64) -> u64 {
    mix(mix(salt.wrapping_add((what as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15))) ^ n).max(1) // an id is never all zeros
}

type TraceId = [u8; 16];
type SpanId = [u8; 8];

fn trace_id(salt: u64, message: i64) -> TraceId {
    let (high, low) = (hash(salt, Use::TraceHigh, message as u64), hash(salt, Use::TraceLow, message as u64));
    ((u128::from(high) << 64) | u128::from(low)).to_be_bytes()
}

fn receipt_id(salt: u64, message: i64) -> SpanId {
    hash(salt, Use::Receipt, message as u64).to_be_bytes()
}

fn now() -> u64 {
    chrono::Utc::now().timestamp_nanos_opt().map_or(0, |n| n.max(0) as u64)
}

fn failed(text: &str) -> Option<proto::SpanStatus> {
    Some(proto::SpanStatus { message: text.into(), code: proto::STATUS_ERROR })
}

/// One delivery being traced.
pub struct Delivery {
    trace: TraceId,
    id: SpanId,
    parent: SpanId,
    message: i64,
    /// Unix nanoseconds: when the message was received; a resend's, when a worker took it.
    start: u64,
}

impl Delivery {
    /// This delivery as W3C `traceparent`: what a Ductus link passes on, so the receiving
    /// engine's span joins this trace.
    pub fn traceparent(&self) -> String {
        let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
        format!("00-{}-{}-01", hex(&self.trace), hex(&self.id))
    }
}

impl Traces {
    pub fn new(sample: f64) -> Arc<Self> {
        let (queue, waiting) = mpsc::channel(QUEUE);
        Arc::new(Self {
            threshold: (sample.clamp(0.0, 1.0) * u64::MAX as f64) as u64, // saturates at 1.0
            salt: OnceLock::new(),
            queue,
            waiting: Mutex::new(Some(waiting)),
            sent: AtomicU64::new(0),
            lost: AtomicU64::new(0),
        })
    }

    /// The salt, when this message is traced: its own hash says so, or that of the message it was
    /// routed from (so a sampled journey goes on into the next interface). None until `start` has
    /// read the salt, moments after the engine's start.
    fn sampled(&self, message: i64, origin: Option<i64>) -> Option<u64> {
        let salt = *self.salt.get()?;
        let picked = |id: i64| hash(salt, Use::TraceLow, id as u64) <= self.threshold;
        (picked(message) || origin.is_some_and(picked)).then_some(salt)
    }

    fn add(&self, span: proto::Span) {
        if self.queue.try_send(span).is_err() {
            self.lost.fetch_add(1, Relaxed);
        }
    }

    /// A message was stored: `began` is when it was in hand whole.
    pub fn received(&self, interface: &str, message: i64, origin: Option<i64>, began: Instant) {
        let Some(salt) = self.sampled(message, origin) else { return };
        let end = now();
        self.add(proto::Span {
            trace_id: trace_id(salt, message).to_vec(),
            span_id: receipt_id(salt, message).to_vec(),
            name: format!("{interface} receive"),
            kind: proto::KIND_SERVER,
            start_time_unix_nano: end.saturating_sub(began.elapsed().as_nanos() as u64),
            end_time_unix_nano: end,
            attributes: vec![
                proto::KeyValue::new("ductus.interface", interface),
                proto::KeyValue::new("ductus.message.id", &message.to_string()),
            ],
            links: origin
                .map(|o| proto::SpanLink {
                    trace_id: trace_id(salt, o).to_vec(),
                    span_id: receipt_id(salt, o).to_vec(),
                })
                .into_iter()
                .collect(),
            ..Default::default()
        });
    }

    /// A message a Ductus link brought was stored, and the sending engine traced its delivery
    /// (`traceparent`, from the message's header): a receipt span in the sender's trace, under its
    /// delivery, so a trace viewer follows the message from one engine to the next. The
    /// message's own trace here stays derived from its id, as every other message's.
    pub fn received_from(&self, interface: &str, message: i64, sender: &str, began: Instant) {
        let Some((trace, parent, true)) = parse_traceparent(sender) else { return };
        let end = now();
        self.add(proto::Span {
            trace_id: trace.to_vec(),
            span_id: rand::random::<u64>().max(1).to_be_bytes().to_vec(),
            parent_span_id: parent.to_vec(),
            name: format!("{interface} receive (link)"),
            kind: proto::KIND_SERVER,
            start_time_unix_nano: end.saturating_sub(began.elapsed().as_nanos() as u64),
            end_time_unix_nano: end,
            attributes: vec![
                proto::KeyValue::new("ductus.interface", interface),
                proto::KeyValue::new("ductus.message.id", &message.to_string()),
            ],
            ..Default::default()
        });
    }

    /// A worker took a message for `destination`: its trace, when it's sampled.
    pub fn delivery(&self, message: &Pending, destination: i32) -> Option<Delivery> {
        let salt = self.sampled(message.id, message.origin)?;
        // The same span for every try at it, across restarts; a person's resend is a new one.
        let which = mix(((destination as u64) << 32) | u64::from(message.resends as u32));
        let received = message.received_at.timestamp_nanos_opt().map_or(0, |n| n.max(0) as u64);
        Some(Delivery {
            trace: trace_id(salt, message.id),
            id: hash(salt, Use::Delivery, message.id as u64 ^ which).to_be_bytes(),
            parent: receipt_id(salt, message.id),
            message: message.id,
            start: if message.resends == 0 { received } else { now() },
        })
    }

    /// One step of a delivery that just ended: its function's run, or a try to send.
    pub fn step(&self, d: &Delivery, name: &str, took: Duration, fault: Option<&Fault>) {
        let end = now();
        self.add(proto::Span {
            trace_id: d.trace.to_vec(),
            span_id: rand::random::<u64>().max(1).to_be_bytes().to_vec(),
            parent_span_id: d.id.to_vec(),
            name: name.into(),
            kind: if name == "send" { proto::KIND_CLIENT } else { proto::KIND_INTERNAL },
            start_time_unix_nano: end.saturating_sub(took.as_nanos() as u64),
            end_time_unix_nano: end,
            status: fault.and_then(|f| failed(f.for_everyone())),
            ..Default::default()
        });
    }

    /// A delivery is done: `sent`, `filtered` or `quarantined` (with why).
    pub fn done(&self, d: Delivery, interface: &str, destination: &str, outcome: &str, fault: Option<&Fault>) {
        let end = now();
        self.add(proto::Span {
            trace_id: d.trace.to_vec(),
            span_id: d.id.to_vec(),
            parent_span_id: d.parent.to_vec(),
            name: format!("{interface} → {destination}"),
            kind: proto::KIND_CONSUMER,
            // The database's clock said when it was received: never after the end, whatever ours says.
            start_time_unix_nano: d.start.min(end),
            end_time_unix_nano: end,
            attributes: vec![
                proto::KeyValue::new("ductus.interface", interface),
                proto::KeyValue::new("ductus.destination", destination),
                proto::KeyValue::new("ductus.message.id", &d.message.to_string()),
                proto::KeyValue::new("ductus.outcome", outcome),
            ],
            status: fault.and_then(|f| failed(f.for_everyone())),
            ..Default::default()
        });
    }

    /// A respond-mode request was answered with `status`. Nothing of it is stored, so it has no
    /// message id: it joins the caller's trace when the caller sent one (`traceparent`, whose
    /// sampled flag then decides), else it's sampled by chance.
    pub fn answered(&self, interface: &str, caller: Option<&str>, took: Duration, status: u16) {
        let caller = caller.and_then(parse_traceparent);
        let (trace, parent) = match caller {
            Some((_, _, false)) => return,
            Some((trace, parent, true)) => (trace, parent.to_vec()),
            None if rand::random::<u64>() <= self.threshold => {
                (rand::random::<u128>().max(1).to_be_bytes(), Vec::new())
            }
            None => return,
        };
        let end = now();
        self.add(proto::Span {
            trace_id: trace.to_vec(),
            span_id: rand::random::<u64>().max(1).to_be_bytes().to_vec(),
            parent_span_id: parent,
            name: format!("{interface} respond"),
            kind: proto::KIND_SERVER,
            start_time_unix_nano: end.saturating_sub(took.as_nanos() as u64),
            end_time_unix_nano: end,
            attributes: vec![
                proto::KeyValue::new("ductus.interface", interface),
                proto::KeyValue::new("http.response.status_code", &status.to_string()),
            ],
            status: if status >= 500 { failed(&format!("answered {status}")) } else { None },
            ..Default::default()
        });
    }
}

/// W3C's `traceparent` (`00-<trace id>-<span id>-<flags>`): its ids, and whether it's sampled.
fn parse_traceparent(header: &str) -> Option<(TraceId, SpanId, bool)> {
    let mut parts = header.trim().split('-');
    let (version, trace, parent, flags) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let hex = |s: &str, len: usize| s.len() == len && s.bytes().all(|b| b.is_ascii_hexdigit());
    if !hex(version, 2) || version == "ff" || !hex(trace, 32) || !hex(parent, 16) || !hex(flags, 2) {
        return None;
    }
    let trace = u128::from_str_radix(trace, 16).ok().filter(|t| *t != 0)?;
    let parent = u64::from_str_radix(parent, 16).ok().filter(|p| *p != 0)?;
    Some((trace.to_be_bytes(), parent.to_be_bytes(), u8::from_str_radix(flags, 16).ok()? & 1 == 1))
}

/// Read the salt, then push what's recorded until the engine ends. What's still queued at a stop
/// (the last few seconds') is lost: a stop waits for messages, not for telemetry.
pub fn start(otlp: &Arc<Otlp>, store: ductus_store::Store, ended: tokio_util::sync::CancellationToken) {
    let Some(traces) = otlp.traces.clone() else { return };
    let Some(mut waiting) = traces.waiting.lock().unwrap_or_else(|p| p.into_inner()).take() else { return };
    let otlp = otlp.clone();
    tokio::spawn(ended.run_until_cancelled_owned(async move {
        let salt = loop {
            match store.birthday().await {
                Ok(salt) => break salt,
                Err(e) => tracing::debug!(error = %format!("{e:#}"), "traces wait for the database"),
            }
            tokio::time::sleep(Duration::from_secs(10)).await;
        };
        let _ = traces.salt.set(mix(salt as u64));
        let mut spans = Vec::with_capacity(BATCH);
        // Asleep while nothing is traced: no timer runs until a first span is here.
        while waiting.recv_many(&mut spans, BATCH).await > 0 {
            let until = tokio::time::Instant::now() + LINGER;
            while spans.len() < BATCH {
                let room = BATCH - spans.len();
                match tokio::time::timeout_at(until, waiting.recv_many(&mut spans, room)).await {
                    Ok(n) if n > 0 => {}
                    _ => break,
                }
            }
            let count = spans.len() as u64;
            let taken = otlp.push_spans(std::mem::take(&mut spans)).await;
            (if taken { &traces.sent } else { &traces.lost }).fetch_add(count, Relaxed);
        }
    }));
}

/// `received` for a batch just stored, each message with the one it was routed from.
pub fn received_all(
    traces: Option<&Arc<Traces>>,
    interface: &str,
    stored: impl IntoIterator<Item = (MessageRef, Option<i64>)>,
    began: Instant,
) {
    let Some(traces) = traces else { return };
    for (message, origin) in stored {
        traces.received(interface, message.id, origin, began);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn traces(sample: f64) -> (Arc<Traces>, mpsc::Receiver<proto::Span>) {
        let t = Traces::new(sample);
        t.salt.set(7).unwrap();
        let rx = t.waiting.lock().unwrap().take().unwrap();
        (t, rx)
    }

    fn pending(id: i64, origin: Option<i64>, resends: i32) -> Pending {
        Pending {
            id,
            received_at: chrono::Utc::now(),
            payload: vec![],
            attempts: 0,
            origin,
            lane: 0,
            resends,
            ordering_key: None,
        }
    }

    #[test]
    fn the_share_sampled_is_the_one_asked_for() {
        for (sample, expected) in [(0.01, 900..1100), (0.5, 49_000..51_000), (1.0, 100_000..100_001)] {
            let (t, _rx) = traces(sample);
            let picked = (1..=100_000).filter(|id| t.sampled(*id, None).is_some()).count();
            assert!(expected.contains(&picked), "{sample}: {picked}");
        }
    }

    /// Receipt, delivery and tries agree without telling each other anything, on another engine
    /// and after a restart; a resend is a delivery of its own in the same trace.
    #[test]
    fn a_message_s_spans_make_one_trace() {
        let (t, mut rx) = traces(1.0);
        t.received("adt", 42, Some(41), Instant::now());
        let receipt = rx.try_recv().unwrap();
        let d = t.delivery(&pending(42, Some(41), 0), 3).unwrap();
        t.step(&d, "send", Duration::from_millis(5), Some(&Fault::quoting("HTTP 400", "SMITH^ANNA is unknown")));
        let step = rx.try_recv().unwrap();
        let (again, _rx) = traces(1.0);
        let retried = again.delivery(&pending(42, Some(41), 0), 3).unwrap();
        assert_eq!((retried.id, retried.trace), (d.id, d.trace), "another engine, the same span");
        assert_ne!(t.delivery(&pending(42, None, 1), 3).unwrap().id, d.id, "a resend");
        assert_ne!(t.delivery(&pending(42, None, 0), 4).unwrap().id, d.id, "another destination");
        t.done(d, "adt", "lab", "sent", None);
        let done = rx.try_recv().unwrap();
        assert!(receipt.trace_id == step.trace_id && step.trace_id == done.trace_id && receipt.trace_id.len() == 16);
        assert_eq!((&done.parent_span_id, &step.parent_span_id), (&receipt.span_id, &done.span_id));
        assert_eq!(step.status.unwrap().message, "HTTP 400", "never what quotes the message");
        t.received("epic", 41, None, Instant::now());
        let origin = rx.try_recv().unwrap();
        assert_eq!((&receipt.links[0].trace_id, &receipt.links[0].span_id), (&origin.trace_id, &origin.span_id));
        let (other, _rx) = traces(1.0);
        assert_eq!(other.sampled(1, None), Some(7));
        assert_ne!(trace_id(7, 1), trace_id(8, 1), "another database's message 1");
    }

    /// Over a Ductus link: the sending engine's delivery passes its `traceparent` on, and the
    /// receiving engine's receipt is a span under it, in the sender's trace.
    #[test]
    fn a_linked_message_s_receipt_joins_the_sender_s_trace() {
        let (sender, _rx) = traces(1.0);
        let d = sender.delivery(&pending(42, None, 0), 3).unwrap();
        let parent = d.traceparent();
        assert_eq!(parse_traceparent(&parent), Some((d.trace, d.id, true)));
        let (receiver, mut rx) = traces(f64::MIN_POSITIVE); // its own sampling: practically never
        receiver.received_from("adt-in", 7, &parent, Instant::now());
        let span = rx.try_recv().unwrap();
        assert_eq!((span.trace_id, span.parent_span_id), (d.trace.to_vec(), d.id.to_vec()));
        assert_eq!(span.name, "adt-in receive (link)");
        // A sender that didn't sample it, or said nothing readable: no span.
        let unsampled = format!("{}-00", parent.strip_suffix("-01").unwrap());
        receiver.received_from("adt-in", 8, &unsampled, Instant::now());
        receiver.received_from("adt-in", 9, "garbage", Instant::now());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn a_routed_message_is_traced_when_its_origin_is() {
        let (t, _rx) = traces(0.5);
        let (yes, no) = ((1..).find(|i| t.sampled(*i, None).is_some()), (1..).find(|i| t.sampled(*i, None).is_none()));
        assert!(t.sampled(no.unwrap(), yes).is_some() && t.sampled(no.unwrap(), no).is_none());
    }

    #[test]
    fn a_full_queue_loses_spans_and_counts_them() {
        let (t, _rx) = traces(1.0);
        for id in 0..QUEUE as i64 + 5 {
            t.received("adt", id, None, Instant::now());
        }
        assert_eq!(t.lost.load(Relaxed), 5);
    }

    #[test]
    fn a_request_joins_its_caller_s_trace() {
        let (t, mut rx) = traces(f64::MIN_POSITIVE); // by chance: practically never
        let caller = |flags: &str| format!("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-{flags}");
        t.answered("api", Some(&caller("00")), Duration::ZERO, 200);
        assert!(rx.try_recv().is_err(), "the caller isn't sampling it");
        t.answered("api", Some(&caller("01")), Duration::ZERO, 503);
        let span = rx.try_recv().unwrap();
        assert_eq!(span.trace_id[..4], [0x4b, 0xf9, 0x2f, 0x35]);
        assert_eq!(span.parent_span_id, [0x00, 0xf0, 0x67, 0xaa, 0x0b, 0xa9, 0x02, 0xb7]);
        assert_eq!(span.status.unwrap().code, proto::STATUS_ERROR);
        for bad in ["", "00-zz-11-01", "00-00000000000000000000000000000000-00f067aa0ba902b7-01", "ff-é"] {
            assert!(parse_traceparent(bad).is_none(), "{bad}");
        }
    }

    /// What recording costs the message's path: `cargo test --release -p ductus-runtime what_a_span_costs -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn what_a_span_costs() {
        let per = |n: u32, f: &mut dyn FnMut(i64)| {
            let began = Instant::now();
            (0..n).for_each(|i| f(i64::from(i)));
            began.elapsed() / n
        };
        let (t, _rx) = traces(1e-12);
        println!(
            "a message not sampled: {:?}",
            per(10_000_000, &mut |i| {
                std::hint::black_box(t.sampled(i, None));
            })
        );
        let (t, mut rx) = traces(1.0);
        let message = pending(1, None, 0);
        println!(
            "a sampled delivery (receipt, function, send, done): {:?}",
            per(1_000_000, &mut |i| {
                t.received("adt-in", i, None, Instant::now());
                let d = t.delivery(&message, 1).unwrap();
                t.step(&d, "transform", Duration::ZERO, None);
                t.step(&d, "send", Duration::ZERO, None);
                t.done(d, "adt-in", "lab", "sent", None);
                while rx.try_recv().is_ok() {}
            })
        );
    }
}
