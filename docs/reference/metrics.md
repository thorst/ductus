# Prometheus metrics

`GET /api/v1/metrics` serves these in Prometheus's text format, for Prometheus, Grafana Agent, Datadog or anything else that scrapes it. It needs a token like every other call: in Prometheus's scrape configuration, `metrics_path: /api/v1/metrics` and `authorization: { credentials: dux_… }` (a viewer token: `ductus token create prometheus --role viewer`).

Counters and histograms count from when the engine started (`rate()` and `increase()` handle restarts); queue sizes are read from the database at each scrape. Each destination adds a series per family, so very many destinations mean many series.

| Metric | Type | Labels | What it measures |
|---|---|---|---|
| `ductus_start_time_seconds` | gauge |  | When the engine started (Unix time). |
| `ductus_draining` | gauge |  | 1 while draining or drained (not taking new messages). |
| `ductus_alerts_open` | gauge | `severity` | Open alerts, by severity. Only with `alerts:` in ductus.yaml. |
| `ductus_alert_send_failures_total` | counter | `channel` | Alert notifications that couldn't be sent (each try counts), by channel (`owner`: owners' addresses). A failing channel can't alert about itself: watch this. |
| `ductus_watchdog_ends_total` | counter |  | Times the service ended this server's engine for hanging (the watchdog, 1.2.10), as its hangs folder records them: it doesn't reset when the engine restarts. Only when a service runs the engine (systemd, the Windows service). Anything above 0 is a defect: send us the report (`ductus report hang`). |
| `ductus_stalls_total` | counter |  | Times the engine's scheduler stopped for 10 s or more and then ran again, since the engine started (the stall detector, 1.2.10). One that doesn't run again is ended by the watchdog instead. Anything above 0 is worth a report (`ductus report hang`). |
| `ductus_certificate_expiry_seconds` | gauge | `side`, `resource`, `host`, `port` | Seconds until the earliest expiry in a certificate chain (negative once expired): a server's as of its last check (side remote), or one the engine presents (side ours: host is this server, port 0). |
| `ductus_interface_stopped` | gauge | `interface` | 1 if the interface was stopped because its code ran away. |
| `ductus_messages_received_total` | counter | `interface` | Messages stored and queued. |
| `ductus_messages_duplicate_total` | counter | `interface` | Messages stored as duplicates (not queued). |
| `ductus_link_unproven_total` | counter | `interface` | Messages over the Ductus link that weren't signed, or whose signatures didn't check out (an interface with `signed`): taken with `on_failure: warn`, sent back with `refuse`. |
| `ductus_messages_store_failures_total` | counter | `interface` | Messages that couldn't be stored (the sender was told to retry). |
| `ductus_empty_keys_total` | counter | `interface`, `key` | Messages stored whose key read empty: `key="ordering"` (`ordering.key`: it waited in one lane with every other keyless message) or `key="dedupe"` (every `dedupe.keys` empty: not checked for duplicates). Only for interfaces with that key. Mostly empty means a wrong key path (the interface is `keyless`). |
| `ductus_deliveries_total` | counter | `interface`, `destination`, `outcome` | Messages a destination finished, by outcome (sent, filtered, quarantined). |
| `ductus_delivery_retries_total` | counter | `interface`, `destination` | Temporary failures (each retry counts). |
| `ductus_fallback_sent_total` | counter | `interface`, `destination` | Messages a destination sent to its `fallback:` receiver while its own was down (counted in `ductus_deliveries_total` too). Only for destinations with a fallback. |
| `ductus_link_standby` | gauge | `interface`, `destination` | 1 while a `ductus:` destination sends to one of its `standby` receivers, 0 on its `host` (1.2.9). Only for links with a standby. |
| `ductus_link_switches_total` | counter | `interface`, `destination` | Times a `ductus:` destination moved to another of its receivers (its `host` or a `standby`) since the engine started. Only for links with a standby. |
| `ductus_delivery_latency_seconds` | histogram | `interface`, `destination` | From receipt to sent, waiting in the queue included. |
| `ductus_wait_seconds` | histogram | `interface`, `destination` | From stored to the destination's worker picking the message up, its first try: the backlog, a pause, its key's order (1.1.3). |
| `ductus_send_seconds` | histogram | `interface`, `destination` | Each successful send: the receiver's time. |
| `ductus_transform_seconds` | histogram | `interface`, `destination` | The destination's function, per message. |
| `ductus_receive_seconds` | histogram | `interface` | Each message's receipt, from read to stored and acknowledged: keys, dedupe, the insert (a batch's time for each message in it, 1.1.3). |
| `ductus_queue_pending` | gauge | `interface`, `destination` | Messages waiting for a destination. |
| `ductus_queue_quarantined` | gauge | `interface`, `destination` | Messages quarantined by a destination (needing a person). |
| `ductus_queue_oldest_seconds` | gauge | `interface`, `destination` | How long the oldest message waiting for a destination has waited. |
| `ductus_destination_state` | gauge | `interface`, `destination` | 0 ok, 1 behind (past its `behind` limit), 2 error (quarantined messages), 3 stalled, 4 paused, 5 fallback (its receiver is down: messages go to its `fallback:`). The numbers aren't an order: fallback is the mildest problem. |
| `ductus_interface_state` | gauge | `interface` | 0 ok, 1 silent (nothing within `active_within`), 2 missed (nothing by `active_by`), 3 stopped, 4 keyless (keys read empty: `empty_keys`), 5 hotspot (one lane carries most messages: `hotspot`). The numbers aren't an order: hotspot is the mildest problem, then keyless. |
| `ductus_busiest_lane_share` | gauge | `interface` | The share (0 to 1) of an interface's latest messages with an ordering key (`monitor.hotspot.last`) that its busiest lane carried; only interfaces with at least 2 lanes, once a message arrived. 1 / lanes is even. |
| `ductus_destination_paused` | gauge | `interface`, `destination` | 1 while a destination is paused on purpose (`ductus pause`). |
| `ductus_held_messages` | gauge | `interface`, `status` | Unfinished messages past their retention, in the held area (as of the hourly retention run). |
| `ductus_held_bytes` | gauge |  | Disk used by the held area (as of the hourly retention run). |
| `ductus_database_health_score` | gauge |  | The database's health (1.3.2): 100, less 15 for each warning the engine's hourly look at its own tables found (the Database page lists them). |
| `ductus_database_maintenance_waiting` | gauge |  | Maintenance tasks found needed and not done yet (`database_maintenance`); one waiting a day opens the `database` alert. |
| `ductus_archive_messages` | gauge | `interface` | Messages in the archive (1.3.1), per interface that archives (`archive: true`). Only where the archive's task runs. |
| `ductus_archive_bytes` | gauge | `interface`, `as` | What the archived messages took as received (`as="received"`) and take compressed in the archive (`as="stored"`; the index rows add about 200 bytes a message). |
| `ductus_archive_behind_seconds` | gauge | `interface` | How far behind the archive is: everything received before now minus this is archived. About 300 (5 minutes) when it keeps up, up to an hour on a quiet interface; more means it's catching up, or no engine runs it. Partitions wait for it, so nothing is lost, but the hot store grows meanwhile. |
| `ductus_http_request_seconds` | histogram | `interface` | Respond-mode HTTP requests: time in the engine. |
| `ductus_http_request_errors_total` | counter | `interface` | Respond-mode HTTP requests that failed. |
| `ductus_http_calls_total` | counter | `interface`, `caller`, `answer` | Requests to HTTP sources with `auth`, `limit` or `schema`, by caller (its name in `auth`; empty when unknown) and answer: `accepted`, `unauthorized` (401), `limited` (429), `invalid` (400: the schema) or `unavailable` (503: the identity provider's keys couldn't be read). |
| `ductus_resource_call_seconds` | histogram | `kind`, `resource` | Calls from interface code to a database or API. |
| `ductus_resource_call_errors_total` | counter | `kind`, `resource` | Calls that failed (network, SQL, timeout). |
| `ductus_lookup_cache_hits_total` | counter | `kind`, `resource` | Lookups answered from the engine's shared cache (`cache` in the code) instead of a call. |
| `ductus_lookup_cache_stale_total` | counter | `kind`, `resource` | Lookups answered with a kept answer past its time, because the source couldn't be reached (`stale` in the code). |
| `ductus_lookup_cache_bytes` | gauge |  | Memory the shared lookup cache holds now, about (at most `lookups.cache_mb`). |
| `ductus_heap_used_bytes` | gauge | `thread`, `interface` | Bytes the isolate's JavaScript objects take after its last garbage collection (live, and garbage the last minor collection didn't reach). One series per worker thread (`thread`); `interface` only on a dedicated interface's own thread: a shared pool thread's isolate holds all its interfaces together. |
| `ductus_heap_limit_bytes` | gauge | `thread`, `interface` | The isolate's heap limit (`isolates.heap_mb`; raised by a quarter each time code that reached it is stopped). |
| `ductus_heap_old_live_bytes` | gauge | `thread`, `interface` | The old generation right after the last full collection: what the code keeps. Rising across hours of steady traffic means code keeps something per message. 0 before the first full collection. |
| `ductus_heap_allocated_bytes_total` | counter | `thread`, `interface` | Bytes the isolate has allocated, as of its last collection (its rate over messages' is bytes allocated per message). |
| `ductus_gc_collections_total` | counter | `thread`, `interface`, `kind` | Garbage collections, by kind: `minor` (the young generation: frequent, short), `major` (everything: rarer, longer). |
| `ductus_gc_pause_seconds_total` | counter | `thread`, `interface`, `kind` | Time the isolate's code was paused by garbage collection, by kind (incremental marking between pauses not included). |
| `ductus_otlp_push_failures_total` | counter |  | Pushes to the OTLP collector that failed or that it refused in part (each counts once). Only with `telemetry.otlp` in ductus.yaml. A failed push isn't sent again: the next carries the totals. |
| `ductus_trace_spans_total` | counter | `outcome` | Spans of traced messages, by outcome: `sent` to the OTLP collector, or `lost` (it didn't take them, or more came than it took). Only with `telemetry.otlp.traces` in ductus.yaml. |
