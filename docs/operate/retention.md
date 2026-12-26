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
- **The audit log is kept apart**, six years by default (`audit.keep`), and trimmed hourly.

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
  message once it's 5 minutes old and finished (pending ones once they're delivered), a segment of
  about 1 MB of one interface's messages at a time, busy at most half the time. Nothing is written
  to the messages themselves, and an engine that archives nothing starts no task.
- **4 to 7 times smaller for HL7** (measured: ADT 4.4x, lab results 7.1x, clinical notes 4.1x),
  plus about 164 bytes per message for what it's found by (MRN, control id, type, status, when).
- **Nothing leaves the hot store before the archive has it**: an expired partition waits
  ([nuance](../nuances/retention.md#expired-partitions-wait-for-the-archive-level-2)), so an archive
  that falls behind keeps messages longer, never loses them.
- **One engine per interface's archive**, whichever engine gets to it; any engine on the database
  archives every interface that says so, including one no project runs any more
  ([nuance](../nuances/retention.md#an-interface-removed-with-the-archive-on-is-still-archived-level-3)).
- **Kept until a later 1.3 release** adds windows for it: size the disk for all of it
  ([nuance](../nuances/retention.md#the-archive-keeps-everything-for-now-so-size-the-disk-for-it-level-1)).
- **Written once**: what a message was received as, and its status then; a quarantined message
  resolved after it was archived still says quarantined there
  ([nuance](../nuances/retention.md#an-archived-message-keeps-the-status-it-had-then-level-3)).
- **Readable without Ductus**: [the format](../reference/archive.md) is written down, and a segment
  is a plain zstd frame.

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

## How much space

Roughly: **messages a day × their average size × the days kept**, plus a small row per
destination per message, the indexes, outputs kept with `save_output` (about 1.15 GB per million
deliveries, measured), and whatever is held. A 7w window keeps up to 56 days, so size for that.
An engine that receives over a [Ductus link](../configure/link.md) also keeps about 200 bytes per
message received that way, for as long as the longest retention of its link interfaces (16 GB
for 50 messages a second kept 3 weeks; [the details](../nuances/link.md#the-receiving-engine-keeps-each-messages-link-id-as-long-as-the-messages-level-4)).

An interface with [the archive](#the-archive) adds, for every message from when it was turned on,
its compressed size plus about 164 bytes (about 500 bytes for a typical ADT message, 1.9 KB for a
long clinical note), kept until its windows come (a later 1.3 release); `ductus_archive_bytes` counts it as it's written.

Measure it on your own traffic after a week rather than estimating for long:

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

- **No search of the archive yet**, and no windows for it (both in later 1.3 releases): until then, read it
  as [its format](../reference/archive.md) says, and size the disk for all of it.
- **No per-day windows** (30 days, 90 days): only the three, for the reason above.
- **No legal hold** on a single patient's messages: if one is needed, copy them out (the
  [schema](../schema.md) describes the tables) before their partition goes.
