# Retention

How long messages are kept, and changes to it.

## `GET /api/v1/retention`

Every interface's retention, by name, a page at a time; expired partitions that had to stay, and the held area.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |
| `busy` | query | true or false | Only those with something going on: a change in progress, or a value waiting (for the running change, or for a confirmation). |

**Answers**

- `200` (application/json): [`RetentionReport`](#retentionreport)

## `GET /api/v1/retention/upcoming`

What goes in the coming days: the hot store's partitions that drop (when, their size, the messages counted in them per interface, and whether an archive still waits for them), and each archive's purges (payloads and index rows, by day, from its windows). Read from the catalog and the engine's own counts when asked: nothing is scanned.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `days` | query | number | How many days ahead, today included (default 7, at most 60). |

**Answers**

- `200` (application/json): [`Upcoming`](#upcoming)

## `POST /api/v1/retention/{name}/confirm`

Confirm an interface's shorter retention, which deletes its messages past it. It's applied at once (or when the running change finishes). Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |

**Answers**

- `200` (application/json): [`InterfaceRetention`](#interfaceretention)
- `404` (application/json): [`ErrorBody`](#errorbody)
- `409` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/storage`

What each interface stores, by type: messages and bytes a day over the last 7 and 28 days, the hot store on disk and where it settles at that rate, and each archive's size now and in 30, 90 and 365 days. From the engine's own counts and the catalog: nothing is scanned.

**Who may call it:** anyone signed in (a person or a token).

**Answers**

- `200` (application/json): [`StorageReport`](#storagereport)

## Shapes

The JSON bodies the operations above take and return.

### `Archive`

An interface's archive: its messages kept past their retention, compressed (1.3.1). Counted as they're written, so reading this costs nothing.

| Field | Type | |
|---|---|---|
| `behind_s` (optional) | number or null | How far `through` is behind now, in seconds: about 5 minutes when it keeps up (a message is archived 5 minutes after it's received, and a quiet interface's segment waits up to an hour to fill). Hours mean it's catching up, or no engine runs its archive. |
| `cold` (optional) | text or null | Its `archive.cold`, when this engine runs it with one, in a line: `after 90d to offsite`, or with a lock `after 90d to offsite, locked for 7y`. |
| `cold_bytes` | number |  |
| `cold_segments` | number | Of `segments`, in the cold tier (1.3.6), and what they take there (counted in `stored_bytes` too: what's in Postgres is the difference). |
| `enabled` | true or false | `archive: true` now. Off: what it archived stays; its partitions no longer wait for it. |
| `locked` (optional) | [`Locked`](#locked) or null |  |
| `messages` | number | Messages in the archive now (their index rows), what the payloads kept took as received, what they take in the archive (the compressed segments; the index rows add about 164 bytes each), and in how many segments. Counted as written and as purged. |
| `purged_at` (optional) | time (RFC 3339) or null | When what passed its windows was last deleted (daily). Absent before the first purge, and after the windows change (the next purge looks at all of it). |
| `raw_bytes` | number |  |
| `segments` | number |  |
| `stored_bytes` | number |  |
| `through` (optional) | time (RFC 3339) or null | Every message received before this is archived, or waiting for a destination and archived once it's finished (`waiting`). Absent until its first pass. |
| `waiting` | number | Passed while waiting for a destination: archived once they're finished. |
| `windows` | text | Its windows as applied (1.3.3), in a line: `payloads 1y, index 7y; filtered: payloads 0` (`forever` for both: nothing is ever deleted). |
| `windows_waiting` (optional) | text or null | Windows configured since that would delete sooner: they wait for a confirmation (`POST /retention/{name}/confirm`), and nothing is deleted from this archive meanwhile. |

### `ArchiveDayInfo`

| Field | Type | |
|---|---|---|
| `day` | text |  |
| `index` | number |  |
| `payload_bytes` | number |  |
| `payloads` | number |  |

### `ArchiveNext`

| Field | Type | |
|---|---|---|
| `days` | list of [`ArchiveDayInfo`](#archivedayinfo) | Per day: payloads that go (messages and bytes as received) and index rows that go. From the counts of what arrived, so about: messages the archive skipped are counted too. |
| `interface` | text |  |
| `status_rules` | true or false | Its windows have rules by status, which the counts can't tell apart: counted as `sent`. |
| `windows` | text | The windows applied, as ductus.yaml writes them (`payloads 1y, index 7y`). |

### `ArchiveStorage`

| Field | Type | |
|---|---|---|
| `in_30_days` | number | Its size in 30, 90 and 365 days at that rate; a payload window holds it at that many days'. |
| `in_365_days` | number |  |
| `in_90_days` | number |  |
| `interface` | text |  |
| `payload_days` (optional) | number or null | Its payload window in days (none: forever). |
| `raw_bytes` | number |  |
| `stored_bytes` | number | Its payloads as stored (compressed), and as received. |
| `stored_per_day` | number | What it adds a day at the last 7 days' rate, compressed as it compresses now. |

### `Change`

| Field | Type | |
|---|---|---|
| `from` | number |  |
| `rows_left` (optional) | number or null | Messages still to move or delete (an estimate). |
| `started_at` | time (RFC 3339) |  |
| `to` | number |  |

### `ColdDeletes`

What waits to be deleted from the cold tier.

| Field | Type | |
|---|---|---|
| `last_error` (optional) | text or null | Why the latest try failed: a store that can't be reached, or a store this engine's ductus.yaml doesn't name. Absent when none failed. |
| `objects` | number |  |
| `oldest` (optional) | time (RFC 3339) or null | When the oldest was queued. |

### `Counted`

| Field | Type | |
|---|---|---|
| `interface` | text |  |
| `messages` | number |  |

### `DropInfo`

| Field | Type | |
|---|---|---|
| `archive_behind` | list of text | Archiving interfaces whose archive doesn't have all of its messages yet: it waits for them. |
| `bytes` | number | On disk: its messages and deliveries, with their indexes. |
| `drops_on` | text | The day the hourly run drops it, unless something keeps it (`archive_behind`, or messages still needed, which move to the held area). |
| `from` | text | The days it holds, `from` up to (not including) `until`. |
| `interfaces` | list of [`Counted`](#counted) | Per interface of its tier, messages counted arriving those days. |
| `partition` | text |  |
| `rows_estimate` (optional) | number or null | Rows Postgres last counted in it (an estimate); none until it has counted. |
| `tier` | number | Its tier: days its messages are kept. |
| `until` | text |  |

### `ErrorBody`

| Field | Type | |
|---|---|---|
| `error` | text | What went wrong, in plain words. |

### `Held`

| Field | Type | |
|---|---|---|
| `bytes` | number | Disk it uses, indexes included. |
| `interfaces` | list of [`HeldInterface`](#heldinterface) | Interfaces with unfinished messages in it. |
| `messages` | number | Messages in it, finished ones included (they go when their month drops). |
| `months` | list of [`HeldMonth`](#heldmonth) | By month: a month is dropped once nothing in it is unfinished. |
| `pending` | number |  |
| `quarantined` | number |  |

### `HeldInterface`

| Field | Type | |
|---|---|---|
| `name` | text |  |
| `pending` | number |  |
| `quarantined` | number |  |

### `HeldMonth`

| Field | Type | |
|---|---|---|
| `bytes` | number |  |
| `messages` | number |  |
| `month` | text | The month, `2026-09`. |
| `partition` | text |  |
| `pending` | number |  |
| `quarantined` | number |  |

### `HotStore`

| Field | Type | |
|---|---|---|
| `bytes_on_disk` | number | On disk now: every partition of messages and deliveries, indexes and TOAST included. |
| `ratio` (optional) | number or null | `bytes_on_disk` / `received_bytes_held`: what a byte received takes on disk (deliveries, indexes, Postgres's own overhead and compression). None until every interface's whole retention has been counted: before, the hot store also holds messages stored before the counting began, and the ratio would be too high. |
| `ratio_from` (optional) | text or null | When `ratio` is known: counting's first day plus the longest retention counted. |
| `received_bytes_held` | number | What the counted messages it holds took as received (each interface's last `retention` days of counts). |
| `steady_bytes` | number | The hot store once every tier holds its days at the last 7 days' rate (each interface's `hot_steady_bytes`): as received while `ratio` isn't known, so less than it will take. |

### `InterfaceRetention`

| Field | Type | |
|---|---|---|
| `archive` (optional) | [`Archive`](#archive) or null |  |
| `change` (optional) | [`Change`](#change) or null |  |
| `configured` | number | What interface.yaml (or ductus.yaml) says, in days. |
| `days` | number | The retention in force: its new messages are kept this many days. |
| `name` | text |  |
| `needs_confirmation` | true or false | The waiting value deletes messages: confirm it (`POST /retention/{name}/confirm`). |
| `waiting` (optional) | number or null | A configured value not applied yet: a change is running, or it's shorter and needs a confirmation. |
| `would_delete` (optional) | number or null | How many messages the waiting value would delete now, when it needs a confirmation. |

### `InterfaceStorage`

| Field | Type | |
|---|---|---|
| `hot_steady_bytes` | number | What its messages take in the hot store at the last 7 days' rate once its tier is full: a day's bytes × its days × the hot store's on-disk ratio (once known; as received before). |
| `last_28_days` | [`PerDay`](#perday) |  |
| `last_7_days` | [`PerDay`](#perday) | The last 7 whole days' average (fewer when its counting began since: the upgrade, or its first message), and the last 28's. |
| `name` | text |  |
| `retention_days` (optional) | number or null | Its tier: how many days the hot store keeps its messages (none: not known here). |
| `today` | [`PerDay`](#perday) | So far today (UTC): its messages and their bytes, not an average. |
| `types` | list of [`TypeStorage`](#typestorage) | By MSH-9 type (`""`: not HL7 v2), the most bytes first. |

### `KeptPartition`

| Field | Type | |
|---|---|---|
| `archiving` | list of text | Interfaces that archive, with messages in it not archived yet (1.3.1): it waits for them. |
| `kept_for` | list of text | Interfaces that now keep their messages longer, with messages still in it. |
| `partition` | text |  |
| `pending` | number |  |
| `quarantined` | number |  |
| `tier` | number | Its retention tier, in days. |

### `Locked`

An archive's locked segments.

| Field | Type | |
|---|---|---|
| `first_release` | time (RFC 3339) | When the first of them may be deleted (and is, if its windows passed). |
| `last_release` | time (RFC 3339) | When the last may be. |
| `segments` | number |  |

### `PerDay`

| Field | Type | |
|---|---|---|
| `bytes` | number | Their bytes as received, a day. |
| `messages` | number | Messages a day, on average. |

### `RetentionReport`

| Field | Type | |
|---|---|---|
| `changing` | number |  |
| `cold_deletes` | [`ColdDeletes`](#colddeletes) | Objects of purged cold segments (1.3.6) not deleted from their store yet: the cold tier's task deletes them within ten minutes, and tries a failed one again hourly. |
| `held` | [`Held`](#held) | The held area as of the last drop: messages past their retention that someone still needs (pending for a destination, or quarantined and kept until resolved). |
| `interfaces` | list of [`InterfaceRetention`](#interfaceretention) | A page of the interfaces, by name. |
| `kept` | list of [`KeptPartition`](#keptpartition) | Expired partitions kept at the last drop, and why. |
| `last_drop_at` (optional) | time (RFC 3339) or null | When expired partitions were last dropped (hourly). |
| `matched` | number | How many match the filters, on every page. |
| `needs_confirmation` | number | Over all of them: shorter values (or archive windows) waiting for a confirmation, and changes in progress. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `total` | number | Every interface that stores messages here. |

### `StorageReport`

| Field | Type | |
|---|---|---|
| `archives` | list of [`ArchiveStorage`](#archivestorage) | Each archiving interface's archive. |
| `counted_since` (optional) | text or null | The first day counts were kept (the upgrade to 1.3.5); averages use the whole days since. |
| `hot_store` | [`HotStore`](#hotstore) |  |
| `interfaces` | list of [`InterfaceStorage`](#interfacestorage) | Each interface that stored something in the last 28 days, by name. |

### `TypeStorage`

| Field | Type | |
|---|---|---|
| `last_28_days` | [`PerDay`](#perday) |  |
| `last_7_days` | [`PerDay`](#perday) |  |
| `message_type` | text |  |
| `today` | [`PerDay`](#perday) |  |

### `Upcoming`

| Field | Type | |
|---|---|---|
| `archives` | list of [`ArchiveNext`](#archivenext) | What each archive with windows purges in those days. |
| `counted_since` (optional) | text or null | The first day counts were kept (the upgrade to 1.3.5): days before it count nothing. |
| `days` | number | The days looked ahead, today included. |
| `drops` | list of [`DropInfo`](#dropinfo) | The hot store's partitions that drop in those days, soonest first. |

