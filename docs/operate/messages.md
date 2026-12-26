# The message store and search

Every message the engine accepts is stored in its Postgres database **before** the sender gets
its ACK, as it was received, and kept for the interface's retention. That record is how you
answer "did we get it, when, and what did each receiver get?", and it's where resend, replay and
correction start from.

## What's kept

| | Kept | For |
|---|---|---|
| **The message** | as received, byte for byte, with when it arrived, its ordering key (the MRN) and MSH-10 | the retention window ([retention](retention.md)) |
| **Each destination's delivery** | its status, attempts, last error, when it changed | the same window |
| **What was sent** | only for destinations with [`save_output: true`](../reference/config/interface.md#destinationsnamesave_output); otherwise it's made again by running the code when you look | the same window |
| **What people did** | every resend, replay, edit, dismissal and payload read, with who and why | `audit.keep`, six years by default |

**Only the original is stored by default.** "What did the lab get?" is answered by running the
lab's code on the stored original again, which gives what was sent as long as the code hasn't
changed since. Where you must be able to *prove* what went out (a receiver that disputes it, a
regulator), turn on `save_output` for that destination; it costs about 1.15 GB per million
deliveries ([nuance](../nuances/delivery.md#only-the-original-is-stored-outputs-are-recomputed-level-3)).

An HTTP source in `respond` mode stores nothing: its requests are answered from code, not queued
([nuance](../nuances/ordering.md#respond-mode-http-requests-arent-stored-level-3)).

## Statuses

| Status | A delivery is | A message is |
|---|---|---|
| **pending** | waiting to be sent, or being retried | waiting for at least one destination |
| **sent** | delivered: AA, a 2xx, a complete file, stored in the next interface | finished; at least one destination sent it, none quarantined it |
| **filtered** | not sent on purpose: `null`, `kill()`, dismissed, replaced by a corrected copy, or a destination removed | finished; every destination filtered it |
| **quarantined** | held for a person: refused (AR, a 4xx), the code threw, or `max_attempts` ran out | finished, but needs someone |

A message's status is the worst of its destinations' (quarantined if any is), so "quarantined" on
a message means *some* receiver didn't get it; the message's page says which.

## Finding a message

**In the console**: an interface's **Messages** tab lists its messages newest first, filtered by
status; a message's page shows the payload (with the `payloads` permission), each destination's
outcome and the history. The **Quarantine** page lists every quarantined delivery across
interfaces.

**From the API**: the same list, a page at a time:

```text
$ curl -s -H "Authorization: Bearer $DUCTUS_API_TOKEN" \
    "http://127.0.0.1:7700/api/v1/interfaces/adt-in/messages?status=quarantined&limit=2"
{"messages":[{"id":2,"received_at":"2026-10-31T10:49:28.372890Z","interface":"adt-in","status":"quarantined","ordering_key":"QUARANTINE-ME2","control_id":"QQUARANTINE-ME2","size":117,"last_error":"lab: rejected (AR): rejected by the receiver","updated_at":"2026-10-31T10:49:28.382056Z","origin":null},{"id":1,…}],"next_before":1}
```

`next_before` is the next page's `before`. One message, with its payload and every destination's
outcome, is `GET /api/v1/messages/{id}` ([messages API](../reference/api/messages.md)).

### Searching

**Search** finds messages in the hot store and in the [archive](retention.md#the-archive) at
once, newest first. In the console it's the **Search** page; at the command line `ductus search`;
in the API `GET /api/v1/search` ([messages API](../reference/api/messages.md)). There are two
kinds, and which one runs depends on what you search by:

| By | How | Dates | Needs |
|---|---|---|---|
| **key** (the ordering key's value: the MRN, for `ordering.key: PID-3.1`) or **control id** (MSH-10) | an index lookup (1.3.4): fast at any size | any, by default all | `payloads` |
| **text** in the message, **type** (MSH-9, `ADT^*`), or interface, status and dates alone | a scan (1.3.4b): every message in the dates is read | at most 31 days, by default the last 31 | `payloads` for text; type and the rest any viewer (keys found hidden) |

Narrow either by interface, status, type and dates. An interface without `ordering.key` keeps no
key, so its messages are found by control id, text or type
([nuance](../nuances/monitoring.md#by-key-or-control-id-search-is-a-lookup-anything-else-is-a-scan-of-at-most-31-days-level-1)).

From `scripts/demo-archive.sh`, once the history's partition had dropped (those messages are in
the archive only):

```text
$ ductus search --control-id H1234
2026-11-26 08:20:34  arch                  4574004  1000034      H1234      ADT^A08      sent  (archived)
$ ductus search 1000034 --limit 3
2026-11-26 08:30:34  arch                  4574604  1000034      H1834      ADT^A08      sent  (archived)
2026-11-26 08:25:34  arch                  4574304  1000034      H1534      ADT^A08      sent  (archived)
2026-11-26 08:20:34  arch                  4574004  1000034      H1234      ADT^A08      sent  (archived)
… more: narrow it with --from/--to, or raise --limit (at most 500)
$ ductus search --text '|H1234|' --interface arch --from 2026-11-21 --to 2026-12-01
2026-11-26 08:20:34  arch                  4574004  1000034      H1234      ADT^A08      sent  (archived)
$ ductus search --type 'ADT^*' --interface arch --limit 3
2026-12-26 17:38:57  arch                  4575270  100000       500        ADT^A08      sent  (hot)
2026-12-26 17:38:57  arch                  4575269  100049       499        ADT^A08      sent  (hot)
2026-12-26 17:38:57  arch                  4575268  100048       498        ADT^A08      sent  (hot)
… more: narrow it with --from/--to, or raise --limit (at most 500)
```

Each line: when it was received, the interface, the message id, its key, control id, type and
status, and where it is: `hot` (the console's message page opens it, with its deliveries),
`archived`, or both (listed once). `payload no longer kept` means the archive keeps only that it
came, past its [payload window](retention.md#the-archives-windows). `'|H1234|'` searches for
the field with its separators, so `H12345` doesn't match.

- **Exact values for key and control id**: as stored, whole. **Text** is the message's bytes as
  received: case matters, and it's what was sent, so HL7 escapes (`\F\`) are searched as written.
  **Type** is MSH-9's code and event; `*` matches any run of characters (`ADT^*`, `*^A08`).
- **The `payloads` permission, and audited**: a key is usually an MRN and a text search reads
  payloads, so both need the permission; every search is in the audit log (`message.search`, with
  its terms) before it answers, whether it finds anything or not
  ([nuance](../nuances/monitoring.md#every-search-is-in-the-audit-log-level-2)). Opening an
  archived message's payload is a payload read, recorded as any other. Without the permission, a
  search by type, interface, status and dates still runs, and the keys it finds read hidden.
- **A lookup by key or control id**: by `messages_by_key` and `messages_by_control_id` in the hot
  store, the archive's own in the archive. A database upgraded to 1.3.4 has partitions made before
  those indexes: [database maintenance](database.md) builds them there in its window (DOC023),
  and until it has, those partitions are searched without them, slower, and the search says how
  many
  ([nuance](../nuances/monitoring.md#partitions-made-before-134-are-searched-slower-until-maintenance-indexes-them-level-3)).
- **A scan, a second at a time**: it reads the hot store in ranges of ids, newest first, then the
  archive a segment at a time, working at most half the time (after each range or segment it
  waits as long as that took) and stopping after a second's work with what it found so far and
  how far back it got. The console's **Keep searching** and `ductus search` (which goes on by
  itself, printing as it finds, until `--limit`) go on from there
  ([nuance](../nuances/monitoring.md#a-scan-reads-a-second-at-a-time-and-waits-as-long-level-3)).
  Measured on our development machine: see the nuance.
- **Archived messages are read, not resent**: one only in the archive shows its payload on the
  Search page, formatted as on the message page; sending it again comes with replay from the
  archive (a later 1.3 release).

## Who can see what

- Everyone signed in sees messages' metadata (ids, statuses, sizes).
- **Ordering keys and error texts** need the `payloads` permission too, since both can name the
  patient: without it they read "hidden".
- **Payloads** need the `payloads` permission, and every read is logged before it's shown, once
  per reader per message per 10 minutes ([nuance](../nuances/people.md#payload-reads-are-logged-before-they-are-shown-level-3)).
  The message's page lists **who viewed the payload**.
- **Errors can hold data**: a receiver's AR text or a quarantine reason may quote a field. Write
  quarantine reasons that name the field and the problem, not the patient.
