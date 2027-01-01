# Monitoring and metrics

The engine judges its own health: every interface and destination has a state, worked out from
what it expects ([`monitor`](../configure/keeping-and-watching.md#whats-expected-monitor)) and what
it sees. The console, `ductus status`, the API and Prometheus all show the same states, and
[alerts](alerts.md) are made from them. This page is what each state means, how to look deeper,
and what to graph.

## Health: what each state means

| State | Of | Means | What to do |
|---|---|---|---|
| **ok** | both | nothing to report | |
| **behind** | destination | past its `monitor.behind` (a count of waiting messages, the oldest one's age, or both), but still sending | the receiver is slower than the feed, or a rate limit: usually wait; call the vendor if it doesn't catch up |
| **error** | destination | it has quarantined messages | look at them: [resend, correct or dismiss](resend.md) |
| **fallback** | destination | its receiver is down and its messages go to its [`fallback:`](../configure/destinations.md#when-the-receiver-is-down-fallback-and-hold_after) instead ("on its fallback since 14:02 (last error: …), 312 sent there") | nothing waits, but the receiver isn't getting them: look at the receiver, and at what it missed once it's back |
| **stalled** | destination | messages waiting over a minute and nothing finished for a minute; or held by the engine (its `hold_after`) | the urgent one: the receiver is down, or one message keeps failing. [Hotspots](#where-a-backlog-sits-hotspots) says which. Held by the engine: resume it once the receiver is back |
| **paused** | destination | paused on purpose, with who and why | resume it when the receiver is back |
| **silent** | interface | nothing received within `monitor.active_within` | the sender, or the network between |
| **missed** | interface | nothing received by `monitor.active_by` | the nightly file or batch didn't come |
| **stopped** | interface | its code ran away or ran out of memory three times in a row: it receives, but sends nothing until the engine restarts | the quarantined messages and the log name the message; fix the code |
| **keyless** | interface | its `ordering.key` or `dedupe.keys` read empty in most of its latest messages (`monitor.empty_keys`) | the key path doesn't match the sender's messages: open one and fix the path |
| **hotspot** | interface | one lane carried most of its latest messages (`monitor.hotspot`: 50% of the last 1,000 with a key, and at least twice an even share) | [traffic](#where-messages-arrive-traffic) names the key; see below |

A destination shows the worst state that applies, worded with the numbers ("behind 1,240
(oldest 12 min), catching up ~6 min"), and once a few weeks of history are in, why: a burst of
arrivals, or a receiver slower than usual for this hour of the week
([nuance](../nuances/monitoring.md#burst-and-slow-receiver-need-a-few-weeks-of-history-level-3)).
**Nothing is expected until you say so**: without `monitor:`, a quiet interface is *ok*, and a
destination is *behind* only past a limit you set ([nuance](../nuances/monitoring.md#nothing-is-expected-until-you-say-so-level-2)).

**Set `behind` with both a count and an age** on every feed someone would phone about: a count
alone misses an overnight stall when little arrives, an age alone misses a daytime pile-up that
still moves. Set `active_within` on steady feeds and `active_by` on scheduled ones.

## Where a backlog sits: hotspots

A count says *that* a queue is stuck; hotspots says *which* message or patient. Messages with an
ordering key wait in lanes (the key's hash), each read by one worker, so a backlog always sits
behind one message per worker.

```text
$ ductus hotspots adt-in --lanes 3
adt-in → lab: 30 waiting in 8 of 8 lanes; blocked by message 381 (key 102001, lane 1, 7 attempts, waiting 1 min): Connection refused (os error 111); all 29 behind it wait (one worker: order)
  lane   worker    waiting  first msg    key                     age attempts  last error
  1      0               6  381          102001                1 min        7  Connection refused (os error 111)
  6      0               6  388          102008                1 min        0
  0      0               3  382          102002                1 min        0
  (5 more lanes waiting: --lanes N lists more)
```

How to read the first line ([nuance](../nuances/monitoring.md#finding-the-message-or-patient-that-holds-a-queue-up-level-3)):

- **"blocked by message M" while others were sent since it arrived**: the receiver is up and
  takes other messages; this one is the trouble (its content, or the receiver's data for that
  patient). Look at the message and its last error; set `retry.max_attempts` on that destination
  if such messages should be quarantined instead of holding their lane.
- **"every worker is retrying its first message"**, or blocked with a connection error as above:
  the receiver, or something the code calls, is down. Nobody's message is to blame; call the
  vendor, and `ductus pause` stops the retries meanwhile.
- **"lane L has 73% of the backlog"** or one worker with most of it: one patient (or a few)
  arriving faster than one worker sends. Order keeps a key on one worker, so more workers don't
  help that key. A hot key that clears by itself is a burst; one that's hot every day is a feed
  to discuss with the sender.
- **"`ordering` changed: the N waiting in old lanes go first"**: the interface's lanes changed
  while messages waited. New lanes that may hold the same patients as old ones wait for them
  (the lane list says which: "waits for old lanes 8, 40", old lanes shown as "old 40"); it ends
  by itself as the old lanes empty. If it doesn't, the head of an old lane is blocked: look at that
  message ([nuance](../nuances/ordering.md#after-a-change-of-ordering-new-messages-of-a-key-wait-for-its-older-ones-level-4)).
- **"waiting that this engine doesn't read (stored under another `ordering`)"**: an older version
  or a handover that failed stored them; the next start or handover takes them in
  ([nuance](../nuances/ordering.md#a-handover-that-fails-after-storing-messages-in-new-lanes-leaves-them-for-the-next-start-level-5)).

After a receiver comes back, the first message is tried at its next retry: the wait between tries
doubles up to `retry.max_backoff` (60 s by default), so a destination can show *stalled* for up
to a minute after the receiver is back, then drains in order
([nuance](../nuances/monitoring.md#a-receiver-thats-back-can-stay-stalled-for-up-to-a-minute-level-2)).

## Where messages arrive: traffic

Hotspots say where messages *wait*; **traffic** says where they *arrive*, which is what decides
it. Each lane is sent by one worker per destination, one message at a time, so a lane that gets
most of an interface's messages is sent no faster than one worker sends, however many lanes,
workers or cluster members the interface has. The usual cause is one key sending far more than
the rest: a batch of results for one patient, a test patient, or a key path that reads the same
for every message (a facility code where the MRN was meant).

An interface with an `ordering.key` and at least 2 lanes watches this itself: when one lane
carried half of its latest 1,000 messages with a key (and at least twice an even share), its
state is **hotspot** (`monitor.hotspot`,
[nuance](../nuances/monitoring.md#one-lane-carrying-most-of-an-interfaces-messages-makes-it-a-hotspot-level-3)).
Its traffic names the key: the console's Hotspots page opened for the interface (the **Traffic**
link beside its lanes), `ductus hotspots <interface> --traffic`, or
`GET /api/v1/interfaces/{name}/traffic`. Here one patient sent 70% of an ADT feed (the hotspots
demo):

```text
$ ductus hotspots adt --traffic
adt: 400 messages in 1s (370 a second) over 20 of 64 lanes; the busiest, lane 36, carried 72% (an even share is 1%); one key carried 72%
  lane           worker   messages  share
  lane 36        0             290    72%
  lane 20        0              10     2%
  lane 12        0               9     2%
  lane 7         3               8     2%
  lane 10        2               8     2%
  lane 23        3               8     2%
  lane 34        2               8     2%
  lane 46        2               8     2%
  lane 24        0               7     2%
  lane 45        1               7     2%
  (10 more lanes got messages: --lanes N lists more)
  worker          messages  share
  0                    318    80%
  3                     32     8%
  2                     30     8%
  1                     20     5%
  key                      lane            messages  share
  100000                   lane 36              290    72%
  100013                   lane 20               10     2%
  100008                   lane 12                9     2%
  100001                   lane 23                8     2%
  100002                   lane 10                8     2%
  100012                   lane 7                 8     2%
  100015                   lane 46                8     2%
  100019                   lane 34                8     2%
  100004                   lane 24                7     2%
  100010                   lane 45                7     2%
```

- **Lanes**: messages per lane, most first, as configured ("lane 36"; "old lane 40" for an
  earlier `ordering`'s) with the worker that sends each. An even spread over 64 lanes is about
  2% each.
- **Workers**: the lanes' messages per worker number (each destination has a worker of each
  number). Here worker 0 sends 80% of the messages while the others wait for work.
- **Keys**: the busiest keys and the lane each goes to. Keys are usually patient identifiers: a
  token or account without the `payloads` permission sees the counts with the keys left out.
- **In a cluster**: who reads each lane, and messages per member by the lanes it reads. Traffic is
  read from the database (the interface's latest messages, whichever member stored them); the
  *hotspot* state counts what each engine received itself.

**What to do**: a burst for one patient clears by itself (raise `monitor.hotspot.last` if such
bursts aren't worth a word). A key that's the same for every message is a key path to fix:
`ordering.key` should name what must stay in order, usually the patient
([nuance](../nuances/ordering.md#one-busy-key-is-sent-no-faster-than-one-worker-sends-level-3)). A
key that's busy every day (a test patient in production) is a conversation with the sender. More
lanes, workers or members don't help one key. `last` (`--last`, up to 10,000) counts more of the
latest messages to smooth out a burst, or fewer to see what's happening now. Each read costs one
index scan of that many messages, only when asked (the console's page reads 1,000 every 15 s
while it's open): nothing is counted in the background but the lanes `monitor.hotspot` watches
as messages arrive (one number each, 4 KB an interface). Measured on the ten-day soak's database
(1,001 interfaces, ~11 GB of messages a day):

| Read | Spanned | Took |
|---|---|---|
| the busiest feed's latest 10,000 | 4 minutes | 17 ms (41 ms the first time) |
| a quiet feed's latest 1,000 | about 11 hours | 3 ms |
| the same feed's latest 10,000 | 3 days | 5.6 s: older partitions, read from disk |

So keep `--last` at its default unless a burst needs smoothing; asking a quiet feed for 10,000
reads days of partitions that aren't in memory, seconds of disk on a busy database.

## Where the time goes: the flow view

An interface's **Flow** tab in the console puts what it received beside what each destination
did, and splits a message's time into its stages, since the engine started:

| Stage | From → to | Grows when |
|---|---|---|
| **Receive** | the message read → stored and acknowledged (keys, dedupe, the insert) | the database is slow or busy (a batch's time counts for each message in it) |
| **Wait** | stored → this destination's worker picks it up, first try | a backlog, a pause, a key held up behind its own earlier message |
| **Code** | the destination's function, its lookups included | the code, or a database or API it calls (timed per resource below the table) |
| **Send** | handed to the receiver → it answered | the receiver |

**Receipt → sent** is the whole way, retries and their waits included. Pick **p50** for the
usual message, **p95** or **p99** for the slow ones. Respond-mode interfaces show `requests`
instead of a receive and have no queue.

- **The stages don't add up to Receipt → sent**: each one's p95 is its own, of different
  messages ([nuance](../nuances/monitoring.md#the-flow-views-stages-dont-add-up-to-a-messages-time-level-3)).
- **Which part of the code is slow**: lookups are timed per resource (every interface's calls
  to it); parse versus your own code is `ductus bench interface`, which stamps both
  ([measuring](bench.md)).
- The same numbers: `since_start` of `GET /api/v1/interfaces/{name}` (`receive`, and per
  destination `wait`, `transform`, `send`, `latency`, each with `p50_ms`, `p95_ms`, `p99_ms`),
  and `ductus_receive_seconds`, `ductus_wait_seconds` in [Prometheus](#prometheus).

## Memory: what interface code keeps

Interface code runs in V8, which frees what the code drops by itself. What the code *keeps*
(a module-level `Map` that gains an entry per message, results kept "for next time") stays until
the engine restarts, and when it reaches [`isolates.heap_mb`](../reference/config/ductus.md#isolates)
(512 MB by default) the interface running at that moment is stopped. The engine watches for it so
you hear about it days before:

- **Where to see it**: the interface's page in the web UI, under **Memory**: each thread its code
  runs on, with the heap, the limit and what it keeps ("pool-2: 14.2 MB of 512.0 MB, keeps
  3.1 MB"). *Keeps* is the heap right after the last full collection, the one number that means
  "held on to" ([nuance](../nuances/transforms.md#short-lived-objects-are-cheap-what-you-keep-is-what-costs-level-4)).
- **When it says so**: once *keeps* has risen at each of a thread's last three full collections,
  over at least 3 hours of steady traffic, by at least 1 MB and 10%, the page adds ", rising" to
  the thread and a warning under it; `ductus status` prints the same sentence under the
  interface, and the log says it once per thread:

  ```text
  adt-in               ok
    ! memory           the heap kept after each full collection rose from 5.7 MB to 22.3 MB over 5 hours of steady traffic: this code may keep something per message; look for a module-level array or Map that gains an entry per message
    → lab              ok: 0 waiting
  ```

  It goes away at a full collection that doesn't rise, a deploy to that thread or a restart.
- **What to do**: find what the code keeps per message and bound it (a cache with a size limit,
  or none). Measured: a `Map` entry per message is about 90 bytes, so at 10 messages a second the
  default limit fills in about a week; the warning comes after 3 hours.
- **On a pool thread** the numbers are the whole thread's, every interface on it together, and the
  warning says the cause may be another interface's code
  ([nuance](../nuances/monitoring.md#a-pool-threads-heap-is-every-interface-on-it-level-4)). Give a
  suspect `isolation: dedicated` for a day to see its own.
- **The numbers are as of each isolate's last garbage collection**, not of the moment you look: an
  idle thread's stand still, and *keeps* moves in steps, often hours apart
  ([nuance](../nuances/monitoring.md#heap-numbers-are-as-of-the-last-collection-level-3)).

The same numbers are in `GET /api/v1/interfaces/{name}` (`isolates`, `memory`), `GET /api/v1/engine`
(`isolates`) and Prometheus (`ductus_heap_*`, `ductus_gc_*`, below).

## Prometheus

`GET /api/v1/metrics` is in Prometheus's format, for Prometheus, Grafana Agent, Datadog or
anything that scrapes. It needs a token, a viewer one:

```yaml
# prometheus.yml, in part
scrape_configs:
  - job_name: ductus
    metrics_path: /api/v1/metrics
    scheme: https                      # with api.tls; http on the engine's own server
    authorization: { credentials_file: /etc/prometheus/ductus-token }
    static_configs:
      - targets: ["ductus1.hospital.org:7700"]
```

(`ductus token create prometheus --role viewer` makes the token. List Prometheus's address in
`api.allow`.) What one destination's lines look like, from a real engine:

```text
ductus_messages_received_total{interface="adt-in"} 411
ductus_deliveries_total{interface="adt-in",destination="lab",outcome="sent"} 380
ductus_deliveries_total{interface="adt-in",destination="lab",outcome="quarantined"} 0
ductus_delivery_retries_total{interface="adt-in",destination="lab"} 7
ductus_delivery_latency_seconds_bucket{interface="adt-in",destination="lab",le="0.01"} 165
…
```

Every metric, with its labels: [Prometheus metrics](../reference/metrics.md).

### What to graph

| Question | Query |
|---|---|
| Messages in, per second | `rate(ductus_messages_received_total[5m])` |
| Sent, filtered, quarantined, per second | `rate(ductus_deliveries_total[5m])` by `outcome` |
| How long from receipt to sent (95% faster than) | `histogram_quantile(0.95, rate(ductus_delivery_latency_seconds_bucket[5m]))` |
| How long a message waits for its destination's worker (a backlog, a pause) | `histogram_quantile(0.95, rate(ductus_wait_seconds_bucket[5m]))` |
| How long receiving takes, until the ACK | `histogram_quantile(0.95, rate(ductus_receive_seconds_bucket[5m]))` |
| The receiver's time per send | `histogram_quantile(0.95, rate(ductus_send_seconds_bucket[5m]))` |
| Your code's time per message | `histogram_quantile(0.95, rate(ductus_transform_seconds_bucket[5m]))` |
| What's waiting, and for how long | `ductus_queue_pending`, `ductus_queue_oldest_seconds` |
| Retries (a receiver flapping) | `rate(ductus_delivery_retries_total[5m])` |
| Database and API calls from code | `ductus_resource_call_seconds`, `ductus_resource_call_errors_total` |
| Lookups spared by the cache; old answers in use | `ductus_lookup_cache_hits_total`, `rate(ductus_lookup_cache_stale_total[5m]) > 0` |
| What code keeps, per thread (rising over days: a leak) | `ductus_heap_old_live_bytes` |
| How close a thread is to its limit | `ductus_heap_used_bytes / ductus_heap_limit_bytes` |
| Time code waits on garbage collection, per second | `rate(ductus_gc_pause_seconds_total[5m])` by `kind` |

- **Counters start at zero when the engine starts**; `rate()` and `increase()` handle it. Graph
  rates, not totals ([nuance](../nuances/monitoring.md#counts-and-timings-start-at-zero-when-the-engine-starts-level-3)).
  Queue sizes come from the database at each scrape and are always current.
- **Timings are histogram buckets**: a p95 is good to about a bucket's width
  ([nuance](../nuances/monitoring.md#timings-are-estimates-to-a-bucket-averages-are-exact-level-4)).
- **About 90 series per destination**: on a hosted service that bills per series, drop what you
  don't graph with `metric_relabel_configs` ([nuance](../nuances/monitoring.md#prometheus-series-grow-with-destinations-level-4)).

### Alerting from Prometheus

The engine alerts by itself ([alerts](alerts.md)), and that's the simpler place. If your
operations team alerts from Prometheus instead (one pager for everything), use the states the
engine has already judged rather than re-deriving them:

```yaml
# ductus-rules.yml, in part (a Prometheus rule file)
groups:
  - name: ductus
    rules:
      - alert: DuctusDestinationStalled
        expr: ductus_destination_state == 3
        for: 2m
      - alert: DuctusDown
        expr: up{job="ductus"} == 0
        for: 2m
```

`ductus_destination_state` is 0 ok, 1 behind, 2 error, 3 stalled, 4 paused, 5 fallback (the
mildest; `ductus_fallback_sent_total` counts what each destination with a fallback sent there;
`ductus_link_standby` is 1 while a link sends to one of its [`standby`](../configure/link.md#a-standby-receiver-standby)
receivers, and `ductus_link_switches_total` counts its moves);
`ductus_link_unproven_total` counts an interface's linked messages that weren't signed or whose
signatures didn't check out ([`signed`](../configure/link.md#prove-it-sign-and-signed)): anything above 0 is
worth an alert;
`ductus_interface_state` is 0 ok, 1 silent, 2 missed, 3 stopped, 4 keyless, 5 hotspot (the numbers
aren't an order: hotspot is the mildest, then keyless; `ductus_empty_keys_total` counts the empty
keys, and `ductus_busiest_lane_share` is the busiest lane's share of the latest messages, 1 / lanes
when even). **Watch the engine itself
too**: an engine that's down reports nothing, so `up == 0` (or the engine's
[heartbeat](alerts.md#an-engine-thats-down-tells-nobody-the-heartbeat)) is the alert that covers
it. And `ductus_alert_send_failures_total` going up means the engine's own alerts aren't
getting through.

## OpenTelemetry (OTLP)

Where your observability tool takes pushes rather than scraping (a cloud service that can't reach
the server, a site whose monitoring is OpenTelemetry), the engine pushes the same metrics with
OTLP, OpenTelemetry's protocol, over HTTP. Datadog, Dynatrace, Splunk, New Relic, Honeycomb,
Grafana Cloud and the OpenTelemetry Collector all take it. Set it in ductus.yaml
([`telemetry`](../reference/config/ductus.md#telemetry)):

```yaml
# ductus.yaml
telemetry:
  otlp:
    endpoint: https://otel-collector.hospital.org:4318   # metrics go to its /v1/metrics
    interval: 60s                                        # the default
    headers: { authorization: "Bearer ${secret:OTLP_TOKEN}" }
```

- **The same metrics as `/metrics`**: the same names, with the labels as attributes, so a
  dashboard or alert reads alike from either. Counters are cumulative sums from the engine's
  start, gauges are gauges, histograms have the same buckets. The engine is the resource:
  `service.name` `ductus`, `service.version`, `service.instance.id` (this run), `host.name` and
  `deployment.environment.name` (the environment it runs).
- **`endpoint`** is the base address your tool's docs give; `/v1/metrics` is added unless it's
  already there. A local OpenTelemetry Collector listens on `http://localhost:4318`. For a
  collector with a private CA's certificate add `ca:` (a `certificates:` entry), and
  `certificate:` for one that admits senders by certificate.
- **`headers`** is how most services take their key (`dd-api-key` for Datadog, `authorization`
  for most others); keep it in a secret. `telemetry:` and `alerts:` are the only parts of
  ductus.yaml read per environment.
- **A push that fails isn't sent again**: the next one carries the totals, so a collector that
  was down for ten minutes loses ten minutes of points, not counts. The engine warns at the
  first failure and hourly while it lasts, says when pushes work again, and counts failures in
  `ductus_otlp_push_failures_total` (on `/metrics`, where something else can see it)
  ([nuance](../nuances/monitoring.md#a-failed-otlp-push-isnt-sent-again-level-3)).
- **What it costs**: one task, only while `otlp` is set (none and no timer without it). Each
  push reads the queue sizes with one query, as a scrape does, then encodes and gzips every
  series. Measured with 1,001 interfaces (100 of them dedicated: 404 isolates), a push took
  28 ms (the median of 20; 66 ms at most) and sent 20,255 data points in 114 KB gzipped
  (2.3 MB before): at the default 60 s, under a thousandth of one core and about 2 KB/s of
  upload. A scrape of the same engine took 45 ms and was 6.2 MB of text.

`ductus validate` checks the section with the environment's secrets
(`telemetry: OTLP to https://otel-collector.hospital.org:4318 every 60s`).

### Traces: where one message's time went

Metrics say a destination is slow; a trace shows one message's journey, step by step, in the tool
you already use for traces (Jaeger, Tempo, Datadog, Honeycomb). Off by default; turn it on beside
the metrics:

```yaml
# ductus.yaml
telemetry:
  otlp:
    endpoint: https://otel-collector.hospital.org:4318   # traces go to its /v1/traces
    traces: { sample: 0.01 }                             # one message in a hundred, the default
```

A traced message looks like this:

```text
adt-in receive        ▏█                                   until it was stored (the sender's ACK)
adt-in → lab          ▏██████████████████████████          from receipt to done: the queue's wait is the part with nothing under it
  transform           ▏                  ██                each run of the destination's function
  send                ▏                    ██████          each try to send, failed ones too
```

- **`sample`** is the share of messages traced, over 0 and up to 1. Most tools bill by the span, and
  a message is three or four of them: 100,000 messages a day at `0.01` is about 4,000 spans a day.
  Use `1` in a test environment, or while looking for one problem on a small feed. The choice is made
  from the message's id, so a message is traced at every destination or at none.
- **Routes:** a message routed to another interface is a trace of its own, linked to the one it came
  from, and traced whenever that one is.
- **To find a message's trace**, search for the attribute `ductus.message.id`. Each delivery also has
  `ductus.interface`, `ductus.destination` and `ductus.outcome` (`sent`, `filtered`, `quarantined`).
- **No patient data**: no payload, ordering key or control id. An error is said as in the log,
  without what the message or the receiver wrote.
- **Respond-mode APIs** give one span a request. A caller that sends W3C's `traceparent` header gets
  its request in its own trace, and its sampled flag decides instead of `sample`.
- **What it costs:** a traced message never waits for the collector. Measured, recording takes 3
  billionths of a second for a message not traced and 1.6 millionths for one that is (processing one
  takes about 75 millionths). Off, there's no task and no timer.
- **Over a Ductus link** (1.1.7): a delivery the sender traced carries its trace to the receiving
  engine, which adds its receipt (`adt-in receive (link)`) under the sender's delivery, when traces
  are on there too ([nuance](../nuances/link.md#a-trace-crosses-the-link-only-when-the-sender-traced-it-level-3)).
- **What you won't see:** the database and API calls inside a transform (each resource's times are in
  the metrics), and the receiving engine's deliveries of a linked message: they're in its own trace,
  sampled by its own `sample`
  ([nuance](../nuances/monitoring.md#some-traces-have-missing-pieces-level-3)).

## In the API

- `GET /api/v1/interfaces`: the interfaces and their destinations with health, counts since the
  start, and timings (what the console's lists show), 100 at a time, worst first. `totals` counts
  over all of them (interfaces, stopped, needing attention, waiting, quarantined), whatever the
  page holds; `limit=0` returns only those. The engine searches and filters: `q` (every word in a
  name, description, owner, source or connector), `attention=true`, `quarantined=true`,
  `mine=true`, a documentation `field` and `value`. `sort=name` lists by name, which a script
  reading every page wants (worst first, an interface whose health changes between two pages can
  come twice or not at all: [the nuance](../nuances/monitoring.md#a-list-ordered-by-health-or-backlog-can-move-while-you-page-it-level-3)).
  Pass `next_before` back as `before` for the next page:

  ```console
  $ curl -s -H "Authorization: Bearer $DUCTUS_API_TOKEN" "$DUCTUS_API_URL/api/v1/interfaces?limit=0"
  {"interfaces":[],"next_before":null,"matched":1001,"totals":{"interfaces":1001,"stopped":0,"attention":0,"waiting":1000,"oldest_waiting_seconds":9,"quarantined":0,"mine":null}}
  ```

  That engine ran 1,001 interfaces with ten destinations paused, 100 messages waiting behind
  each: `waiting` counts them, `attention` doesn't (it counts warnings and worse, and a pause is
  someone's choice; the Overview still lists paused destinations under "Needs attention"). The
  count costs about as much as a page (10 ms there), since health is worked out for every
  interface either way. `ductus status` reads every page by name.
- `GET /api/v1/engine`: the engine itself: version, start, database, other engines on the
  database, and each database's and API's call times (`resources`), to see which lookup is slow.
- `GET /api/v1/events`: the same changes as they happen (what keeps the console live), as
  Server-Sent Events. The first `update` has every interface (`"complete": true`); each one after
  it has only the interfaces whose counts or health changed since the one before, and `removed`
  names those a deploy took away. A script keeping its own picture applies each update to it by
  name; one that only wants a cue to read `GET /interfaces` again can ignore the contents. A
  reconnect starts over with a complete update
  ([the nuance](../nuances/monitoring.md#live-updates-after-the-first-carry-only-what-changed-level-3)).

[REST API reference](../reference/api/index.md).
