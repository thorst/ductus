//! Prometheus metrics: `GET /api/v1/metrics` in Prometheus's text format, for Prometheus,
//! Grafana Agent, Datadog, and anything else that scrapes it. Needs a viewer token like every
//! other call (Prometheus: `authorization: { credentials: dux_... }` and
//! `metrics_path: /api/v1/metrics` in the scrape config).
//!
//! Counters and histograms count since the engine started (`rate()` handles restarts); queue
//! sizes come from the database at each scrape (one query, from the queue indexes).
//!
//! The same families go to an OTLP collector when `telemetry.otlp` is set (`crate::otlp`): both
//! are read by `collect`, once each time.

use super::{ApiError, Caller, Eng, Shared};
use crate::control::DrainState;
use crate::stats::{self, Prometheus, Sink};
use axum::http::header;
use axum::response::IntoResponse;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new().routes(routes!(metrics))
}

/// A family of series `/metrics` serves.
pub struct Metric {
    pub name: &'static str,
    /// `counter`, `gauge` or `histogram`.
    pub kind: &'static str,
    /// The labels each series has.
    pub labels: &'static str,
    /// What it measures (the HELP line, and the reference page).
    pub help: &'static str,
}

/// Every family `/metrics` serves, in the order it serves them: the reference page (`ductus
/// reference`) is made from this, and serving a family that isn't here panics in the tests.
pub const METRICS: &[Metric] = &[
    Metric {
        name: "ductus_start_time_seconds",
        kind: "gauge",
        labels: "",
        help: "When the engine started (Unix time).",
    },
    Metric {
        name: "ductus_draining",
        kind: "gauge",
        labels: "",
        help: "1 while draining or drained (not taking new messages).",
    },
    Metric {
        name: "ductus_alerts_open",
        kind: "gauge",
        labels: "severity",
        help: "Open alerts, by severity. Only with `alerts:` in ductus.yaml.",
    },
    Metric {
        name: "ductus_alert_send_failures_total",
        kind: "counter",
        labels: "channel",
        help: "Alert notifications that couldn't be sent (each try counts), by channel (`owner`: owners' addresses). A failing channel can't alert about itself: watch this.",
    },
    Metric {
        name: "ductus_watchdog_ends_total",
        kind: "counter",
        labels: "",
        help: "Times the service ended this server's engine for hanging (the watchdog, 1.2.10), as its hangs folder records them: it doesn't reset when the engine restarts. Only when a service runs the engine (systemd, the Windows service). Anything above 0 is a defect: send us the report (`ductus report hang`).",
    },
    Metric {
        name: "ductus_stalls_total",
        kind: "counter",
        labels: "",
        help: "Times the engine's scheduler stopped for 10 s or more and then ran again, since the engine started (the stall detector, 1.2.10). One that doesn't run again is ended by the watchdog instead. Anything above 0 is worth a report (`ductus report hang`).",
    },
    Metric {
        name: "ductus_certificate_expiry_seconds",
        kind: "gauge",
        labels: "side, resource, host, port",
        help: "Seconds until the earliest expiry in a certificate chain (negative once expired): a server's as of its last check (side remote), or one the engine presents (side ours: host is this server, port 0).",
    },
    Metric {
        name: "ductus_interface_stopped",
        kind: "gauge",
        labels: "interface",
        help: "1 if the interface was stopped because its code ran away.",
    },
    Metric {
        name: "ductus_messages_received_total",
        kind: "counter",
        labels: "interface",
        help: "Messages stored and queued.",
    },
    Metric {
        name: "ductus_messages_duplicate_total",
        kind: "counter",
        labels: "interface",
        help: "Messages stored as duplicates (not queued).",
    },
    Metric {
        name: "ductus_link_unproven_total",
        kind: "counter",
        labels: "interface",
        help: "Messages over the Ductus link that weren't signed, or whose signatures didn't check out (an interface with `signed`): taken with `on_failure: warn`, sent back with `refuse`.",
    },
    Metric {
        name: "ductus_messages_store_failures_total",
        kind: "counter",
        labels: "interface",
        help: "Messages that couldn't be stored (the sender was told to retry).",
    },
    Metric {
        name: "ductus_empty_keys_total",
        kind: "counter",
        labels: "interface, key",
        help: "Messages stored whose key read empty: `key=\"ordering\"` (`ordering.key`: it waited in one lane with every other keyless message) or `key=\"dedupe\"` (every `dedupe.keys` empty: not checked for duplicates). Only for interfaces with that key. Mostly empty means a wrong key path (the interface is `keyless`).",
    },
    Metric {
        name: "ductus_deliveries_total",
        kind: "counter",
        labels: "interface, destination, outcome",
        help: "Messages a destination finished, by outcome (sent, filtered, quarantined).",
    },
    Metric {
        name: "ductus_delivery_retries_total",
        kind: "counter",
        labels: "interface, destination",
        help: "Temporary failures (each retry counts).",
    },
    Metric {
        name: "ductus_fallback_sent_total",
        kind: "counter",
        labels: "interface, destination",
        help: "Messages a destination sent to its `fallback:` receiver while its own was down (counted in `ductus_deliveries_total` too). Only for destinations with a fallback.",
    },
    Metric {
        name: "ductus_link_standby",
        kind: "gauge",
        labels: "interface, destination",
        help: "1 while a `ductus:` destination sends to one of its `standby` receivers, 0 on its `host` (1.2.9). Only for links with a standby.",
    },
    Metric {
        name: "ductus_link_switches_total",
        kind: "counter",
        labels: "interface, destination",
        help: "Times a `ductus:` destination moved to another of its receivers (its `host` or a `standby`) since the engine started. Only for links with a standby.",
    },
    Metric {
        name: "ductus_delivery_latency_seconds",
        kind: "histogram",
        labels: "interface, destination",
        help: "From receipt to sent, waiting in the queue included.",
    },
    Metric {
        name: "ductus_wait_seconds",
        kind: "histogram",
        labels: "interface, destination",
        help: "From stored to the destination's worker picking the message up, its first try: the backlog, a pause, its key's order (1.1.3).",
    },
    Metric {
        name: "ductus_send_seconds",
        kind: "histogram",
        labels: "interface, destination",
        help: "Each successful send: the receiver's time.",
    },
    Metric {
        name: "ductus_transform_seconds",
        kind: "histogram",
        labels: "interface, destination",
        help: "The destination's function, per message.",
    },
    Metric {
        name: "ductus_receive_seconds",
        kind: "histogram",
        labels: "interface",
        help: "Each message's receipt, from read to stored and acknowledged: keys, dedupe, the insert (a batch's time for each message in it, 1.1.3).",
    },
    Metric {
        name: "ductus_queue_pending",
        kind: "gauge",
        labels: "interface, destination",
        help: "Messages waiting for a destination.",
    },
    Metric {
        name: "ductus_queue_quarantined",
        kind: "gauge",
        labels: "interface, destination",
        help: "Messages quarantined by a destination (needing a person).",
    },
    Metric {
        name: "ductus_queue_oldest_seconds",
        kind: "gauge",
        labels: "interface, destination",
        help: "How long the oldest message waiting for a destination has waited.",
    },
    Metric {
        name: "ductus_destination_state",
        kind: "gauge",
        labels: "interface, destination",
        help: "0 ok, 1 behind (past its `behind` limit), 2 error (quarantined messages), 3 stalled, 4 paused, 5 fallback (its receiver is down: messages go to its `fallback:`). The numbers aren't an order: fallback is the mildest problem.",
    },
    Metric {
        name: "ductus_interface_state",
        kind: "gauge",
        labels: "interface",
        help: "0 ok, 1 silent (nothing within `active_within`), 2 missed (nothing by `active_by`), 3 stopped, 4 keyless (keys read empty: `empty_keys`), 5 hotspot (one lane carries most messages: `hotspot`). The numbers aren't an order: hotspot is the mildest problem, then keyless.",
    },
    Metric {
        name: "ductus_busiest_lane_share",
        kind: "gauge",
        labels: "interface",
        help: "The share (0 to 1) of an interface's latest messages with an ordering key (`monitor.hotspot.last`) that its busiest lane carried; only interfaces with at least 2 lanes, once a message arrived. 1 / lanes is even.",
    },
    Metric {
        name: "ductus_destination_paused",
        kind: "gauge",
        labels: "interface, destination",
        help: "1 while a destination is paused on purpose (`ductus pause`).",
    },
    Metric {
        name: "ductus_held_messages",
        kind: "gauge",
        labels: "interface, status",
        help: "Unfinished messages past their retention, in the held area (as of the hourly retention run).",
    },
    Metric {
        name: "ductus_held_bytes",
        kind: "gauge",
        labels: "",
        help: "Disk used by the held area (as of the hourly retention run).",
    },
    Metric {
        name: "ductus_database_health_score",
        kind: "gauge",
        labels: "",
        help: "The database's health (1.3.2): 100, less 15 for each warning the engine's hourly look at its own tables found (the Database page lists them).",
    },
    Metric {
        name: "ductus_database_maintenance_waiting",
        kind: "gauge",
        labels: "",
        help: "Maintenance tasks found needed and not done yet (`database_maintenance`); one waiting a day opens the `database` alert.",
    },
    Metric {
        name: "ductus_archive_messages",
        kind: "gauge",
        labels: "interface",
        help: "Messages in the archive (1.3.1), per interface that archives (`archive: true`). Only where the archive's task runs.",
    },
    Metric {
        name: "ductus_archive_bytes",
        kind: "gauge",
        labels: "interface, as",
        help: "What the archived messages took as received (`as=\"received\"`) and take compressed in the archive (`as=\"stored\"`; the index rows add about 200 bytes a message).",
    },
    Metric {
        name: "ductus_archive_behind_seconds",
        kind: "gauge",
        labels: "interface",
        help: "How far behind the archive is: everything received before now minus this is archived. About 300 (5 minutes) when it keeps up, up to an hour on a quiet interface; more means it's catching up, or no engine runs it. Partitions wait for it, so nothing is lost, but the hot store grows meanwhile.",
    },
    Metric {
        name: "ductus_http_request_seconds",
        kind: "histogram",
        labels: "interface",
        help: "Respond-mode HTTP requests: time in the engine.",
    },
    Metric {
        name: "ductus_http_request_errors_total",
        kind: "counter",
        labels: "interface",
        help: "Respond-mode HTTP requests that failed.",
    },
    Metric {
        name: "ductus_http_calls_total",
        kind: "counter",
        labels: "interface, caller, answer",
        help: "Requests to HTTP sources with `auth`, `limit` or `schema`, by caller (its name in `auth`; empty when unknown) and answer: `accepted`, `unauthorized` (401), `limited` (429), `invalid` (400: the schema) or `unavailable` (503: the identity provider's keys couldn't be read).",
    },
    Metric {
        name: "ductus_resource_call_seconds",
        kind: "histogram",
        labels: "kind, resource",
        help: "Calls from interface code to a database or API.",
    },
    Metric {
        name: "ductus_resource_call_errors_total",
        kind: "counter",
        labels: "kind, resource",
        help: "Calls that failed (network, SQL, timeout).",
    },
    Metric {
        name: "ductus_lookup_cache_hits_total",
        kind: "counter",
        labels: "kind, resource",
        help: "Lookups answered from the engine's shared cache (`cache` in the code) instead of a call.",
    },
    Metric {
        name: "ductus_lookup_cache_stale_total",
        kind: "counter",
        labels: "kind, resource",
        help: "Lookups answered with a kept answer past its time, because the source couldn't be reached (`stale` in the code).",
    },
    Metric {
        name: "ductus_lookup_cache_bytes",
        kind: "gauge",
        labels: "",
        help: "Memory the shared lookup cache holds now, about (at most `lookups.cache_mb`).",
    },
    Metric {
        name: "ductus_heap_used_bytes",
        kind: "gauge",
        labels: "thread, interface",
        help: "Bytes the isolate's JavaScript objects take after its last garbage collection (live, and garbage the last minor collection didn't reach). One series per worker thread (`thread`); `interface` only on a dedicated interface's own thread: a shared pool thread's isolate holds all its interfaces together.",
    },
    Metric {
        name: "ductus_heap_limit_bytes",
        kind: "gauge",
        labels: "thread, interface",
        help: "The isolate's heap limit (`isolates.heap_mb`; raised by a quarter each time code that reached it is stopped).",
    },
    Metric {
        name: "ductus_heap_old_live_bytes",
        kind: "gauge",
        labels: "thread, interface",
        help: "The old generation right after the last full collection: what the code keeps. Rising across hours of steady traffic means code keeps something per message. 0 before the first full collection.",
    },
    Metric {
        name: "ductus_heap_allocated_bytes_total",
        kind: "counter",
        labels: "thread, interface",
        help: "Bytes the isolate has allocated, as of its last collection (its rate over messages' is bytes allocated per message).",
    },
    Metric {
        name: "ductus_gc_collections_total",
        kind: "counter",
        labels: "thread, interface, kind",
        help: "Garbage collections, by kind: `minor` (the young generation: frequent, short), `major` (everything: rarer, longer).",
    },
    Metric {
        name: "ductus_gc_pause_seconds_total",
        kind: "counter",
        labels: "thread, interface, kind",
        help: "Time the isolate's code was paused by garbage collection, by kind (incremental marking between pauses not included).",
    },
    Metric {
        name: "ductus_otlp_push_failures_total",
        kind: "counter",
        labels: "",
        help: "Pushes to the OTLP collector that failed or that it refused in part (each counts once). Only with `telemetry.otlp` in ductus.yaml. A failed push isn't sent again: the next carries the totals.",
    },
    Metric {
        name: "ductus_trace_spans_total",
        kind: "counter",
        labels: "outcome",
        help: "Spans of traced messages, by outcome: `sent` to the OTLP collector, or `lost` (it didn't take them, or more came than it took). Only with `telemetry.otlp.traces` in ductus.yaml.",
    },
];

