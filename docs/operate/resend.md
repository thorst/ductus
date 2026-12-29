# Resend, replay and correct

Six things can be done with messages that have already been handled, from the message's page in
the console, the Quarantine page (many at once), a destination's card (a period), the CLI or the API. Each is an operator's action,
recorded in the audit log with who, when and the reason. A fifth, `ductus replay`, is different:
it runs a period's messages through code to *compare*, and sends nothing.

| Action | On | Does | Use it when |
|---|---|---|---|
| **Resend** | a quarantined delivery | sends the same message to that destination again | you fixed the cause: the receiver, the code, a code table |
| **Replay** | a sent or filtered delivery | sends the same message to that destination again | a receiver lost what it got, or a destination was filtering wrongly |
| **Edit and resend** | a quarantined message | sends a corrected copy; the original's quarantined deliveries are marked replaced | the message itself is wrong and the sender can't send it again |
| **Resend a period** | one destination, a period (maybe one key) | sends again what it quarantined, what it didn't get, or everything | a receiver was down or lost a day; a destination was added and needs what came before |
| **Replay from the archive** | archived messages past the hot window (the official build) | queues them again as new messages, to their interface or another one | a receiver lost a month that's gone from the hot store; a new feed needs a year's history |
| **Dismiss** | a quarantined delivery | takes it out of the quarantine without sending, with a reason | nobody should get it: a test message, a duplicate already handled by hand |

## Resend

After fixing what made a destination quarantine a message, send it again:

```text
$ curl -s -X POST -H "Authorization: Bearer $DUCTUS_API_TOKEN" -H "X-Ductus: 1" \
    -H "content-type: application/json" -d '{"reason":"lab says fixed"}' \
    http://127.0.0.1:7700/api/v1/messages/2/resend
{"id":2,"interface":"adt-in","destinations":[{"destination":"lab","previous_status":"quarantined","previous_attempts":0,"previous_error":"rejected (AR): rejected by the receiver"}]}
```

