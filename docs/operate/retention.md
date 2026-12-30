# Retention and storage

How long messages stay, where the space goes, and what an operator does about it, which is
mostly nothing: old messages go by themselves, a partition at a time, with no purge job, no
vacuum to schedule and no slow delete in the middle of the day. The settings are in
[ductus.yaml](../configure/ductus-yaml.md#how-long-messages-are-kept) (the project's default) and
[interface.yaml](../configure/keeping-and-watching.md#how-long-retention-and-quarantined) (one
interface's).

## How it works

- **Three windows**: `1w`, `3w` or `7w` (the default). Each is a set of partitions of the
  message tables, a day each for `1w` and a week each for `3w` and `7w`
  ([nuance](../nuances/retention.md#retention-is-1-3-or-7-weeks-not-any-number-of-days-level-1)).
- **Old messages go by dropping a whole partition** once all of it is older than the window,
  checked hourly. Dropping a partition costs the same whether it held ten messages or ten
  million, and blocks nothing: no row-by-row delete, no table bloat, nothing to vacuum.
- **So a message is kept at least its window**, and gone within a day (`1w`) or a week (`3w`,
  `7w`) after: a `7w` message lives 49 to 56 days
  ([nuance](../nuances/retention.md#messages-are-kept-at-least-their-window-and-gone-within-a-period-after-level-2)).
  Treat the window as "at least".
- **Nothing anyone still needs is deleted.** When a partition expires, its messages still pending
  for a destination, and its quarantined ones (with `quarantined: keep`, the default), move to
  the **held area** first, with their deliveries, and stay in their queue and in the console
  ([nuance](../nuances/retention.md#pending-messages-are-never-purged-past-the-window-theyre-held-level-2)).
  A month of the held area is dropped once it's over and nothing in it is waiting.
- **The audit log is kept apart**, six years by default (`audit.keep`), and trimmed hourly. It says
  what was deleted ([below](#the-record-what-was-deleted-moved-and-locked)).

## Looking at it

```text
$ ductus retention
adt-in                       7w
```

Each interface's retention; when there are any, also changes in progress (with what's left to
move), shorter values waiting for a confirmation (with how many messages they'd delete), and
what the held area keeps, by month and interface. The console's **Retention** page shows the
same. In Prometheus, `ductus_held_messages` (by interface and status) and `ductus_held_bytes`
are counted at each hourly run.

`ductus retention` ends with **what goes in the next 7 days** (1.3.5): each partition the hourly
run drops, on the day it drops, with its size, the messages counted in it per interface, and an
archive still waiting for it; then what each archive's windows purge (payloads and index rows).
The console shows it as the **Upcoming** card on the Retention page. From a development database
(`scripts/demo-retention.sh`), in part:

```text
in the next 7 days:
  2026-12-27 drops messages_t7_20261219 (7-day tier, 2026-12-19 to 2026-12-20): rows not counted yet, 88.0 KB
  2026-12-28 drops messages_t21_20261130 (21-day tier, 2026-11-30 to 2026-12-07): rows not counted yet, 88.0 KB
  2026-12-28 drops messages_t49_20261102 (49-day tier, 2026-11-02 to 2026-11-09): rows not counted yet, 88.0 KB
  (messages counted since 2026-12-23)
```

"Rows not counted yet" is Postgres's estimate before its first analyze of the partition; the
sizes are the catalog's. Nothing is scanned to show it, so it's safe to run any time
([what the counts can't tell](../nuances/retention.md#the-archives-preview-counts-every-message-as-sent-and-sees-400-days-back-level-3)).
`GET /api/v1/retention/upcoming?days=14` looks further (up to 60 days).

**When to act:** held *quarantined* messages growing is a question nobody has answered: look at
them ([resend, correct or dismiss](resend.md)). Held *pending* messages are a destination that's
been down past the window: they'll go when it's back, but the receiver's team should know.

## Changing retention

Change `retention:` in interface.yaml (or ductus.yaml) and deploy.

- **Longer** applies at once: everything not yet dropped is kept to the new window.
- **Shorter** deletes messages, so it **waits for a confirmation**. The engine logs a warning,
  keeps the old value, and `ductus retention` shows how many messages the new one would delete.
  `ductus retention confirm <interface>` (an operator token), or typing the interface's name on
  the Retention page, applies it: finished messages past the new window are deleted in the
  background, the rest move into the new window's partitions
  ([nuance](../nuances/retention.md#shortening-retention-deletes-messages-so-it-needs-a-confirmation-level-2)).
  Confirm on each database the project runs on.
- **One change at a time per interface**: a change works in batches, at most half the time busy
  (8,000 messages took 1 to 1.5 s on a dev machine), and a different value deployed meanwhile
  waits ([nuance](../nuances/retention.md#one-retention-change-at-a-time-per-interface-level-3)). Don't flip
  it back and forth.
- **Shortening frees disk later**, as the old partitions are dropped; to free it now, a DBA can
  `VACUUM FULL` the affected old partitions off-hours
  ([nuance](../nuances/retention.md#shortening-frees-disk-when-partitions-go-not-at-once-level-4)).

**Choose the window** your team looks back over when a problem surfaces: `1w` for busy feeds
nobody looks back on, `7w` where problems show up weeks later (billing, a monthly
reconciliation). Longer than that: [the archive](#the-archive), compressed, for the feeds that need
it, rather than a longer window for everything.

## The archive

An interface with [`archive: true`](../configure/keeping-and-watching.md#longer-archive) (1.3.1)
keeps its messages past its window too, compressed, in the same database: the hot store keeps the
last weeks for the console, resends and the queues; the archive keeps the rest.

- **Written beside the hot store, never in a message's path**: one task per engine archives each
  message once it's 5 minutes old and finished, a segment of about 1 MB of one interface's
  messages at a time, interfaces taking turns, busy at most half the time. A message still pending
  when its turn comes is passed, and archived within about ten minutes of finishing. Nothing is written
  to the messages themselves, and an engine that archives nothing starts no task.
- **4 to 7 times smaller for HL7** (measured: ADT 4.4x, lab results 7.1x, clinical notes 4.1x),
  plus about 200 bytes per message for what it's found by (MRN, control id, type, status, when).
- **Nothing leaves the hot store before the archive has it**: an expired partition waits
  ([nuance](../nuances/retention.md#expired-partitions-wait-for-the-archive-level-2)), so an archive
  that falls behind keeps messages longer, never loses them.
- **One engine per interface's archive**, whichever engine gets to it; any engine on the database
  archives every interface that says so, including one no project runs any more
  ([nuance](../nuances/retention.md#an-interface-removed-with-the-archive-on-is-still-archived-level-3)).
- **Kept as long as you say** (1.3.3): forever with `archive: true`, or for [windows](#the-archives-windows)
  of your choosing, by message type and status; what passed them is deleted once a day. Size the
  disk for what the windows keep
  ([nuance](../nuances/retention.md#the-archive-keeps-what-its-windows-say-forever-by-default-level-1)).
- **Written once**: what a message was received as, and its status then; a quarantined message
  resolved after it was archived still says quarantined there
  ([nuance](../nuances/retention.md#an-archived-message-keeps-the-status-it-had-then-level-3)).
- **Readable without Ductus**: [the format](../reference/archive.md) is written down, and a segment
  is a plain zstd frame.
- **Found and sent again**: [`ductus search`](messages.md#searching) finds archived messages and
  reads them; the official build can queue them again as new messages
  ([replay from the archive](resend.md#replay-from-the-archive), 1.3.7).
- **Evidence for a change**: `ductus replay --baseline v12 --since 2026-03-01 --until 2026-04-01`
  runs an archived month through today's code and an earlier version of it, sends nothing, and says
  what differs ([how](resend.md#replay-a-period-before-a-change), 1.3.7b).

`ductus retention` adds each archiving interface's archive. From `scripts/demo-archive.sh` (which
archives 2 seconds after receipt instead of 5 minutes), once 2,000 messages of history and 500 new
ones were archived:

```text
$ ductus retention
arch                         1w  archived: 2500 messages, 694.8 KB as received in 111.7 KB (6.2x), through now
```

and before, while the archive couldn't run yet (the demo held its cutoff decades back, hence the hours), with the expired partition kept for it:

```text
$ ductus retention
arch                         1w  archived: 0 messages, 0 bytes as received in 0 bytes, through 277777 h ago (catching up, or no engine archives it)

expired partitions kept:
  messages_t7_20261125: not archived yet for arch
```

`through` is how far it has got: about 5 minutes ago while it keeps up, up to an hour more on a
quiet interface (a short segment waits to fill). The console's Retention page shows the same in
its Archive column. In Prometheus:

```text
ductus_archive_messages{interface="arch"} 2500
ductus_archive_bytes{interface="arch",as="received"} 711486
ductus_archive_bytes{interface="arch",as="stored"} 114350
ductus_archive_behind_seconds{interface="arch"} 2
```

**When to act:** `ductus_archive_behind_seconds` over 2 hours (7200) means it isn't keeping up:
the engine log says why (`archive: writing failed`), or no engine runs (the archive runs in the
engines, not on its own). Its expired partitions are kept meanwhile, a day's messages more each
day. `ductus_archive_bytes{as="stored"}` is what to watch for the disk.

### The archive's windows

`archive:` takes windows instead of `true` (1.3.3): how long the archive keeps each message's
**payload** (what was received) and its **index** row (that it came: who, what type, when, its
status, found by MRN or control id). The index window is at least the payload window: an index row
is how a payload is found. A **rule** gives the messages it matches other windows, by message type
(MSH-9, `ADT^A08`, or `ORU^*` for every ORU) and status (`sent`, `filtered`, `quarantined`,
`duplicate`); the first rule a message matches decides, the rest take the interface's own.

```yaml
# interfaces/adt-in/interface.yaml, in part
retention: 3w
archive:
  payloads: 90d            # what was received, for a quarter
  index: 7y                # that it came, for seven years
  rules:
    - { status: filtered, payloads: 0, index: 1y }   # no payload kept, the row for a year
    - { type: "ADT^A08", payloads: 2w }              # updates: two weeks (index: the 7y above)
```

A window is `Nd`, `Nw`, `Nmo` (31 days each), `Ny` (365.25 days each, rounded up: `7y` is 2,557
days), `forever`, or `0` for payloads only (archived without its payload, so the index row still
says it came). Not given: forever. [`ductus.yaml`'s `archive`](../configure/ductus-yaml.md#the-archives-windows)
gives the defaults: an interface with `archive: true` keeps for them, and an interface's own
`rules` replace the defaults' rules (they don't add to them).

**Choose the windows** your obligations name, per kind of message: results and orders for the
years a regulator or a contract says, ADT updates for the weeks someone looks back on them,
filtered messages only as long as someone might ask why they were filtered. `forever` is the
default because a window nobody chose could delete what someone is obliged to keep.

- **Deleted once a day**, in the hourly retention run, under the same lock as
  [database maintenance](database.md) (so only one engine does it), a day of index rows per
  statement, each followed by a pause as long as it took. A segment goes when its newest message
  is past the longest payload window among its messages (each payload window gets its own segments,
  so that's rarely longer than its own); an index row when it's past its own index window; a whole
  month's tables, at once and without a delete, when every interface in it is past its longest
  index window ([nuance](../nuances/retention.md#archived-messages-go-within-a-day-of-their-window-a-month-whole-later-level-3)).
- **Shorter windows wait for a confirmation**, like a shorter retention: they'd delete what's
  archived sooner, so the engine applies them only after `ductus retention confirm <interface>`
  (or the console's Confirm), and deletes nothing from that interface's archive meanwhile. Longer
  windows apply at once, and so does anything on an archive that holds nothing yet
  ([nuance](../nuances/retention.md#shorter-archive-windows-need-a-confirmation-level-2)).
- **Written to their windows**: a message already past its index window when the archive reaches
  it (turned on for an interface with weeks of history) isn't archived; one past its payload window
  is archived without its payload
  ([nuance](../nuances/retention.md#a-message-already-past-its-window-isnt-archived-level-3)).
- **Each change is in the audit log** as `retention.change`, with `detail.archive`: the windows
  `from` and `to`, and `waiting` when they wait.

From `scripts/demo-archive.sh`: the interface had archived 2,000 messages 30 days old and 500 new
ones, kept forever, and its interface.yaml was changed to `archive: { payloads: 10d, index: 20d }`.
Before the deploy, `ductus validate` against the database (and so `ductus release check`) said they
would wait (DUC312):

```text
$ ductus validate --database-url "$DUCTUS_DATABASE_URL"
⚠ arch: archive windows payloads 10d, index 20d would delete sooner than the payloads forever, index forever applied: they wait for `ductus retention confirm arch` (nothing is deleted from its archive meanwhile)
```

Deployed, the engine log said:

```text
WARN archive: shorter windows not applied: they delete archived messages sooner, so they need a confirmation (`ductus retention confirm arch`); nothing is deleted from its archive meanwhile interface=arch applied=forever configured=payloads 10d, index 20d
```

```text
$ ductus retention
arch                         1w  archived: 2500 messages, 694.8 KB as received in 111.5 KB (6.2x), through now; configured payloads 10d, index 20d: needs `ductus retention confirm`
$ ductus retention confirm arch
confirmed: arch                         1w  archived: 2500 messages, 694.8 KB as received in 111.5 KB (6.2x), through now; kept: payloads 10d, index 20d
```

The purge ran at once. The history's month was over and 20 days past, so its tables were dropped
whole:

```text
INFO archive: what passed its windows deleted interface=arch months=archive_index_202611 index_rows=0 segments=0 stored_bytes=0 took=38.530018ms
$ ductus retention
arch                         1w  archived: 500 messages, 75.7 KB as received in 2.3 KB (32.5x), through now; kept: payloads 10d, index 20d
```

(`gen`'s 500 messages are near copies of each other, hence 32.5x; real feeds compress 4 to 7
times.) `months` names each month dropped whole by its index table (its segments' table went with
it); `index_rows`, `segments` and `stored_bytes` count what was deleted row by row.

### The cold tier

The **cold tier** (1.3.6, the official build) moves an archive's older segments out of Postgres
to an object store: S3 or an S3-compatible store (MinIO, Wasabi, Ceph), Azure Blob Storage, or a
folder (a mounted NAS share). The index stays in Postgres, so every search still finds every
message; reading one that moved fetches its segment from the store. Configured with
`archive: { cold: { after: 90d, store: offsite } }` and ductus.yaml's
[`cold_stores`](../configure/ductus-yaml.md#the-cold-tiers-stores).

- **Moved beside everything else**: one task per engine moves its interfaces' segments whose newest
  message is older than `after`, oldest first, busy at most half the time; caught up, it looks
  again every ten minutes. An engine with no `cold_stores` starts no task.
- **Never lost on the way**: each segment is written to the store, read back and compared before
  its row says it moved; a move cut off anywhere leaves it readable where it was. A store that
  can't be reached leaves segments in Postgres, said in the log, and tried again ten minutes later.
- **The same bytes**: an object is exactly what the row held, one zstd frame, at
  `<interface>/<yyyy-mm>/<segment id>.dseg`: readable with the store's own tools and the plain
  `zstd` tool ([the format](../reference/archive.md#a-segment-format-2-in-the-cold-tier)).
- **Purged as before**: the archive's windows delete a cold segment's row and queue its object for
  deletion in the same transaction; the task deletes it within ten minutes, and keeps trying hourly
  if the store refuses (`ductus retention` and the Retention page list what waits).
- **Only once every engine is 1.3.6 or later**, so an older engine's purge never leaves objects
  behind ([nuance](../nuances/retention.md#segments-move-to-the-cold-tier-only-while-every-engine-on-the-database-is-136-or-later-level-3)).
- **Postgres gives the disk back at its next compaction** in `database.window`, not as segments
  move ([nuance](../nuances/retention.md#moving-to-the-cold-tier-frees-postgress-disk-at-the-next-compaction-level-4)).
- **In production it needs a license that includes `cold`**; without one, segments stay in
  Postgres and the log says why. Reading cold segments is never refused.

What it looks like, from the official build's end-to-end demo (`scripts/demo-cold.sh`: 6,000 ADT
messages 40 days old in each of two interfaces, one moving to S3, one to a folder):

```console
$ ductus retention
cold-nas                     7w  archived: 6000 messages, 1.3 MB as received in 373.6 KB (3.4x), through now; cold tier: 2 of 2 segments, 373.6 KB (after 1d to nas)
cold-s3                      7w  archived: 6000 messages, 1.3 MB as received in 373.6 KB (3.4x), through now; cold tier: 2 of 2 segments, 373.6 KB (after 1d to offsite)
```

An engine older than 1.3.6 on the same database holds the moves, and the log says so once:

```text
segments stay in Postgres while an engine older than 1.3.6 runs on this database (old-host (1.3.5)): its purge would leave their objects behind. Upgrade it, and they move
```

A read while the store is down answers 503 with the store, segment and object; the store's own
reason (which can name an internal host) is in the log under the reference. The rest of the
archive still reads, and the segment reads again once the store answers:

```json
{"error":"cold store `offsite` can't be read now (archive segment 2229, object `cold-s3/2026-11/2229.dseg`): its log says why (look for reference=663a446579c29); the segment reads again once the store answers"}
```

S3-compatible stores are retried for a few seconds first (about 3 s against a store that refuses
connections), so such a read is slow to fail, not quick.

How fast, measured against stores on the same machine (200 objects of 200 KB): S3 (SeaweedFS)
writes in 4.2 ms and reads in 1.7 ms, Azure Blob (Azurite) 7.8 ms and 2.2 ms, a folder on a local
disk 0.2 ms and 0.1 ms. A home NAS over the network (an SMB share, mounted in WSL) takes 52 ms and
37 ms: about 90 seconds of moving for a thousand segments. A segment holds up to 1 MB compressed (a few thousand ADT messages), so
an interface receiving a million messages a day makes a few hundred to a thousand segments a day:
at most about 5 seconds of moving a day. A store across a network adds its round trips to each
(at 100 ms a write, under 2 minutes a day).

**When to act:** a `cold tier: moving segments failed` warning that repeats means the store
can't be written (its credentials, its network, a share not mounted): segments wait in Postgres
meanwhile, so the database keeps growing as if the tier were off. Objects waiting to be deleted
for more than a day mean the store refuses deletes (its permissions) or an engine
lacks the store: the Retention page's card gives the last reason.

### Locked archives (WORM)

`archive: { cold: { after: 90d, store: offsite, lock: 7y } }` (1.3.8, the official build) keeps each
segment's object from being changed or deleted until its newest message is 7 years old: write once,
read many. **The store holds the lock, not Ductus**: S3 Object Lock in compliance mode, or Azure's
locked immutability policy. Neither Ductus, nor the bucket's administrator, nor the account's owner
can delete the object or shorten its date.

**When to use it:** a regulation, contract or auditor asks for records that can't be altered or
deleted. **When not to:** to keep messages long, `payloads: 7y` is enough, and you can still change
your mind. A lock can't be taken back, and its storage is paid for until its date
([nuance](../nuances/retention.md#a-lock-cant-be-undone-by-anyone-level-2)).

**Set up the store first:**

| Store | What it needs | Permissions besides reading, writing and deleting |
|---|---|---|
| S3, S3-compatible | a bucket with **Object Lock** on (it turns versioning on) | `s3:PutObjectRetention`, `s3:GetObjectRetention`, `s3:GetObjectVersion`, `s3:DeleteObjectVersion` |
| Azure Blob Storage | blob versioning on the account, and **version-level immutability** on the container | the account's key, or the role Storage Blob Data Owner (setting a policy, deleting a version) |
| `folder` | can't lock: `ductus validate` refuses `lock` with it | |

- **Checked, not assumed**: each object is written, read back and compared, locked, and its lock read
  back, before its row says it moved. A store that accepts the lock and doesn't hold it (some
  emulators and S3-compatible stores do) moves nothing: the segments stay in Postgres and the log
  says why.
- **Until its date, Ductus leaves it alone**: the daily purge passes over a locked segment, its index
  rows and its month, even after a window is shortened or `lock` removed. The first purge after the
  date deletes what its windows would have.
- **Turned on later, it locks what already moved** to that store too, once. Made longer, it extends
  the locks there are; made shorter or removed, it changes only what moves from then on.
- **`payloads` at least as long as `lock`** (a rule's too): `ductus validate` refuses a window that
  would ask for a delete the store must refuse.
- **Only once every engine is 1.3.8 or later**, as an older one's purge doesn't know to leave them
  ([nuance](../nuances/retention.md#segments-are-locked-only-while-every-engine-on-the-database-is-138-or-later-level-3)).
- **Read and deleted by version**: a message whose object someone deleted by hand in the bucket still
  reads, and a purge frees the bytes instead of hiding them
  ([nuance](../nuances/retention.md#deleting-a-cold-object-by-hand-may-only-hide-it-level-3)).
- **The index isn't locked**: which message, when, whose, and its status stay in Postgres, whose
  owner can change them. The messages themselves are in the locked objects
  ([nuance](../nuances/retention.md#a-lock-covers-the-messages-not-their-index-level-4)).

**Try it first** with a bucket of its own and the shortest settings, `cold: { after: 1d, store: trial,
lock: 2d }`: what goes wrong there is over in two days.

What it looks like, from the official build's end-to-end demo (`scripts/demo-worm.sh`: a real Object
Lock bucket, with a lock of seconds that `ductus retention` shows the end of):

```console
$ ductus retention
worm-a                       7w  archived: 3200 messages, 351.3 KB as received in 27.4 KB (12.8x), through now; cold tier: 3 of 3 segments, 27.4 KB (after 1d to locked, locked for 45d); 3 locked, the first until 2026-12-29 18:57, the last until 2026-12-29 18:57
```

Deleting that object's version in the bucket itself answers `403`. In a bucket without Object Lock,
nothing moves, and the log says so every ten minutes:

```text
store `plain` keeps no versions, so it can't lock worm-b/2026-11/3568.dseg: turn on Object Lock for the S3 bucket, or version-level immutability for the Azure container (`archive.cold.lock` needs one of them)
```

How fast: a lock adds four small requests to a segment's move (is it there already, is it held
already, lock it, read the lock back), each about a round trip to the store.

A bucket with a default retention of its own longer than `lock` keeps it: the longer date is the one
Ductus records and waits for.

**When to act:** `accepted the lock … but doesn't hold it` means the store can't be trusted for this,
or the engine's key may not read locks (`s3:GetObjectRetention`): fix the permission, or use another
store. An object that must go before its date can't: the account would have to be closed.

## The record: what was deleted, moved and locked

"What became of this interface's messages from March?" is answered from the
[audit log](../reference/audit.md) (1.3.9), which outlives them:

```text
$ ductus audit export --action retention,archive --interface adt-in --since 2026-12-01
```

(or the Audit page, "Retention and deletions (all)", with the interface's name; needs the `audit`
permission there). The engine writes:

| action | a row for |
|---|---|
| `retention.purge` | each partition dropped, each archive month dropped, each interface's daily archive purge, and the messages a shortened retention deleted: how many, from when to when, how many bytes, and why |
| `archive.move` | what moved to the cold tier: at most one row a day per interface and store |
| `archive.lock` | segments locked after they had moved |
| `archive.object_delete` | purged segments' objects deleted from their store |
| `archive.replay` | archived messages queued again, and who asked |
| `retention.change` | the engine applying a new retention, new archive windows, the archive turned on or off, `archive.cold` (its `lock` too) or `quarantined` changed: from what, to what |
| `retention.confirm` | who confirmed a shorter one |

From `scripts/demo-retention.sh`, two rows' `detail`: a week's partition dropped, then an interface
shortened from 7 to 3 weeks (`messages_estimate` is `null` there: the partition was minutes old and
Postgres had never counted it):

```json
{"why":"past its 49 days","from":"2026-08-31T00:00:00+00:00","to":"2026-09-07T00:00:00+00:00","interfaces":["adt"],"archived":[],"messages_estimate":null,"bytes":548864}
{"why":"a shorter retention","messages":2000,"oldest":"2026-11-25T10:00:01+00:00","newest":"2026-11-25T10:33:20+00:00","since":"2026-12-30T03:48:22.868658+00:00"}
```

- **A partition holds many interfaces' messages**, so its row names them all (`detail.interfaces`),
  and which of them archive (`detail.archived`: a copy is, or was, in the archive). Filtering by
  one interface finds those rows too.
- **Counts are exact except a hot partition's** (`detail.messages_estimate`): Postgres's own
  estimate, since counting would read the whole partition right before it's dropped
  ([nuance](../nuances/retention.md#a-dropped-partitions-message-count-is-an-estimate-level-3)).
- **Nothing deleted goes unsaid.** A dropped table's row is written in the transaction that drops
  it; the rest is counted in the transaction that deletes, so an engine that's killed halfway says
  it after its next start.
- **For an auditor**, ship the log to a SIEM as it grows (`--since`): someone who can write to the
  database can change its audit log, and can't change that copy.

## How much space

Roughly: **messages a day × their average size × the days kept**, plus a small row per
destination per message, the indexes, outputs kept with `save_output` (about 1.15 GB per million
deliveries, measured), and whatever is held. A 7w window keeps up to 56 days, so size for that.
An engine that receives over a [Ductus link](../configure/link.md) also keeps about 200 bytes per
message received that way, for as long as the longest retention of its link interfaces (16 GB
for 50 messages a second kept 3 weeks; [the details](../nuances/link.md#the-receiving-engine-keeps-each-messages-link-id-as-long-as-the-messages-level-4)).

An interface with [the archive](#the-archive) adds, for every message from when it was turned on,
its compressed size plus about 200 bytes (about 530 bytes for a typical ADT message, 1.9 KB for a
long clinical note), kept as long as [its windows](#the-archives-windows) say; `ductus_archive_bytes` counts it as it's written.

#### Seven years of archive, measured

What an archive costs once it's old (1.3.10, `scripts/bench-years.sh`): 51 million messages of two
interfaces over 85 months, 600,000 a month (20,000 a day), Postgres 18 with its default settings on
the same 8-core machine as the engine, on an SSD.

| | Measured |
|---|---|
| On disk | 9.7 GB for the index rows, 0.4 GB for the segments. **The messages were small** (150 bytes); of typical ADT messages the segments would take about 17 GB |
| Search by MRN, any date | half within 21 ms and the slowest of 100 in 162 ms with nothing in memory; 14 and 26 ms the second time |
| By MRN within a month's dates | 11 and 145 ms; then 5 and 12 ms |
| By control id, any date | 34 and 104 ms; then 6 and 11 ms |
| By a text no message has, over 31 days | 7 s: a scan of 620,000 messages |
| The engine's start | 0.2 to 0.35 s |
| The Retention and Storage pages' data | under 15 ms; Database health's 0.14 s |
| An idle engine's own queries | 0.1 s of database time a minute |
| A window shortened from forever to 2 years, the months only that interface still used | 59 months dropped whole in 6 s; messages arriving meanwhile waited at most 9 ms for their acknowledgement |
| One interface's six years deleted from months it shares with a longer window | 10.9 million rows in under 3 minutes, once; messages arriving meanwhile waited at most 114 ms |

A site ten times busier has ten times the rows: the searches stay lookups in each month's
index, the scans and the deletes take ten times as long.

**Give interfaces the same index window where you can.** A month every interface is done with is
dropped whole, which leaves nothing to clean up. An interface with a shorter index window than its
neighbours has its rows deleted from the months they share, a day's worth each day, and Postgres's
autovacuum goes over those months afterwards (paced, as always; the space is used again only within
that month, and comes back to the disk when the month drops). That's fine as a daily routine. A window
shortened by years on a busy archive deletes those years at once: confirm it in a quiet hour.

Measure it on your own traffic after a week rather than estimating for long. **`ductus storage`**
(1.3.5; the console's **Storage** page under Reports) gives each interface's messages and bytes a
day, by message type (today so far, and the last 7 and 28 days' averages), the hot store on disk
and the size it settles at once each interface holds its retention's days at that rate, and each
archive's size now and in 30, 90 and 365 days. From the demo, after 2,000 ADT messages today and
a day of 6,000 three days ago:

```text
$ ductus storage
counted since 2026-12-23
adt: today 2000, 296.8 KB; last 7 days 2000/day, 296.9 KB/day; last 28 days 2000/day, 296.9 KB/day, kept 21 days; hot store at this rate 6.1 MB
  ADT^A08          today 2000, 296.8 KB; 2000/day, 296.9 KB/day; 2000/day, 296.9 KB/day
hot store: 8.9 MB on disk (what a message takes on disk is known from 2027-01-13); at the last 7 days' rate it settles at 6.1 MB as received, more on disk
```

It reads counts the engine keeps as it stores (a few hundred rows a day, `message_days`), so they
start at the upgrade to 1.3.5, and what a message takes *on disk* (its deliveries, indexes and
Postgres's overhead, against its size as received) is known once every interface's whole
retention has been counted: until then the forecast is as received, which is less
([nuance](../nuances/retention.md#storage-counts-start-at-the-upgrade-to-135-and-are-about-level-2)).
`--json` gives every field.

**When to act:** a hot store settling near the disk's size is the time to shorten a busy
interface's retention or add disk, before it's full; an archive growing faster than planned, to
give it [windows](#the-archives-windows).

Or ask the database:

```sql
-- psql: the whole database, then the message tables by window (t7 = 1w, t21 = 3w, t49 = 7w)
SELECT pg_size_pretty(pg_database_size(current_database()));
SELECT substring(relname from '^(?:messages|deliveries)_(t\d+|held)_') AS tier,
       pg_size_pretty(sum(pg_total_relation_size(oid))) AS size
FROM pg_class
WHERE relkind = 'r' AND relname ~ '^(messages|deliveries)_(t\d+|held)_\d+$'
GROUP BY 1 ORDER BY 1;
```

On a development database it printed:

```text
 tier |  size
------+---------
 held | 8888 kB
 t21  | 54 MB
 t49  | 19 MB
 t7   | 832 kB
```

Space comes back as partitions are dropped, a day or a week at a time; between drops the database
grows by about a day's worth. Leave the disk room for the largest window's worth plus a held
backlog (a receiver down for a week keeps a week of its messages longer).

[Sizing the database](../install/postgres.md#sizing) has the rest: the commit time that decides
the speed, and keeping long queries off the message tables.

## What's not there

- **No per-day windows** (30 days, 90 days): only the three, for the reason above.
- **No legal hold** on a single patient's messages: if one is needed, copy them out (the
  [schema](../schema.md) describes the tables) before their partition goes.