/// Start a family from `METRICS`.
fn family(out: &mut impl Sink, name: &str) {
    let m = METRICS.iter().find(|m| m.name == name).unwrap_or_else(|| panic!("{name} isn't in METRICS"));
    out.family(m);
}

/// Metrics in Prometheus's text format: messages received and delivered, retries, timings
/// (receipt to sent, sends, transforms, respond-mode requests, database and API calls), queue
/// sizes, stopped interfaces, drain state.
#[utoipa::path(
    get, path = "/metrics", operation_id = "get_metrics", tag = "engine",
    responses((status = 200, description = "Prometheus text format (0.0.4)", body = String, content_type = "text/plain"))
)]
async fn metrics(engine: Eng, _caller: Caller) -> Result<impl IntoResponse, ApiError> {
    let mut out = Prometheus::new();
    collect(&engine, &mut out).await?;
    Ok(([(header::CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")], out.finish()))
}

/// Every family in `METRICS`, read once into `out`: what `/metrics` serves and what an OTLP push
/// carries. Queue sizes come from the database (one query, `Engine::snapshot`); everything else
/// from memory.
pub(crate) async fn collect(engine: &Shared, out: &mut (impl Sink + Send)) -> anyhow::Result<()> {
    let interfaces = engine.interfaces();
    let snapshot = engine.snapshot().await?;

    family(out, "ductus_start_time_seconds");
    out.sample(&[], engine.started_at.timestamp().into());
    let draining = !matches!(engine.drain_state(), DrainState::Accepting);
    family(out, "ductus_draining");
    out.sample(&[], u8::from(draining).into());

    if let Some(a) = &engine.alerts {
        let rows: Vec<_> =
            engine.store.alerts().await?.into_iter().filter(|r| super::alerts::ours(engine, r)).collect();
        family(out, "ductus_alerts_open");
        for severity in ["warning", "critical"] {
            let open = rows.iter().filter(|r| r.is_open() && r.severity.as_deref() == Some(severity)).count();
            out.sample(&[("severity", severity)], open.into());
        }
        family(out, "ductus_alert_send_failures_total");
        for (channel, failed) in a.failures() {
            out.sample(&[("channel", &channel)], failed.into());
        }
    }
    if crate::hangs::dir().is_some() {
        family(out, "ductus_watchdog_ends_total");
        out.sample(&[], crate::hangs::found().map_or(0, |f| f.total).into());
    }
    family(out, "ductus_stalls_total");
    out.sample(&[], crate::stall::stalls().into());
    let certificates = engine.certificates();
    if !certificates.is_empty() {
        use crate::certificates::Side;
        // Ours are read from memory; the table only for the servers the engine checks.
        let seen = if certificates.iter().any(|t| t.side == Side::Remote) {
            engine.store.certificates().await?
        } else {
            Vec::new()
        };
        family(out, "ductus_certificate_expiry_seconds");
        let now = chrono::Utc::now();
        for t in certificates.iter() {
            let ends = match crate::certificates::our_row(t, &engine.tls, now) {
                Some(ours) => ours.chain_min_not_after,
                None => seen
                    .iter()
                    .find(|c| c.resource == t.resource && c.host == t.host && c.port == i32::from(t.port))
                    .and_then(|c| c.chain_min_not_after),
            };
            if let Some(ends) = ends {
                let port = t.port.to_string();
                let labels = [("side", t.side.label()), ("resource", &t.resource), ("host", &t.host), ("port", &port)];
                out.sample(&labels, (ends - now).num_seconds().into());
            }
        }
    }
    family(out, "ductus_interface_stopped");
    for i in interfaces.iter() {
        out.sample(&[("interface", &i.config.name)], u8::from(i.health.stopped().is_some()).into());
    }
    let queued = || interfaces.iter().filter(|i| !i.config.responds());
    for (name, value) in [
        (
            "ductus_messages_received_total",
            (|s: &stats::InterfaceStats| stats::get(&s.received)) as fn(&stats::InterfaceStats) -> u64,
        ),
        ("ductus_messages_duplicate_total", |s| stats::get(&s.duplicates)),
        ("ductus_link_unproven_total", |s| stats::get(&s.unproven)),
        ("ductus_messages_store_failures_total", |s| stats::get(&s.store_failures)),
    ] {
        family(out, name);
        for i in queued() {
            out.sample(&[("interface", &i.config.name)], value(&i.stats).into());
        }
    }
    family(out, "ductus_empty_keys_total");
    for i in queued() {
        let name = i.config.name.as_str();
        if i.config.ordering.key.is_some() {
            let empty = stats::get(&i.stats.ordering_keys_empty);
            out.sample(&[("interface", name), ("key", "ordering")], empty.into());
        }
        if i.config.dedupe.is_some() {
            let empty = stats::get(&i.stats.dedupe_keys_empty);
            out.sample(&[("interface", name), ("key", "dedupe")], empty.into());
        }
    }

    // Each destination's samples, labelled with its interface and name.
    let each = |f: &mut dyn FnMut(&crate::control::Running, usize)| {
        for i in queued() {
            for n in 0..i.destinations.len() {
                f(i, n);
            }
        }
    };
    family(out, "ductus_deliveries_total");
    each(&mut |i, n| {
        let d = &i.destinations[n].stats;
        for (outcome, count) in [("sent", &d.sent), ("filtered", &d.filtered), ("quarantined", &d.quarantined)] {
            let labels = [("interface", i.config.name.as_str()), ("destination", &d.name), ("outcome", outcome)];
            out.sample(&labels, stats::get(count).into());
        }
    });
    family(out, "ductus_delivery_retries_total");
    each(&mut |i, n| {
        let d = &i.destinations[n].stats;
        out.sample(&[("interface", &i.config.name), ("destination", &d.name)], stats::get(&d.retries).into());
    });
    family(out, "ductus_fallback_sent_total");
    each(&mut |i, n| {
        if i.config.destinations().nth(n).is_some_and(|(_, d)| d.fallback.is_some()) {
            let d = &i.destinations[n].stats;
            out.sample(&[("interface", &i.config.name), ("destination", &d.name)], stats::get(&d.to_fallback).into());
        }
    });
    // A link with a standby (1.2.9): which receiver it's on, and how often it moved.
    let has_standby = |i: &crate::control::Running, n: usize| {
        i.config.destinations().nth(n).is_some_and(|(_, d)| match &d.connector {
            ductus_core::config::Destination::Ductus(l) => !l.standby.is_empty(),
            _ => false,
        })
    };
    for (name, pick) in [
        ("ductus_link_standby", (|s: &crate::link::Said| u64::from(s.standby)) as fn(&crate::link::Said) -> u64),
        ("ductus_link_switches_total", |s| s.switches),
    ] {
        family(out, name);
        each(&mut |i, n| {
            if has_standby(i, n) {
                let d = &i.destinations[n].stats;
                let value = d.link_said().map(|s| pick(&s)).unwrap_or(0);
                out.sample(&[("interface", &i.config.name), ("destination", &d.name)], value.into());
            }
        });
    }
    for (name, pick) in [
        (
            "ductus_delivery_latency_seconds",
            (|d: &stats::DestinationStats| &d.latency) as fn(&stats::DestinationStats) -> &stats::Histogram,
        ),
        ("ductus_wait_seconds", |d| &d.wait),
        ("ductus_send_seconds", |d| &d.send),
        ("ductus_transform_seconds", |d| &d.transform),
    ] {
        family(out, name);
        each(&mut |i, n| {
            let d = &i.destinations[n].stats;
            out.histogram(&[("interface", &i.config.name), ("destination", &d.name)], pick(d));
        });
    }

    let now = chrono::Utc::now();
    for name in
        ["ductus_queue_pending", "ductus_queue_quarantined", "ductus_queue_oldest_seconds", "ductus_destination_state"]
    {
        family(out, name);
        each(&mut |i, n| {
            let d = &i.destinations[n];
            let value: stats::Value = match name {
                "ductus_queue_pending" => snapshot.queue(d.id).pending.into(),
                "ductus_queue_quarantined" => snapshot.queue(d.id).quarantined.into(),
                "ductus_queue_oldest_seconds" => snapshot.oldest_age(d.id).map_or(0.0, |a| a.as_secs_f64()).into(),
                _ => (engine.diagnose(i, n, &snapshot, now).state as u8).into(),
            };
            out.sample(&[("interface", &i.config.name), ("destination", &d.name)], value);
        });
    }
    family(out, "ductus_interface_state");
    for i in queued() {
        out.sample(&[("interface", &i.config.name)], (engine.interface_state(i, now).0 as u8).into());
    }
    family(out, "ductus_busiest_lane_share");
    for i in queued() {
        if let Some(seen) = i.intake.as_ref().and_then(|intake| intake.lanes_seen()).filter(|s| s.seen > 0) {
            out.sample(&[("interface", &i.config.name)], (seen.busiest as f64 / seen.seen as f64).into());
        }
    }
    family(out, "ductus_destination_paused");
    each(&mut |i, n| {
        let d = &i.destinations[n];
        out.sample(
            &[("interface", &i.config.name), ("destination", &d.name)],
            u8::from(engine.paused(d.id).is_some()).into(),
        );
    });

    // Counted by the hourly retention run (counting every held row at each scrape could be slow).
    if let Some(last) = engine.retention.last_drop() {
        family(out, "ductus_held_messages");
        for i in &last.held.interfaces {
            out.sample(&[("interface", &i.interface), ("status", "pending")], i.pending.into());
            out.sample(&[("interface", &i.interface), ("status", "quarantined")], i.quarantined.into());
        }
        family(out, "ductus_held_bytes");
        out.sample(&[], last.held.months.iter().map(|m| m.bytes).sum::<i64>().into());
    }

    // Read by the hourly maintenance run, not at each scrape.
    if let Some(report) = engine.retention.maintenance.last() {
        family(out, "ductus_database_health_score");
        out.sample(&[], i64::from(report.score).into());
        family(out, "ductus_database_maintenance_waiting");
        out.sample(&[], (report.waiting.len() as i64).into());
    }

    // The archive's own table, small (a row per interface that archives): read at each scrape,
    // only where the archive's task runs.
    if engine.retention.archiving() {
        let archives: Vec<_> = engine.retention.archive().await?.into_iter().filter(|a| a.enabled).collect();
        family(out, "ductus_archive_messages");
        for a in &archives {
            out.sample(&[("interface", &a.interface)], a.messages.into());
        }
        family(out, "ductus_archive_bytes");
        for a in &archives {
            out.sample(&[("interface", &a.interface), ("as", "received")], a.raw_bytes.into());
            out.sample(&[("interface", &a.interface), ("as", "stored")], a.stored_bytes.into());
        }
        family(out, "ductus_archive_behind_seconds");
        for a in archives.iter().filter_map(|a| a.through.map(|t| (a, t))) {
            out.sample(&[("interface", &a.0.interface)], (chrono::Utc::now() - a.1).num_seconds().max(0).into());
        }
    }

    let responding = || interfaces.iter().filter(|i| i.config.responds());
    family(out, "ductus_http_request_seconds");
    for i in responding() {
        out.histogram(&[("interface", &i.config.name)], &i.stats.requests);
    }
    family(out, "ductus_http_request_errors_total");
    for i in responding() {
        out.sample(&[("interface", &i.config.name)], stats::get(&i.stats.request_errors).into());
    }

    family(out, "ductus_http_calls_total");
    for (interface, caller, answer, n) in crate::callers::calls() {
        out.sample(&[("interface", &interface), ("caller", &caller), ("answer", answer)], n.into());
    }

    family(out, "ductus_receive_seconds");
    for i in interfaces.iter().filter(|i| !i.config.responds()) {
        out.histogram(&[("interface", &i.config.name)], &i.stats.receive);
    }

    family(out, "ductus_resource_call_seconds");
    for (kind, name, s) in engine.calls.all() {
        out.histogram(&[("kind", kind), ("resource", name)], &s.calls);
    }
    family(out, "ductus_resource_call_errors_total");
    for (kind, name, s) in engine.calls.all() {
        out.sample(&[("kind", kind), ("resource", name)], stats::get(&s.errors).into());
    }
    family(out, "ductus_lookup_cache_hits_total");
    for (kind, name, s) in engine.calls.all() {
        out.sample(&[("kind", kind), ("resource", name)], stats::get(&s.kept).into());
    }
    family(out, "ductus_lookup_cache_stale_total");
    for (kind, name, s) in engine.calls.all() {
        out.sample(&[("kind", kind), ("resource", name)], stats::get(&s.stale).into());
    }
    family(out, "ductus_lookup_cache_bytes");
    out.sample(&[], (engine.lookups.held().bytes as u64).into());

    // Each isolate as of its last collection (written by V8's GC callbacks: nothing waits here).
    let isolates = engine.isolates.read();
    let thread = |i: &stats::IsolateHeap, kind: Option<&'static str>| {
        let mut labels = vec![("thread", i.thread.clone())];
        labels.extend(i.interface.clone().map(|interface| ("interface", interface)));
        labels.extend(kind.map(|k| ("kind", k.to_string())));
        labels
    };
    for (name, value) in [
        ("ductus_heap_used_bytes", (|h: &ductus_script::Heap| h.used) as fn(&ductus_script::Heap) -> u64),
        ("ductus_heap_limit_bytes", |h| h.limit),
        ("ductus_heap_old_live_bytes", |h| h.old_live),
        ("ductus_heap_allocated_bytes_total", |h| h.allocated),
    ] {
        family(out, name);
        for i in &isolates {
            sample_owned(out, &thread(i, None), value(&i.heap).into());
        }
    }
    family(out, "ductus_gc_collections_total");
    for i in &isolates {
        for kind in ductus_script::GcKind::ALL {
            sample_owned(out, &thread(i, Some(kind.label())), i.heap.collections[kind as usize].into());
        }
    }
    family(out, "ductus_gc_pause_seconds_total");
    for i in &isolates {
        for kind in ductus_script::GcKind::ALL {
            let seconds = i.heap.pause_nanos[kind as usize] as f64 / 1e9;
            sample_owned(out, &thread(i, Some(kind.label())), seconds.into());
        }
    }

    if let Some(otlp) = &engine.otlp {
        family(out, "ductus_otlp_push_failures_total");
        out.sample(&[], otlp.failures().into());
        if let Some(traces) = &otlp.traces {
            family(out, "ductus_trace_spans_total");
            out.sample(&[("outcome", "sent")], stats::get(&traces.sent).into());
            out.sample(&[("outcome", "lost")], stats::get(&traces.lost).into());
        }
    }
    Ok(())
}

/// A sample whose label values are owned (`String`s made for it).
fn sample_owned(out: &mut impl Sink, labels: &[(&'static str, String)], value: stats::Value) {
    let labels: Vec<(&str, &str)> = labels.iter().map(|(k, v)| (*k, v.as_str())).collect();
    out.sample(&labels, value);
}