- **The same message goes again, in place**: first in its lane, not behind everything that came
  since, and with the same id, so a receiver that dedupes still recognizes it
  ([nuance](../nuances/resend.md#resend-sends-a-message-again-in-place-first-in-its-lane-not-last-level-2)).
  It runs the destination's code **as deployed now**: a fixed mapping or code table applies.
- **Without `destinations`** it resends to every destination that quarantined it; the others
  aren't touched.
- **Fix first, then resend.** Resending a message the receiver still refuses quarantines it again
  (the probe above did: the lab still answered AR). The history shows each try.
- **Many at once**: select them on the Quarantine page, or `POST /api/v1/messages/resend` with
  their ids, in one transaction.

## Replay

The same call naming a destination whose delivery was *sent* (or filtered) sends it again:

```text
$ curl -s -X POST -H "Authorization: Bearer $DUCTUS_API_TOKEN" -H "X-Ductus: 1" \
    -H "content-type: application/json" \
    -d '{"destinations":["lab"],"reason":"lab lost it in their upgrade"}' \
    http://127.0.0.1:7700/api/v1/messages/3/resend
{"id":3,"interface":"adt-in","destinations":[{"destination":"lab","previous_status":"sent","previous_attempts":0,"previous_error":null}]}
```

The receiver gets a message it already had: tell them, or be sure they dedupe on MSH-10 (or the
id your code sends). A replay is the same message, not a new one
([nuance](../nuances/resend.md#a-replay-is-the-same-message-an-edited-copy-is-a-new-one-level-3)).

## Resend a period to one destination

When a receiver lost a day, came back from a long outage, or a destination was added and should
get what arrived before it, send a period again to that one destination:

```text
$ ductus resend resend-adt archive --since 2026-12-15T04:22:00Z --missing --dry-run
`resend-adt` destination `archive`: 100 messages to send again (missing), received 2026-12-14 23:22 to 2026-12-14 23:22: 100 with no delivery
nothing sent (--dry-run)
$ ductus resend resend-adt archive --since 2026-12-15T04:22:00Z --missing --reason "backfill the new archive"
`resend-adt` destination `archive`: 100 messages to send again (missing), received 2026-12-14 23:22 to 2026-12-14 23:22: 100 with no delivery
sent 100 messages again: each goes ahead of what waits in its lane (100 with no delivery)
```

- **Which deliveries**: `--quarantined` (the default: what the destination quarantined),
  `--missing` (everything it didn't get: quarantined, filtered, and messages that have **no
  delivery** for it because it was added after them) or `--all` (sent ones too: the receiver lost
  what it got, so it gets messages it already had). Deliveries still waiting, and the ones a [key
  pause](../nuances/destinations.md#pausing-one-key-that-patient-waits-in-order-and-everyone-else-goes-on-level-3)
  holds, are never touched: they'll be sent anyway. Duplicates are never sent.
- **The period**: `--since` is a duration back from `--until` (`24h`, `7d`) or a time
  (`2026-12-14T02:00:00Z`); `--until` is a time, default now. `--key K` narrows it to one ordering
  key (one patient), which needs a token with the `payloads` permission.
- **It counts first**: the CLI always prints what would go, by what each delivery was; `--dry-run`
  stops there. In the console, a destination's card has **Resend a period**: choose the period,
  which, maybe a key, then **Preview** before **Resend**.
- **Each message goes again in place**, as a resend: same id, first in its key's lane, through the
  destination's code **as deployed now**. So a filtered message is filtered again unless the
  code or its `when:` changed, which is what makes `--missing` safe to run after fixing a filter.
  A backfill arrives in its original order, key by key.
- **New messages to that destination wait until it's through**, and other destinations go on
  ([nuance](../nuances/resend.md#a-period-resend-goes-ahead-of-the-destinations-new-messages-until-its-through-level-3)).
  At most 100,000 messages per resend: a longer period is refused with its count; split it with
  `--until`.
- **The API**: `POST /api/v1/interfaces/{name}/destinations/{destination}/resend` with `since`,
  `until`, `which`, `key`, `dry_run` and `reason`
  ([reference](../reference/api/messages.md)).

It leaves one audit row for the whole request (`destination.resend`, with what was asked and what
was done) and a row per message in its **History**, like any resend. Run it again with the same
period and it sends what's still missing, nothing twice
([nuance](../nuances/resend.md#a-period-resend-is-done-in-batches-not-all-or-nothing-level-3)).

## Replay from the archive

A period resend works while the messages are in the hot store. Once their partitions drop (past
`retention`), an interface with [the archive](retention.md#the-archive) still has them, and the
official build can queue them again: when a receiver lost a month, or a new feed needs a year of
history.

From the official build's demo (`scripts/demo-replay.sh`: 2,000 ADT messages 40 days old, archived,
moved to the cold tier and gone from the hot store), one patient's history replayed into another
interface, a new feed's backfill:

```text
$ ductus archive replay replay-from --from 2026-11-13 --to 2026-11-23 --dry-run
2000 archived messages to replay into `replay-from` (destination `lab`), 2000 found, received 2026-11-18 03:00 to 2026-11-18 03:33
nothing queued (--dry-run)
$ ductus archive replay replay-from --from 2026-11-13 --to 2026-11-23 --key 2000007 --to-interface replay-to --reason "backfill the new feed"
67 archived messages to replay into `replay-to` (destination `backfill`), 67 found, received 2026-11-18 03:00 to 2026-11-18 03:33
queued 67 new messages (ids 8409709 to 8409775) into `replay-to`, at the back of their lanes
$ ductus archive replay replay-from --from 2026-11-13 --to 2026-11-23 --key 2000007 --to-interface replay-to --skip-replayed --reason "again"
0 archived messages to replay into `replay-to` (destination `backfill`), 67 found
  left out: 67 replayed before (--skip-replayed)
nothing to replay
```

Each copy's page (`GET /api/v1/messages/{id}`) says where it came from:
`"replayed_from":{"interface":"replay-from","id":8407715,"received_at":"2026-11-18T08:00:07Z","at":"2026-12-28T14:51:27.733098Z","audit_id":32266}`.
Messages still in the hot store are left out and counted ("left out: 20 still in the hot
store"), and in production without the license the replay is refused in words; the count still
works.

- **New messages, not the originals again**: each gets a new id, goes to the back of its lane,
  and runs through the destinations' code **as deployed now**. Its page says which archived
  message it came from. It's never deduplicated: running the same replay twice sends twice,
  which `--skip-replayed` prevents
  ([nuance](../nuances/resend.md#a-replay-from-the-archive-is-a-new-message-and-running-it-twice-sends-twice-level-3)).
- **Which messages**: an interface's, received in `--from` to `--to` (a date or a time), narrowed
  with `--key`, `--control-id`, `--type` and `--status` as [`ductus search`](messages.md#searching) does by
  the index. Content search isn't one of them: a scan can't be counted ahead.
- **Where to**: the same interface and all its destinations by default; `--destination` (repeat
  it) for some, `--to-interface` for another interface, whose code and keys then apply
  ([nuance](../nuances/resend.md#a-replay-into-another-interface-runs-that-interfaces-code-and-keys-level-3)).
- **Left out and counted**: messages still in the hot store (resend those in place:
  [nuance](../nuances/resend.md#messages-still-in-the-hot-store-arent-replayed-from-the-archive-level-2)),
  messages past their archive payload window (only their index is kept), and with
  `--skip-replayed` those replayed before.
- **It counts first**: the CLI always prints what would go; `--dry-run` stops there. At most
  100,000 messages a replay: split a longer period with `--from` and `--to`. They're queued
  1,000 at a time, each batch its own transaction, in the order they arrived; a segment in the
  [cold tier](retention.md#the-cold-tier) is fetched once for all its messages.
- **Who may**: an operator whose token has the `payloads` permission; a reason is required, and
  the replay is one `archive.replay` row in the audit log. In production the license needs
  `replay`; counting is never refused. The API: `POST /api/v1/archive/replay` (the official
  build's), with the same fields and `dry_run`.
- **In the console**: **Replay from the archive**, under Reports (the official build): the
  filters, **Preview**, then **Replay** with a reason. It leaves out messages replayed before
  unless you clear that box (the CLI and API send them again unless asked not to).

## Edit and resend

When the message is wrong (an MRN mistyped at registration, a segment the receiver can't take)
and the sender can't send a corrected one, correct a copy:

```text
$ curl -s -X POST -H "Authorization: Bearer $DUCTUS_API_TOKEN" -H "X-Ductus: 1" \
    -H "content-type: application/json" \
    -d '{"payload":"MSH|^~\\&|EHR|HOSP|LAB|HOSP|20261031120000||ADT^A08|QFIXED|P|2.5\rPID|1||777001^^^HOSP^MR||SMITH^ANNA\r","reason":"MRN corrected from the EHR"}' \
    http://127.0.0.1:7700/api/v1/messages/2/edit
{"id":3,"original":2,"interface":"adt-in","destinations":["lab"],"replaced":["lab"]}
```

- **The copy is a new message** (id 3 here) going to the destinations that quarantined the
  original (or the ones you name), through their code, as if it had just arrived. The original
  stays exactly as received, and its quarantined deliveries become "replaced" (filtered), each
  pointing at the copy.
- **In the console**, **Edit and resend** opens the payload in an editor, with the destinations
  to send to.
- **A message still pending can't be edited** (it's being retried): wait until it's quarantined,
  or set `retry.max_attempts` on that destination so it gets there
  ([nuance](../nuances/resend.md#a-message-still-pending-cant-be-replaced-yet-level-3)).
- Fix the source too: tell the sending system's team, or the same mistake comes back tomorrow.

## Dismiss

```text
$ curl -s -X POST -H "Authorization: Bearer $DUCTUS_API_TOKEN" -H "X-Ductus: 1" \
    -H "content-type: application/json" -d '{"reason":"test message sent by mistake"}' \
    http://127.0.0.1:7700/api/v1/messages/1/dismiss
{"dismissed":[{"id":1,"interface":"adt-in","destinations":[{"destination":"lab","previous_status":"quarantined","previous_attempts":0,"previous_error":"rejected (AR): rejected by the receiver"}]}],"skipped":[]}
```

A dismissed delivery leaves the quarantine (the destination's error state clears) and becomes
filtered, "dismissed by NAME: reason". **Nothing is deleted**: the message and its history stay
for the retention window ([nuance](../nuances/people.md#dismissing-a-quarantined-message-is-not-deleting-it-level-2)).
A reason is required. Dismiss what nobody should get; don't dismiss what you just haven't had
time for: an error that stays visible is the reminder.

## What each leaves in the audit log

```text
$ ductus audit export --since 2026-10-31 --action message
5 entries
{"id":3,…,"actor":"ops-probe2","via":"token","ip":"127.0.0.1","action":"message.payload.read","subject":null,"interface":"adt-in","message":2,"outcome":"ok","detail":null}
{"id":4,…,"action":"message.resend","interface":"adt-in","message":2,"outcome":"ok","detail":{"reason":"lab says fixed","messages":[2],"deliveries":1,"destinations":["adt-in/lab"]}}
{"id":5,…,"action":"message.edit","interface":"adt-in","message":2,"outcome":"ok","detail":{"copy":3,"reason":"MRN corrected from the EHR","messages":[2],"destinations":["adt-in/lab"]}}
{"id":6,…,"action":"message.dismiss","interface":"adt-in","message":1,"outcome":"ok","detail":{"reason":"test message sent by mistake","messages":[1],"deliveries":1,"destinations":["adt-in/lab"]}}
{"id":7,…,"action":"message.replay","interface":"adt-in","message":3,"outcome":"ok","detail":{"reason":"lab lost it in their upgrade","messages":[3],"deliveries":1,"destinations":["adt-in/lab"]}}
```

A resend of quarantined deliveries is `message.resend`, a replay of sent ones
`message.replay`, a period sent again to one destination `destination.resend` (one row for the
request, however many messages). Each message's page shows the same as its **History**.

## Replay a period before a change

`ductus replay` answers a different question: *what would this change do to real traffic?* It
runs a period's stored messages through the code in front of it (a new version, a changed
mapping) and compares what each destination's code decides (sent and what, filtered,
quarantined) with what was recorded, with kept outputs, and with the installed version run beside
it. **It sends nothing and writes nothing**: a read-only login, or a replica, is enough.

```text
$ ductus replay --since 1h
adt-in: 300 message(s) replayed in 0.1 s
ductus replay: version 0.9.0 against the record and kept outputs, 2026-12-08 17:05 to 2026-12-08 18:05 UTC, environment dev (nothing was sent)
note: no installed version found (/usr/bin/ductus): outputs compared with kept outputs only; name a binary with --against

adt-in: 300 message(s) in 0.1 s
  ✓ archive: 300 compared, 300 same decision (outputs not compared)
  ✓ lab: 300 compared, 300 same decision (outputs not compared)

300 message(s), 600 comparison(s): 0 identical, 600 same decision (outputs not compared), 0 different, 0 drift, 0 not comparable, 0 waiting (0.2 s)
⚠ outputs not compared: 600 comparison(s) matched by decision only (both sent), not by what was sent, because no version ran beside this one and no destination keeps its outputs; to compare outputs, run it on the server, where the installed version runs beside it, or name the installed binary with --against PATH
```

That lab had no installed version and kept no outputs, so it could only say each message was
still sent; **identical** is claimed only where an output was compared (or a filter or
quarantine, which have none). [What each count means](../upgrade.md#ductus-replay-what-it-does-to-real-traffic).

- **Before an upgrade**, run the new version's binary on the server: `ductus replay --since 24h`
  compares against the installed version and exits 1 on any difference. With `--report
  replay.html` it writes the evidence a change board asks for (`--hide-values` to leave patient
  data out of it) ([nuance](../nuances/upgrades.md#ductus-replay-shows-what-a-change-would-do-to-real-traffic-before-you-make-it-level-1)).
- **Before a code change**, `--baseline <git revision>` compares the project as it is with an
  earlier one: every message whose output the change alters is listed, field by field.
- **Last year's traffic, too**: for an interface that archives, messages past their retention are
  read from the archive when another version runs beside this one (1.3.7b). What a changed mapping
  would have done to a month that's only in the archive (from `scripts/demo-replay.sh`, its
  segments in the cold tier, with the earlier project in the folder `v1`):

  ```text
  $ ductus replay --interface replay-from --since 2026-11-13 --until 2026-11-23 --baseline v1
  replay-from: 2000 message(s) replayed in 0.1 s
  ductus replay: version 0.9.0 against the project at v1, 2026-11-13 00:00 to 2026-11-23 00:00 UTC, environment dev (nothing was sent)

  replay-from: 2,000 message(s) (2,000 from the archive) in 0.1 s
    ✗ lab: 2,000 compared, 2,000 different
        vs the project at v1: MSH-5 differs in 2,000 message(s) (e.g. message 9236216: "DUCTUS" → "LAB")

  2,000 message(s), 2,000 comparison(s): 0 identical, 2,000 different, 0 drift, 0 not comparable, 0 waiting (0.3 s)
  ```

  Without another version there's nothing to hold an archived message against (the archive has no
  record of what each destination did), so it's counted and the report ends with "⚠ not replayed"
  ([nuance](../nuances/upgrades.md#past-the-hot-store-a-replay-needs-another-version-to-compare-with-level-2)).
- **It can't compare what code writes** (`db().execute`, an API `POST`): those calls are refused
  in a replay, and the message is marked not comparable
  ([nuance](../nuances/upgrades.md#a-replay-doesnt-write-those-messages-cant-be-compared-level-3)).
- The clock is each message's arrival and `Math.random` repeats, so outputs that use them still
  compare ([nuance](../nuances/upgrades.md#in-a-replay-the-clock-is-the-messages-arrival-and-mathrandom-repeats-level-3)).
- What it costs: [measured](../nuances/upgrades.md#what-a-replay-costs-and-where-level-3) at 100,000
  messages × 3 destinations in 7.5 s.

`ductus replay` re-runs code to compare; resend and replay in the console send. Don't confuse
the two when talking to a change board.
