# Engine

The engine, its interfaces and live updates.

## `GET /api/v1/engine`

The engine: version, environment, uptime, drain state.

**Who may call it:** anyone signed in (a person or a token).

**Answers**

- `200` (application/json): [`EngineInfo`](#engineinfo)

## `POST /api/v1/engine/reload`

Apply the project folder as it is now (folder mode): only the interfaces whose files or filled-in settings changed take the change (between two messages, or restarting alone; added ones start, removed ones stop), the others never pause. What only a start reads (ductus.yaml, resources.yaml, docs-schema.yaml, the environment's secrets file; a new binary) goes by the handover, unless `in_place_only`. Recorded as a deployment (`how` = `reload`). In release mode it's a handover to the release that runs. `ductus dev` applies in place only: what needs the handover, and a change to an interface under its debugger (`--inspect`), is refused (409), and it says to restart it. 200: it runs the folder (`applied`: `in_place`, `nothing`, `handover`). 409: refused, nothing changed (the folder doesn't load, a start would refuse it, `in_place_only` and it needs the handover, another reload or handover under way). 500: a handover that failed (this engine goes on as it was). Needs the `deploy` permission.

**Who may call it:** an operator or admin with the `deploy` permission (admins have it).

**Body** (application/json): [`ReloadRequest`](#reloadrequest)

**Answers**

- `200` It runs the folder as it is now: `applied` says how (application/json): [`ReloadReport`](#reloadreport)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `409` Refused, nothing changed: `outcome` says why (application/json): [`ReloadReport`](#reloadreport)
- `500` The handover failed: this engine goes on as it was (application/json): [`ReloadReport`](#reloadreport)

## `GET /api/v1/events`

Live updates (Server-Sent Events): an `update` event with every interface's queues, health and the drain state, sent at once (`complete`), then whenever a count or a health state changes or a delivery finishes (checked every 2 s) with only the interfaces that changed since the previous update. A client that reconnects gets everything again in its first update. The stream ends when the engine stops (a browser reconnects, to the engine that took over).

**Who may call it:** anyone signed in (a person or a token).

**Answers**

- `200` `text/event-stream` of `update` events (text/event-stream): [`LiveUpdate`](#liveupdate)

## `GET /api/v1/health`

Is the engine up? Needs no token (for load balancers and monitoring).

**Who may call it:** anyone, without signing in.

**Answers**

- `200` (application/json): [`Health`](#health)

## `GET /api/v1/hotspots`

Where each destination's backlog sits: the lanes messages wait in (the ordering key's hash), the first message of each, and which worker a failing message holds up. Only destinations with messages waiting are listed, most waiting first, a page at a time (each one listed reads its lanes from the database; those not on the page aren't read). `q` searches the interface and destination names.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `interface` | query | text | Only this interface's destinations. |
| `lanes` | query | number | Lanes to list per destination, most waiting first (default 10, at most 1000). Lanes whose first message is failing, and lanes no worker reads, are always listed. While `ordering` changes, old lanes count among them. |
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |

**Answers**

- `200` (application/json): [`HotspotPage`](#hotspotpage)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/interfaces`

The engine's interfaces with their state and each destination's queue, a page at a time: worst first (or by name), searched and filtered here, with counts over all of them.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this (ignoring case) in their name, description, owner, source or a destination's connector: `adt 6661`. |
| `mine` | query | true or false | Only those the caller owns, or owns a destination of (`GET /owners`' `you`; a token owns none). |
| `attention` | query | true or false | Only those needing attention: their worst state is `keyless`, `behind`, `silent` or worse. |
| `quarantined` | query | true or false | Only those with quarantined messages. |
| `field` | query | text | With `value`: only those whose documentation field of this key (`docs-schema.yaml`, one that applies to interfaces) has `value`. |
| `value` | query | text | The value `field` must have, exactly; `__no_value__` for none. |
| `sort` | query | text | `worst` (the default: worst state first, then by name) or `name`. Paging a list sorted worst first can show an interface twice or skip it once if its health changes meanwhile; `name` can't. |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only `matched` and `totals`. |

**Answers**

- `200` (application/json): [`InterfacePage`](#interfacepage)
- `400` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/interfaces/{name}`

One interface: its state, queues and what it connects.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |

**Answers**

- `200` (application/json): [`InterfaceDetail`](#interfacedetail)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/interfaces/{name}/console`

Give one interface a `console` level of its own for a while: which of its code's `console` lines reach the engine's log, whatever the environment's `console:` says. It ends by itself, and with the engine's process (a restart, a handover). At `debug` its errors are logged in full too, so the log can hold patient data: needs the `payloads` permission. Asking again replaces it. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |

**Body** (application/json): [`ConsoleRequest`](#consolerequest)

**Answers**

- `200` (application/json): [`ConsoleStatus`](#consolestatus)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `DELETE /api/v1/interfaces/{name}/console`

End an interface's own `console` level now: the environment's applies again. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |

**Answers**

- `200` (application/json): [`ConsoleStatus`](#consolestatus)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/interfaces/{name}/destinations/{destination}/keys`

A destination's paused keys, with how many messages each holds. The keys and reasons are for callers with the `payloads` permission.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |
| `destination` (required) | path | text | Destination name. |

**Answers**

- `200` (application/json): [`KeyPauses`](#keypauses)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/interfaces/{name}/destinations/{destination}/keys/pause`

Pause one ordering key for a destination: its messages are held (or quarantined, with `quarantine`) while every other key's go on. Held messages wait in order and are sent first when the key is resumed. Survives restarts. Operator, with the `payloads` permission (a key is usually a patient identifier).

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |
| `destination` (required) | path | text | Destination name (its name under `destinations:`). |

**Body** (application/json): [`KeyPauseRequest`](#keypauserequest)

**Answers**

- `200` (application/json): [`KeyPauseStatus`](#keypausestatus)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `DELETE /api/v1/interfaces/{name}/destinations/{destination}/keys/pause`

Resume a paused key: the messages it held are sent first, in order, then the key's new ones. Operator, with the `payloads` permission.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |
| `destination` (required) | path | text | Destination name. |
| `key` (required) | query | text | The ordering key's value. |

**Answers**

- `200` (application/json): [`KeyPauseStatus`](#keypausestatus)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/interfaces/{name}/destinations/{destination}/pause`

Pause a destination at once: nothing is sent or retried until it's resumed (a send under way finishes). Messages keep queueing. No reason needed; send one now or later (pausing again with a reason adds it). Survives restarts. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |
| `destination` (required) | path | text | Destination name (its name under `destinations:`). |

**Body** (application/json): [`PauseRequest`](#pauserequest)

**Answers**

- `200` (application/json): [`PauseStatus`](#pausestatus)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `DELETE /api/v1/interfaces/{name}/destinations/{destination}/pause`

Resume a paused destination: it sends its backlog in order. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |
| `destination` (required) | path | text | Destination name. |

**Answers**

- `200` (application/json): [`PauseStatus`](#pausestatus)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/interfaces/{name}/history`

One timeline of who changed what and why for an interface, newest first: the git commits that changed its files (its interface.yaml, its code and the shared files it imports), the deployments that changed its code, the audit log's entries naming it and its documentation's changes. Each entry says which parts it touches (`touches`); `source=true` or `destination=NAME` returns only one part's.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |
| `before` | query | text | Entries older than this one (the previous page's `next_before`). |
| `limit` | query | number | Page size, at most 200 (default 50). |
| `all` | query | true or false | Every start that ran it, not only those that changed it; with the `audit` permission, also payload reads and refused attempts from the audit log. |
| `source` | query | true or false | Only what touches its source (`source:`, `format`, `ordering`, `dedupe`, `durability`, `about.from`, `monitor`'s times; an HTTP `respond` interface's code). Not with `destination`. |
| `destination` | query | text | Only what touches this destination (one of the page's `destinations`): its block in interface.yaml, the interface's settings it has none of its own for, the files its code loads, its pauses, resends and alerts, its documentation. |

**Answers**

- `200` (application/json): [`HistoryPage`](#historypage)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/interfaces/{name}/link/pause`

Pause a `source: link` interface's links: its sending engines hold their messages (each says so on its destination's page, without alerting) until `until`, or until it's resumed. Messages already on their way are stored. Its destinations, and every other interface, go on. Survives restarts. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name (a `source: link` interface). |

**Body** (application/json): [`LinkPauseRequest`](#linkpauserequest)

**Answers**

- `200` (application/json): [`LinkPauseStatus`](#linkpausestatus)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `DELETE /api/v1/interfaces/{name}/link/pause`

Resume a `source: link` interface's links: its sending engines send their backlog at once, in order. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name (a `source: link` interface). |

**Answers**

- `200` (application/json): [`LinkPauseStatus`](#linkpausestatus)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/interfaces/{name}/openapi`

The OpenAPI 3.1 document of an interface with an HTTP source, as it runs here (`ductus api doc` for one): its path, method and parameters, its body's media type and `schema:`, how callers authenticate, and the answers the engine gives. For the partners who call it.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |

**Answers**

- `200` An OpenAPI 3.1 document (application/json): object
- `404` (application/json): [`ErrorBody`](#errorbody)
- `409` The interface has no HTTP source (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/interfaces/{name}/traffic`

Where an interface's latest messages went: per lane, per worker, its busiest keys and, in a cluster, per member (by the lanes each reads). Each lane is sent by one worker per destination, one message at a time, so a lane that gets most of the messages is sent no faster than one worker sends: the usual cause is one key sending far more than the rest. Read from the database when asked (the interface's latest `last` messages, every member's intake); nothing is counted in the background but the lanes `monitor.hotspot` watches.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | The interface. |
| `last` | query | number | How many of the interface's latest messages to count (default 1000, at most 10000): more smooths out a burst, fewer shows what's happening now. A quiet feed's 10,000 can reach days back, into partitions read from disk: seconds instead of milliseconds. |
| `keys` | query | number | The busiest keys to list (default 10, at most 100). |

**Answers**

- `200` (application/json): [`TrafficInfo`](#trafficinfo)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/metrics`

Metrics in Prometheus's text format: messages received and delivered, retries, timings (receipt to sent, sends, transforms, respond-mode requests, database and API calls), queue sizes, stopped interfaces, drain state.

**Who may call it:** anyone signed in (a person or a token).

**Answers**

- `200` Prometheus text format (0.0.4) (text/plain): text

## `GET /api/v1/ready`

Should this engine get traffic? 200 once it has started and holds its interfaces, 503 with why while it starts, stops, drains, or has lost its database lock connection. Needs no token: for load balancers and Kubernetes' readiness probe (`/health` is the liveness probe: it answers whenever the process does).

**Who may call it:** anyone, without signing in.

**Answers**

- `200` (application/json): [`Ready`](#ready)
- `503` (application/json): [`Ready`](#ready)

## Shapes

The JSON bodies the operations above take and return.

### `AllowedName`

| Field | Type | |
|---|---|---|
| `addresses` | list of text | The addresses let in for it: the last lookup that found some (kept when a later one fails). |
| `checked_at` (optional) | time (RFC 3339) or null | When it was last looked up. |
| `error` (optional) | text or null | Why the last lookup failed, if it did. |
| `name` | text |  |

### `CodeInfo`

What an interface runs, and the deployment it came with.

| Field | Type | |
|---|---|---|
| `hash` | text | All 64 hex characters. |
| `since` | [`DeploymentRef`](#deploymentref) | The deployment this version came with (an earlier one when this start changed nothing). |
| `version` | text | The code version: a hash of its interface.yaml and every file its code loads, shown as its first 12 hex characters (the same for the same files on any machine). |

### `ConsoleInfo`

An interface's own `console` level for a while.

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `by` | text | Who asked for it. |
| `level` | text | `debug`, `info`, `warn` or `off`. |
| `reason` (optional) | text or null |  |
| `until` | time (RFC 3339) | When the environment's level applies again, by itself. |

### `ConsoleRequest`

| Field | Type | |
|---|---|---|
| `level` | text | `debug`, `info`, `warn` or `off`, as an environment's `console:`. |
| `minutes` (optional) | number or null | How long, in minutes: 1 to 1440 (a day), 15 when left out. |
| `reason` (optional) | text or null | Why (kept in the audit log). |

### `ConsoleStatus`

| Field | Type | |
|---|---|---|
| `console` (optional) | [`ConsoleInfo`](#consoleinfo) or null |  |
| `environment` | text | The environment's `console:`, which applies without a level of its own. |
| `interface` | text |  |

### `DeploymentInfo`

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `by` | text | The account that started it, the person who asked for the handover, deploy or reload, or `systemd (systemctl reload)`. |
| `changed` | number | Interfaces whose code version is new for them with this deployment. |
| `git_commit` (optional) | text or null | The project's git commit (HEAD); none without a git repository. |
| `how` | text | `start` (someone ran it), `service` (systemd or the Windows service started it), `handover`, `deploy` (a release applied in place: the engine kept running, only the changed interfaces took their new code) or `reload` (the project folder applied in place, the same way). |
| `id` | number | The deployment's id (`deployments.id`). |
| `reason` (optional) | text or null | Why (`ductus handover -m`); none when nobody said. |
| `release` (optional) | text or null | Release mode (`ductus run --releases`): the release it runs, in hex; none in folder mode. Its commit and files not committed are then the release's. |
| `uncommitted` (optional) | list of text or null | Files the interfaces run that aren't the commit's (changed since, or not in it); none without git. |

### `DeploymentRef`

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `by` | text |  |
| `deployment` | number |  |
| `git_commit` (optional) | text or null |  |
| `reason` (optional) | text or null |  |

### `DestinationCounts`

| Field | Type | |
|---|---|---|
| `filtered` | number |  |
| `latency` | [`Timing`](#timing) | From receipt to sent, waiting in the queue included. |
| `quarantined` | number |  |
| `retries` | number | Temporary failures (each retry counts). |
| `send` | [`Timing`](#timing) | Each successful send (the receiver's time). |
| `sent` | number |  |
| `transform` | [`Timing`](#timing) | The destination's function. |
| `wait` | [`Timing`](#timing) | From stored to its worker's first pick-up (the backlog, a pause, its key's order): first tries only. |

### `DestinationHealth`

| Field | Type | |
|---|---|---|
| `behind` (optional) | text or null | Which `behind` limit is past: `messages` or `age`. |
| `catch_up_seconds` (optional) | number or null | Seconds to catch up at the last few minutes' rates (only while catching up). |
| `causes` | list of text | Why a backlog grows: `burst` (more arriving than normal for this hour of the week), `slow_receiver` (each send slower than normal). |
| `last_error` (optional) | [`LastError`](#lasterror) or null |  |
| `last_sent_at` (optional) | time (RFC 3339) or null | When it last delivered (kept across restarts). |
| `normal` | [`Rates`](#rates) | Normal for this hour of the week, learned from the hours watched (none until then). |
| `oldest_waiting_seconds` (optional) | number or null | Seconds the oldest waiting message has waited. |
| `recent` (optional) | [`Rates`](#rates) or null |  |
| `state` | text | `ok`, `behind` (past its `behind` limit), `error` (has quarantined messages), `stalled` (messages wait, nothing finished for a minute) or `paused` (best to worst). |
| `summary` | text | In operations' words: "behind 1,240 (oldest 12 min), catching up ~6 min; burst: 400/min received (normal 80)". |

### `DestinationHotspots`

| Field | Type | |
|---|---|---|
| `destination` | text |  |
| `findings` | list of [`FindingInfo`](#findinginfo) |  |
| `interface` | text |  |
| `lanes` | list of [`LaneInfo`](#laneinfo) | The lanes with the most waiting, plus any blocked or unread one. |
| `lanes_total` | number | Lanes the interface has (`ordering.partitions`; 1 without an ordering key). While `ordering` changes, old lanes are listed too (`LaneInfo::old`). |
| `lanes_waiting` | number |  |
| `paused` | true or false |  |
| `summary` | text | In operations' words: "1,240 waiting in 3 of 64 lanes; worker 2 blocked by message ...". |
| `waiting` | number |  |
| `workers` | list of [`WorkerInfo`](#workerinfo) | Workers with something waiting. |
| `workers_total` | number | Workers each destination has (1 in the shared pool). |

### `DestinationStatus`

| Field | Type | |
|---|---|---|
| `connector` | text | Where it sends: `mllp lab.local:5000`, `http api billing /charges`, `file out`. |
| `fallback` (optional) | [`FallbackInfo`](#fallbackinfo) or null |  |
| `health` | [`DestinationHealth`](#destinationhealth) | Its state and why: behind, stalled, errors, and how it compares with normal. |
| `link` (optional) | [`LinkInfo`](#linkinfo) or null |  |
| `name` | text |  |
| `owner` (optional) | text or null | Set when it isn't the interface's owner. |
| `paused` (optional) | [`PauseInfo`](#pauseinfo) or null |  |
| `paused_keys` | number | How many of its ordering keys are paused (`GET .../keys` lists them): their messages are held, not counted in `pending`. |
| `pending` | number | Waiting to be delivered. |
| `quarantined` | number | Needing a person. |
| `since_start` | [`DestinationCounts`](#destinationcounts) | Counts and timings since the engine started. |

### `DrainStatus`

| Field | Type | |
|---|---|---|
| `paused` | list of text | Paused destinations (`interface/destination`): they keep their messages and don't hold the drain up. |
| `pending` | number | Deliveries still to go, over all interfaces. |
| `since` (optional) | time (RFC 3339) or null | When draining started, or when it finished. |
| `state` | text | `accepting`, `draining` or `drained`. |
| `stop_when_drained` | true or false | The engine exits once drained. |
| `waiting_for` | list of text | Interfaces still holding pending deliveries (a destination that's down, or a stopped interface, keeps a drain from finishing). |

### `EngineInfo`

| Field | Type | |
|---|---|---|
| `cluster` (optional) | text or null | The cluster this engine is a member of (`ductus run --cluster`, the official build): its interfaces' lanes are shared with the other members. Absent: an engine on its own. |
| `deployment` (optional) | [`DeploymentInfo`](#deploymentinfo) or null |  |
| `drain` | [`DrainStatus`](#drainstatus) |  |
| `environment` | text |  |
| `handover` (optional) | [`Handover`](#handover) or null |  |
| `holds_interfaces` | true or false | False while the engine has lost the database connection that holds its interfaces: sending, file pickup and schedules wait until it is back (receiving goes on). |
| `host` | text | The server's name. |
| `interfaces` | number |  |
| `isolates` | list of [`IsolateInfo`](#isolateinfo) | Each worker thread's JavaScript isolate, by thread name: its heap and garbage collections as of its last collection (an isolate that allocates nothing collects nothing: its numbers then stand still, since nothing changed). |
| `lanes` (optional) | number or null | How many lanes this cluster member reads (the coordinator leases each lane of a clustered interface to one member). Absent: not in a cluster. |
| `lookups` | [`LookupsHeld`](#lookupsheld) | The cache every interface's lookups share (`cache` in the code). |
| `others` | list of [`OtherEngine`](#otherengine) | Other engines running on this database, oldest first, and the interfaces each runs. An interface runs on one engine at a time. |
| `pools` (optional) | list of text or null | A cluster member's pools (`ductus run --pool`): it runs only the interfaces whose `pool:` is one of them. Absent: the pool `default`, or not in a cluster. |
| `releases` (optional) | [`ReleaseMode`](#releasemode) or null |  |
| `resources` | list of [`ResourceCalls`](#resourcecalls) | Calls from interface code to each database and API in resources.yaml (`fetch`: URLs called directly), since the engine started. |
| `role` (optional) | text or null | A cluster member's role (`ductus run --role`): `intake` (listens and stores, sends nothing) or `deliver` (sends, listens for nothing). Absent: both, or not in a cluster. |
| `started_at` | time (RFC 3339) |  |
| `stopped` | number | Interfaces stopped because their code ran away (their messages wait). |
| `uptime_seconds` | number |  |
| `version` | text |  |

### `ErrorBody`

| Field | Type | |
|---|---|---|
| `error` | text | What went wrong, in plain words. |

### `FallbackInfo`

A destination's `fallback:` (1.2.8).

| Field | Type | |
|---|---|---|
| `after_seconds` | number | How long the receiver's sends must have failed first, in seconds. |
| `connector` | text | Where it sends, said as `connector` is: `mllp lab-dr.local:5000`, `file /data/held`. |
| `sent` | number | Messages sent there since the engine started. |

### `FindingInfo`

| Field | Type | |
|---|---|---|
| `kind` | text | `blocked` (a message keeps failing; its worker's lanes wait), `all_blocked` (every worker is retrying: the receiver looks down), `uneven` (one worker has most of the backlog), `hot_lane` (one lane has most of it), `unowned` (a lane no worker reads), `changing` (`ordering` changed: old lanes go first, new lanes sharing their keys wait). |
| `lane` (optional) | number or null |  |
| `share` (optional) | number or null | Its share of the backlog (0–1), for `uneven` and `hot_lane`. |
| `text` | text |  |
| `worker` (optional) | number or null |  |

### `Handover`

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) | When it held the interfaces. |
| `from_pid` | number |  |
| `from_version` | text | The version it took over from. |
| `in_process` | true or false | In the same process as the engine it took over from (containers, a plain `ductus run`: `from_pid` is this one's); false: a new process (Linux under systemd, the Windows service). |
| `sending_paused_ms` | number | From the old engine's stop until this one sent (receiving never stopped). |

### `HeadInfo`

The first message waiting in a lane: the next one its worker handles.

| Field | Type | |
|---|---|---|
| `attempts` | number | Failed attempts: above zero, its worker is retrying it and its lanes wait. |
| `id` | number | The message (`GET /messages/{id}`). |
| `last_attempt_at` (optional) | time (RFC 3339) or null |  |
| `last_error` (optional) | text or null | Its last failure. `hidden (needs the payloads permission)` for callers without it: the text can quote the message. |
| `ordering_key` (optional) | text or null | Absent for callers without the `payloads` permission (`keys_hidden`). |
| `received_at` | time (RFC 3339) |  |
| `waiting_seconds` | number |  |

### `Health`

| Field | Type | |
|---|---|---|
| `drain` | text | `accepting`, `draining` or `drained`: a load balancer can stop sending when it isn't `accepting`. |
| `status` | text | Always `ok` when the engine answers. |

### `HeapNumbers`

An isolate's heap and garbage collections, as of its last collection.

| Field | Type | |
|---|---|---|
| `allocated_bytes` | number | Bytes it has allocated since it was made. |
| `heap_limit_bytes` | number | Its heap limit (`isolates.heap_mb`, raised by a quarter each time code that reached it is stopped). |
| `heap_total_bytes` | number | Bytes V8 has reserved for its heap. |
| `heap_used_bytes` | number | Bytes its objects take after the last collection. |
| `major_collections` | number | Major (full) collections and the time they paused its code. |
| `major_pause_ms` | number |  |
| `minor_collections` | number | Minor (young generation) collections and the time they paused its code. |
| `minor_pause_ms` | number |  |
| `old_live_bytes` | number | The old generation right after the last full collection: what the code keeps (0 before the first one). Rising across hours of steady traffic means code keeps something per message. |

### `HeapRise`

What an isolate keeps after a full collection (`old_live_bytes`) rose at each of its last three full collections, over at least 3 hours of steady traffic, by at least 1 MB and 10% in all. V8 runs full collections rarely (code that keeps something runs one each time its old generation about doubles), so it stands between them; it ends at a full collection that doesn't rise, and with a deploy to its thread or a restart.

| Field | Type | |
|---|---|---|
| `from_bytes` | number | `old_live_bytes` at the first of those collections. |
| `hours` | number | Whole hours from the first to the last (3 or more). |
| `to_bytes` | number | At the last. |

### `HeldKey`

One paused key and what it holds.

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `by` | text | Who paused it. |
| `held` | number | Messages it holds now. |
| `key` (optional) | text or null | The key; absent for callers without the `payloads` permission (`keys_hidden`). |
| `quarantine` | true or false | Its messages are quarantined instead of held. |
| `reason` (optional) | text or null | Why: `hidden (needs the payloads permission)` for callers without it, since a reason often names the patient. |
| `until` (optional) | time (RFC 3339) or null | When it ends by itself; none: when someone resumes it. |

### `HistoryAudit`

| Field | Type | |
|---|---|---|
| `action` | text | `destination.pause`, `message.replay`, …. |
| `detail` (optional) | object or null |  |
| `id` | number |  |
| `message` (optional) | number or null |  |
| `outcome` | text | `ok`, `denied` or `failed`. |
| `subject` (optional) | text or null |  |

### `HistoryCommit`

| Field | Type | |
|---|---|---|
| `email` | text |  |
| `files` | list of [`HistoryFile`](#historyfile) | The interface's files it changed. |
| `id` | text | The commit, in hex. |
| `summary` | text | The message's first line. |

### `HistoryDeployment`

| Field | Type | |
|---|---|---|
| `changed` | true or false | It changed this interface: its code, or the value of a variable it uses (false: it ran it as it was; `all` only). |
| `environment` | text |  |
| `from` (optional) | text or null | The code version before (12 hex characters); none when new here, or unchanged. |
| `git_commit` (optional) | text or null | The project's commit then (hex); none without git. |
| `host` | text |  |
| `how` | text | `start`, `service`, `handover`, `deploy` (a release applied in place, without a handover) or `reload` (the project folder applied in place). |
| `id` | number |  |
| `reason` (optional) | text or null |  |
| `to` (optional) | text or null | The code version from then; none when unchanged (also when only `variables` changed). |
| `uncommitted` (optional) | list of text or null | Files it ran that weren't the commit's; none without git. |
| `variables` | list of [`HistoryVariable`](#historyvariable) | The environment variables whose new values reached it (0.7.5.2.3: its settings filled in moved, or its code names one), each with its value before and after; empty for most. Its code version doesn't change for these (it's the files as written, the same everywhere). |
| `variables_changed` | list of text | What those variables changed, in words (`source (MLLP_PORT)`, `code reads EMPI_URL`). |
| `version` | text | The binary's version. |
| `warning` (optional) | text or null | Why this change may undo someone else's (folder mode), when it may. |

### `HistoryDocumentation`

| Field | Type | |
|---|---|---|
| `deployment` (optional) | number or null | The deployment that changed it; none for the snapshot taken at the upgrade to 0.7.3.3. |
| `fields` | list of [`HistoryField`](#historyfield) | The fields that changed, each with its value before and after. |
| `removed` | true or false | The interface left the project (or the first row, as the snapshot was at the upgrade). |

### `HistoryEntry`

One entry of the timeline.

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `audit` (optional) | [`HistoryAudit`](#historyaudit) or null |  |
| `by` | text | Who: a commit's author, who deployed (or asked for the handover), who acted. |
| `commit` (optional) | [`HistoryCommit`](#historycommit) or null |  |
| `deployment` (optional) | [`HistoryDeployment`](#historydeployment) or null |  |
| `documentation` (optional) | [`HistoryDocumentation`](#historydocumentation) or null |  |
| `key` | text | This entry's place in the timeline: pass it as `before` to read what's older. |
| `kind` | [`HistoryKind`](#historykind) |  |
| `touches` | [`HistoryTouches`](#historytouches) | Which parts of the interface it touches (none: the whole interface only). |
| `what` | text | What happened, in one line. |

### `HistoryField`

| Field | Type | |
|---|---|---|
| `after` (optional) | object or null |  |
| `before` (optional) | object or null |  |
| `field` | text | `owner`, `custom.baa_signed`, `destinations.lab.custom.contact`. |

### `HistoryFile`

| Field | Type | |
|---|---|---|
| `change` | text | `added`, `modified` or `deleted`. |
| `path` | text | Relative to the project, with `/`. |

### `HistoryKind`

Where an entry comes from.

`commit`, `audit`, `documentation`, `deployment`

### `HistoryPage`

A page of the timeline.

| Field | Type | |
|---|---|---|
| `destinations` | list of text | The destinations it has or had (its configuration's, and every one an engine ran on this database), by name: the parts a history can be narrowed to, besides its source. |
| `entries` | list of [`HistoryEntry`](#historyentry) | Newest first. |
| `interface` | text |  |
| `next_before` (optional) | text or null | Pass as `before` for the next (older) page; absent on the last one. |
| `notes` | list of text | What the timeline lacks, in words: no git repository, a database not read, …. |

### `HistoryTouches`

The parts of the interface an entry touches. None of them: the interface as a whole only (its owner, its retention, its alerts' recipients), shown only when no part is picked.

| Field | Type | |
|---|---|---|
| `destinations` | list of text | The destinations it touches, by name, in name order. |
| `everything` | true or false | Every part alike: the interface came or went (or was renamed), its interface.yaml stopped or started parsing, a start ran it unchanged. |
| `source` | true or false | Where messages come from: `source:`, `format`, `ordering`, `dedupe`, `durability`, `about.from`, the `monitor` times; an HTTP `respond` interface's code. |
| `unsure` | true or false | Its code changed, but which part's wasn't recorded (a version saved before 0.7.4.2, or a file only such versions named): it may touch any part, so every part's history shows it, marked. |

### `HistoryVariable`

A variable of the engine's environment file whose value a deploy changes (0.7.5.2.3).

| Field | Type | |
|---|---|---|
| `after` (optional) | text or null | None: the variable is gone. |
| `before` (optional) | text or null | As text (how code reads it); None: the variable is new. |
| `name` | text |  |

### `HotspotPage`

One page of destinations with a backlog.

| Field | Type | |
|---|---|---|
| `destinations` | list of [`DestinationHotspots`](#destinationhotspots) | Most waiting first (then by interface and destination). |
| `keys_hidden` | true or false | The caller may not read payloads, so ordering keys are left out of the heads, the summaries and the findings (keys are usually patient identifiers). |
| `matched` | number | How many destinations with a backlog match `interface` and `q`, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. A destination whose backlog changes between two pages can be listed twice or missed once. |

### `InterfaceCounts`

| Field | Type | |
|---|---|---|
| `duplicates` | number | Stored as duplicates, not queued. |
| `receive` (optional) | [`Timing`](#timing) or null |  |
| `received` | number | Stored and queued. |
| `request_errors` (optional) | number or null |  |
| `requests` (optional) | [`Timing`](#timing) or null |  |
| `store_failures` | number | Couldn't be stored (the sender was told to retry). |

### `InterfaceDetail`

[`InterfaceStatus`](#interfacestatus) or object

### `InterfaceHealth`

| Field | Type | |
|---|---|---|
| `last_received_at` (optional) | time (RFC 3339) or null | When something last arrived (kept across restarts). |
| `state` | text | `ok`, `keyless` (its ordering or dedupe keys read empty in most of its latest messages: `empty_keys`), `silent` (nothing within `active_within`), `missed` (nothing by `active_by`) or `stopped` (best to worst). |
| `summary` | text | In operations' words: "silent: nothing received for 47 min". |

### `InterfaceIsolate`

An interface's isolate (`GET /interfaces/{name}` `isolates`).

[`HeapNumbers`](#heapnumbers) or object

### `InterfacePage`

One page of interfaces.

| Field | Type | |
|---|---|---|
| `interfaces` | list of [`InterfaceStatus`](#interfacestatus) | In the order asked for (`sort`). |
| `matched` | number | How many match the filters, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `totals` | [`InterfaceTotals`](#interfacetotals) | Over all of this engine's interfaces, whatever the filters. |

### `InterfaceStatus`

| Field | Type | |
|---|---|---|
| `accepting` | true or false | False while draining. |
| `console` (optional) | [`ConsoleInfo`](#consoleinfo) or null |  |
| `description` (optional) | text or null |  |
| `destinations` | list of [`DestinationStatus`](#destinationstatus) |  |
| `health` | [`InterfaceHealth`](#interfacehealth) | What it should have received (`monitor:` in interface.yaml), checked now. |
| `isolation` | text | `shared`, `dedicated` or `process` (its code in a process of its own, 1.1.8). |
| `link_paused` (optional) | [`LinkPauseInfo`](#linkpauseinfo) or null |  |
| `memory` (optional) | text or null | Set while a JavaScript isolate its code runs in keeps more memory each hour of steady traffic (`isolates[].rising`), in words: what rose, on which thread, and what to look for ("this code may keep something per message"). On a pool thread it says the cause may be another interface's code there. |
| `name` | text |  |
| `owner` (optional) | text or null |  |
| `retention_days` (optional) | number or null | Days its messages are kept, as configured (none in respond mode: it stores nothing). `GET /retention` has changes in progress. |
| `since_start` | [`InterfaceCounts`](#interfacecounts) | Counts since the engine started (they start at zero with it). |
| `source` | text | Where messages come from: `mllp 0.0.0.0:6661`, `http POST /orders on 0.0.0.0:8080 (queue)`. |
| `source_kind` | text | Its source's kind, as interface.yaml names it: `mllp`, `http`, `file`, `sftp`, `schedule`, `internal` or `link`. |
| `state` | text | `running`, or `stopped` (its code ran away: its messages wait until it's fixed and the engine restarted). |
| `stopped_reason` (optional) | text or null |  |
| `workers` | number | Parallel workers (dedicated) or 1 (shared, process). |
| `worst` | text | Its worst state, its destinations' included (what the list sorts by): `ok`, `paused`, `keyless`, `behind`, `silent`, `error`, `missed`, `stalled`, `stopped` (best to worst; `keyless` to `silent` rank the same). |

### `InterfaceTotals`

Counts over every interface (what the overview's tiles show).

| Field | Type | |
|---|---|---|
| `attention` | number | Needing attention (as `attention=true` lists them). |
| `interfaces` | number |  |
| `mine` (optional) | number or null | How many the caller owns (as `mine=true` lists them); none for a token. |
| `oldest_waiting_seconds` | number | Seconds the oldest of them has waited (0 when none waits). |
| `quarantined` | number |  |
| `stopped` | number |  |
| `waiting` | number | Messages waiting for a destination. |

### `IsolateInfo`

A worker thread's isolate (`GET /engine` `isolates`).

[`HeapNumbers`](#heapnumbers) or object

### `KeyPauseInfo`

One key paused for a destination.

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `by` | text | Who paused it. |
| `key` | text |  |
| `quarantine` | true or false | Its messages are quarantined instead of held. |
| `reason` (optional) | text or null |  |
| `until` (optional) | time (RFC 3339) or null | When it ends by itself; none: when someone resumes it. |

### `KeyPauseRequest`

| Field | Type | |
|---|---|---|
| `key` | text | The ordering key's value, as the engine stored it on each message (`ordering.key`'s value: a patient's MRN, an order number). An interface without `ordering.key` has no key to pause. |
| `quarantine` (optional) | true or false | Quarantine the key's messages for a person to look at, instead of holding them (default false: held, and sent in order when the key is resumed). |
| `reason` (optional) | text or null | Why (optional). Pausing the key again with a reason replaces it. |
| `until` (optional) | time (RFC 3339) or null | When the pause ends by itself (RFC 3339, e.g. `2026-12-03T02:30:00Z`; within 30 s of it). None: until someone resumes it. Pausing again changes it. |

### `KeyPauseStatus`

| Field | Type | |
|---|---|---|
| `destination` | text |  |
| `interface` | text |  |
| `paused` (optional) | [`KeyPauseInfo`](#keypauseinfo) or null |  |
| `resumed` | number | On `DELETE`: how many held messages went back to be sent. |

### `KeyPauses`

| Field | Type | |
|---|---|---|
| `destination` | text |  |
| `interface` | text |  |
| `keys` | list of [`HeldKey`](#heldkey) | By key. |
| `keys_hidden` | true or false | The caller may not read payloads, so each `key` is left out (keys are usually patient identifiers) and each `reason` hidden. |

### `KeyTraffic`

| Field | Type | |
|---|---|---|
| `key` (optional) | text or null | Absent for callers without the `payloads` permission (`keys_hidden`). |
| `lane` | number | The lane its messages go to. |
| `messages` | number |  |
| `share` | number |  |

### `LaneInfo`

| Field | Type | |
|---|---|---|
| `head` | [`HeadInfo`](#headinfo) |  |
| `held` (optional) | text or null | The same, in words: "waits for old lanes 1, 5". |
| `held_by` | list of number | Held: the old lanes (`lane` numbers) it waits for, which may hold the same keys. Empty when it's read. |
| `lane` | number | Its number as stored (lanes are numbered after the previous `ordering`'s, so after a change they no longer start at 0): what `held_by` names. |
| `name` | text | As configured: "lane 8", or "old lane 40" (of an earlier `ordering`, sent first). |
| `old` | true or false | In an earlier `ordering`'s lanes: its messages go before new ones of the same keys. |
| `waiting` | number |  |
| `worker` (optional) | number or null | None: this engine doesn't read it (stored under another `ordering`: by an older version, or by a handover that failed; the next start or handover takes it in). |

### `LaneTraffic`

| Field | Type | |
|---|---|---|
| `lane` | number | Its number as stored (as `GET /hotspots` names it). |
| `messages` | number |  |
| `name` | text | As configured: "lane 8", or "old lane 40" (of an earlier `ordering`). |
| `reader` (optional) | text or null | In a cluster: the member that reads it (`engines.instance`); none yet, or on its own. |
| `share` | number | Of the messages counted in lanes (0–1). |
| `worker` (optional) | number or null | The worker that sends it, per destination; none for a lane of no `ordering` this engine knows. |

### `LanesInfo`

An interface's lanes (`ordering`): how many, and while a change is under way, the earlier lanes still holding messages (sent first) and how many new lanes wait behind them.

| Field | Type | |
|---|---|---|
| `changing` (optional) | text or null | In words, while changing: "changing from 64 to 32 lanes: messages in the old lanes are sent first; 3 lanes wait behind them". |
| `held` | number | New lanes held behind old ones sharing their keys, counted per destination. |
| `lanes` | number | The lanes configured: `ordering.partitions`, 1 without `ordering.key`. |
| `old` | list of [`OldLanes`](#oldlanes) | Earlier `ordering`s whose lanes still hold messages, oldest first: empty unless `ordering` changed and what waited then isn't all sent yet. |

### `LastError`

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `error` | text | In words that can't quote a message (`HTTP 400 Bad Request`, `transform failed: TypeError at interfaces/adt/route.ts:6:11`); the message has the full text (`GET /messages/{id}`). |

### `LinkInfo`

A `ductus:` destination's connection, as its engine knows it.

| Field | Type | |
|---|---|---|
| `connected` | true or false | Connected now. |
| `receiver` | text | The receiving engine it sends to (`host:port`): the one connected to now, or last. |
| `standby` | true or false | The receiver is one of its `standby` receivers, not its `host`. |
| `standby_since` (optional) | time (RFC 3339) or null | Since when it has sent to a standby. |
| `switches` | number | How many times it moved to another receiver since the engine started. |

### `LinkPauseInfo`

A link-sourced interface's pause: its sending engines hold their messages.

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `by` | text | The token that paused it. |
| `reason` (optional) | text or null | Why (what the sending engines show on their destination's page). |
| `until` (optional) | time (RFC 3339) or null | When it ends by itself; none: when someone resumes it. |

### `LinkPauseRequest`

| Field | Type | |
|---|---|---|
| `reason` (optional) | text or null | Why: the sending engines show it on their destination's page ("paused by `site-b` until 02:30: planned maintenance"). Optional; pausing again with a reason adds it. |
| `until` (optional) | time (RFC 3339) or null | When the pause ends by itself (RFC 3339, e.g. `2026-12-03T02:30:00Z`); the senders' stall alerts wait until then plus a minute. None: until someone resumes it. Pausing again with one changes it. |

### `LinkPauseStatus`

| Field | Type | |
|---|---|---|
| `interface` | text |  |
| `paused` (optional) | [`LinkPauseInfo`](#linkpauseinfo) or null |  |

### `LiveDestination`

| Field | Type | |
|---|---|---|
| `health` | [`LiveHealth`](#livehealth) | As in `GET /interfaces` (an update is sent when a state changes, not as a summary's minutes tick on). |
| `name` | text |  |
| `paused` | true or false |  |
| `pending` | number |  |
| `quarantined` | number |  |

### `LiveHealth`

| Field | Type | |
|---|---|---|
| `state` | text |  |
| `summary` | text |  |

### `LiveInterface`

| Field | Type | |
|---|---|---|
| `accepting` | true or false |  |
| `destinations` | list of [`LiveDestination`](#livedestination) |  |
| `health` | [`LiveHealth`](#livehealth) | What it receives, as in `GET /interfaces`. |
| `name` | text |  |
| `state` | text |  |

### `LiveUpdate`

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `complete` | true or false | `true` for the first update of a stream: `interfaces` holds every interface. `false` after it: `interfaces` holds only those that are new or changed since the previous update, and `removed` those that are gone (a deploy took them away). At a thousand interfaces a whole update is ~250 KB; a stream that resent it at every change sent each open page megabytes a minute while messages flowed (0.8.7.4). |
| `drain` | [`DrainStatus`](#drainstatus) |  |
| `interfaces` | list of [`LiveInterface`](#liveinterface) |  |
| `removed` | list of text | Interfaces in the previous update that the engine no longer runs (empty when `complete`). |

### `LookupsHeld`

What the shared lookup cache holds (never the answers themselves: they may be patient data).

| Field | Type | |
|---|---|---|
| `answers` | number |  |
| `bytes` | number | About how much memory they take. |
| `limit_bytes` | number | The most it may hold (`lookups.cache_mb` in ductus.yaml). |

### `MemberTraffic`

| Field | Type | |
|---|---|---|
| `host` | text |  |
| `lanes` | number | Lanes of this interface it reads. |
| `member` | text | `engines.instance`. |
| `messages` | number |  |
| `share` | number |  |

### `OldLanes`

| Field | Type | |
|---|---|---|
| `key` (optional) | text or null | `ordering.key` then (`""` without one); none: not recorded. |
| `lanes` | number |  |

### `OtherEngine`

| Field | Type | |
|---|---|---|
| `cluster` (optional) | text or null | The cluster it's a member of (`ductus run --cluster`, the official build). Absent: none. |
| `environment` | text |  |
| `host` | text |  |
| `interfaces` | list of text | The interfaces it runs (respond-mode HTTP interfaces aren't claimed, so not listed). A cluster member: those it shares with the other members, whether or not it holds their owner row (the member that runs their file pickup and schedules). |
| `lanes` (optional) | number or null | How many lanes a cluster member reads. Absent: not in a cluster. |
| `pid` | number |  |
| `pools` (optional) | list of text or null | A cluster member's pools (`ductus run --pool`). Absent: the pool `default`, or none. |
| `role` (optional) | text or null | A cluster member's role (`ductus run --role`): `intake` or `deliver`. Absent: both. |
| `standby` | true or false | A standby (`ductus run --standby`, the official build): it runs nothing and takes this environment's interfaces over if the engine running them ends. |
| `started_at` | time (RFC 3339) |  |
| `version` | text |  |

### `PauseInfo`

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `by` | text | The token that paused it. |
| `reason` (optional) | text or null | Why, once someone says (it can be added after the pause). |
| `reason_at` (optional) | time (RFC 3339) or null |  |
| `reason_by` (optional) | text or null |  |

### `PauseRequest`

| Field | Type | |
|---|---|---|
| `reason` (optional) | text or null | Why (optional: pause first, explain after; pausing again with a reason adds it). |

### `PauseStatus`

| Field | Type | |
|---|---|---|
| `destination` | text |  |
| `interface` | text |  |
| `paused` (optional) | [`PauseInfo`](#pauseinfo) or null |  |
| `pending` | number | Messages waiting for it. |

### `PlanInfo`

What a release changes here, by kind (`changes::plan`).

| Field | Type | |
|---|---|---|
| `changes` | list of [`PlannedChange`](#plannedchange) | Every interface whose code version changes, is added or is removed. |
| `handover_because` | list of text | Why it needs the handover, a line per reason (the project's own files read at a start: ductus.yaml, resources.yaml, docs-schema.yaml, a secrets file); empty: it applies in place (every change to an interface does, some restarting it alone: `changes[].restarts`). |
| `project` | list of text | What the project's own files change in place, a line each: the engine's environment file's variables (`environments/prod.yaml: MLLP_PORT "6661" → "6666"`) and `console:`, another environment's file changing nothing here. |

### `PlannedChange`

| Field | Type | |
|---|---|---|
| `interface` | text |  |
| `restarts` (optional) | text or null | Why it restarts alone (what a start sets up for it changes: `format`, `ordering`, `workers`...; its workers all stop, then start on the new settings, its senders never notice); absent when its workers take the change between two messages. |
| `variables` (optional) | list of [`HistoryVariable`](#historyvariable) | The environment variables whose new values reach it, with their values before and after; absent when none do. |
| `what` | list of text | What changed, in words: `code`, `destinations.lab`, `destination lab added`, `retry`, `source`, `source (MLLP_PORT)` (a variable's new value moved it), `code reads EMPI_URL` (reloaded for a variable its code names), `added`, `removed`, ... |

### `Rates`

| Field | Type | |
|---|---|---|
| `done_per_min` (optional) | number or null | Messages finished per minute (sent, filtered or quarantined). |
| `received_per_min` (optional) | number or null | Messages arriving per minute. |
| `send_ms` (optional) | number or null | A successful send's mean time. |

### `Ready`

| Field | Type | |
|---|---|---|
| `ready` | true or false | True once the engine has started, holds its interfaces and takes messages, until it begins to stop. |
| `why` (optional) | text or null | Why not, when it isn't: `starting`, `stopping`, `draining`, `drained` or `cut off from the database` (its lock connection is lost: sending, file pickup and schedules wait). |

### `ReleaseMode`

An engine in release mode, and what this environment takes.

| Field | Type | |
|---|---|---|
| `branches` | list of text | Branches a release must be made on (`DUCTUS_DEPLOY_BRANCHES`, a trailing `*` matches the start); empty: any. |
| `project` (optional) | text or null | The project it runs (its release's, or `DUCTUS_RELEASE_PROJECT`); none before the first deploy when no project is named. |
| `promote_from` (optional) | text or null | The engine this one pulls releases from (`DUCTUS_PROMOTE_FROM`); none: releases come by upload, `ductus deploy` or `--from`. |
| `requires` | list of text | Environments a release must have been deployed to first (`DUCTUS_DEPLOY_REQUIRES`); empty: none. |
| `reuse_check_seconds` | number | How long a deploy may reuse a passing check instead of running the gate again (`DUCTUS_DEPLOY_REUSE_CHECK`); 0: the gate runs at every deploy. |
| `running` (optional) | text or null | The release it runs, in hex; none before the first deploy. |

### `ReloadChange`

One interface a reload changed.

| Field | Type | |
|---|---|---|
| `from` (optional) | text or null | Its version before; null: new here. |
| `interface` | text |  |
| `to` | text |  |

### `ReloadReport`

How a reload went: what `ductus reload --json` prints and `POST /engine/reload` answers.

| Field | Type | |
|---|---|---|
| `applied` | text | `in_place`, `nothing` (the folder is what runs), `handover` (a new engine runs it) or `refused` (nothing changed: `outcome` says why). |
| `changes` | list of [`ReloadChange`](#reloadchange) | Each interface it changed: its code version before and after (12 hex characters). |
| `deployment` (optional) | number or null | The deployment it recorded (in place: `how` = `reload`). |
| `ok` | true or false | It runs the folder as it is now (applied, or nothing to apply). |
| `outcome` | text | What it did, or why it didn't, in words. |
| `plan` (optional) | [`PlanInfo`](#planinfo) or null |  |
| `steps` | list of text | What it did, a line per interface (in place). |
| `took_ms` | number | How long it took, in milliseconds (the handover's: until the new engine sent). |
| `warnings` | map of name to text | Interfaces changed over someone else's work (the "replaces" check: folder mode warns), by interface, with why. |

### `ReloadRequest`

What to reload with.

| Field | Type | |
|---|---|---|
| `in_place_only` (optional) | true or false | Refuse what only the handover applies (ductus.yaml, resources.yaml, docs-schema.yaml, the environment's secrets file changed) instead of taking it. Default: false. |
| `reason` (optional) | text or null | Why: recorded with the deployment, beside who asked. Optional (a reload records what changed whoever asks; `systemctl reload` gives none). |

### `ResourceCalls`

| Field | Type | |
|---|---|---|
| `calls` | [`Timing`](#timing) |  |
| `errors` | number | Calls that failed (network, SQL, timeout; an HTTP error status is an answer, not a failure). |
| `kept` | number | Lookups answered from the shared cache instead of a call. |
| `kind` | text | `db`, `api` or `fetch`. |
| `name` | text |  |
| `stale` | number | Lookups answered with a kept answer past its time, as the source couldn't be reached. |

### `SourceAllow`

A listener's `allow:` list and how it's doing.

| Field | Type | |
|---|---|---|
| `entries` | list of text | The list as written: addresses, subnets and host names. |
| `last_refused_address` (optional) | text or null | The last refused connection's address and time. |
| `last_refused_at` (optional) | time (RFC 3339) or null |  |
| `names` | list of [`AllowedName`](#allowedname) | Each host name in it with what it resolves to now. |
| `refused` | number | Connections refused since the engine started (0 when this engine doesn't hold the listener). |

### `SourceTls`

TLS on an interface's listener.

| Field | Type | |
|---|---|---|
| `address` | text | Where: `0.0.0.0:6661`, `POST /orders on 0.0.0.0:8443 (queue)`. |
| `certificate` | text | The `certificates:` pair it presents. |
| `clients_ca` (optional) | text or null | Senders need a certificate this CA (a `certificates:` entry) issued; none: any sender. |
| `protocol` | text | `MLLP over TLS` or `HTTPS`. |
| `subjects` | list of text | And one of these subjects (none: any the CA issued). |

### `SystemInfo`

| Field | Type | |
|---|---|---|
| `application` (optional) | text or null |  |
| `vendor` (optional) | text or null |  |

### `Timing`

How long something took, over every time since the engine started (estimated from histogram buckets, like Prometheus does: good to a bucket's width).

| Field | Type | |
|---|---|---|
| `count` | number |  |
| `mean_ms` (optional) | number or null |  |
| `p50_ms` (optional) | number or null |  |
| `p95_ms` (optional) | number or null |  |
| `p99_ms` (optional) | number or null |  |

### `TrafficInfo`

Where an interface's latest messages went.

| Field | Type | |
|---|---|---|
| `busiest_share` (optional) | number or null | The busiest lane's share of the newest `ordering`'s lanes (0–1), as `monitor.hotspot` judges it; absent with fewer than 2 lanes. |
| `distinct_keys` | number | How many different keys there were. |
| `empty_keys` | number | Messages whose key read empty: all in one lane (*keyless*), not counted in `lanes`, `workers` or `keys`. |
| `from` (optional) | time (RFC 3339) or null | The oldest and newest of them. |
| `hot` | true or false | `monitor.hotspot` would call these messages a hotspot (the interface's state uses its own latest `monitor.hotspot.last`, counted as they arrive at this engine). |
| `interface` | text |  |
| `keyed` | true or false | The interface has an ordering key; without one, every message is in one lane. |
| `keys` | list of [`KeyTraffic`](#keytraffic) | The busiest keys, most first. |
| `keys_hidden` | true or false | The caller may not read payloads, so the keys' values are left out (keys are usually patient identifiers); their counts are still listed. |
| `lanes` | list of [`LaneTraffic`](#lanetraffic) | Messages per lane, most first; lanes that got none aren't listed. |
| `lanes_total` | number | Lanes configured (`ordering.partitions`), and workers per destination. |
| `members` | list of [`MemberTraffic`](#membertraffic) | In a cluster: messages per member, by the lanes each reads (`lane_leases`), most first. Empty for an engine on its own. |
| `seen` | number | Messages counted (up to `last`). |
| `summary` | text | In operations' words: "1,000 messages in 4 min (4.0 a second) over 14 of 16 lanes; the busiest, lane 7, carried 64% (an even share is 6%); one key carried 61%". |
| `to` (optional) | time (RFC 3339) or null |  |
| `unread` | number | In a cluster: messages in lanes no member reads yet. |
| `workers` | list of [`WorkerTraffic`](#workertraffic) | Messages per worker, most first (each destination has a worker of each number). |
| `workers_total` | number |  |

### `WorkerInfo`

| Field | Type | |
|---|---|---|
| `blocked_by` (optional) | number or null | The lane whose first message it keeps retrying. |
| `lanes_waiting` | number |  |
| `waiting` | number |  |
| `worker` | number |  |

### `WorkerTraffic`

| Field | Type | |
|---|---|---|
| `messages` | number |  |
| `share` | number |  |
| `worker` | number |  |

