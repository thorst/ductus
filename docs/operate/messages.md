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

### Searching: by key or control id

**Search** (1.3.4) finds a patient's messages by their **key** (the ordering key's value: the MRN,
for `ordering.key: PID-3.1`) or one message by its **control id** (MSH-10), in the hot store and
in the [archive](retention.md#the-archive) at once, newest first. Narrow it by interface, status
and dates. In the console it's the **Search** page; at the command line `ductus search`; in the API
`GET /api/v1/search` ([messages API](../reference/api/messages.md)). An interface without
`ordering.key` keeps no key, so its messages are found by control id only
([nuance](../nuances/monitoring.md#search-is-by-key-or-control-id-not-by-content-level-1)).

From `scripts/demo-archive.sh`, once the history's partition had dropped (those messages are in
the archive only):

```text
$ ductus search --control-id H1234
2026-11-26 08:20:34  arch                  3777520  1000034      H1234      ADT^A08      sent  (archived)
$ ductus search 1000034 --limit 3
2026-11-26 08:30:34  arch                  3778120  1000034      H1834      ADT^A08      sent  (archived)
2026-11-26 08:25:34  arch                  3777820  1000034      H1534      ADT^A08      sent  (archived)
2026-11-26 08:20:34  arch                  3777520  1000034      H1234      ADT^A08      sent  (archived)
… more: narrow it with --from/--to, or raise --limit (at most 500)
```

Each line: when it was received, the interface, the message id, its key, control id, type (known
for archived messages) and status, and where it is: `hot` (the console's message page opens it,
with its deliveries), `archived`, or both (listed once). `payload no longer kept` means the
archive keeps only that it came, past its [payload window](retention.md#the-archives-windows).

- **Exact values, and one of the two**: a key or a control id as stored, whole. Without either
  there's nothing to search by; to list an interface's messages, use its Messages tab
  ([nuance](../nuances/monitoring.md#search-is-by-key-or-control-id-not-by-content-level-1)).
- **The `payloads` permission, and audited**: a key is usually an MRN, so searching needs the
  permission, and every search is in the audit log (`message.search`, with its terms) before it
  answers, whether it finds anything or not
  ([nuance](../nuances/monitoring.md#every-search-is-in-the-audit-log-level-2)). Opening an
  archived message's payload is a payload read, recorded as any other.
- **Two index lookups, no scan**: by `messages_by_key` and `messages_by_control_id` in the hot
  store, the archive's own in the archive. A database upgraded to 1.3.4 has partitions made before
  those indexes: [database maintenance](database.md) builds them there in its window (DOC023),
  and until it has, those partitions are searched without them, slower
  ([nuance](../nuances/monitoring.md#partitions-made-before-134-are-searched-slower-until-maintenance-indexes-them-level-3)).
- **Archived messages are read, not resent**: one only in the archive shows its payload; sending
  it again comes with replay from the archive (a later 1.3 release).

**By content** (a name, any field inside the message) there's no search yet; the key and control
id cover what people look messages up by. A DBA with a read-only login can still select ids in
psql: bounded by dates (`received_at` in a range keeps Postgres to those partitions), and bypassing
the payload-read audit, so only for people your privacy officer would let read every message.

## Who can see what

- Everyone signed in sees messages' metadata (ids, statuses, sizes).
- **Ordering keys and error texts** need the `payloads` permission too, since both can name the
  patient: without it they read "hidden".
- **Payloads** need the `payloads` permission, and every read is logged before it's shown, once
  per reader per message per 10 minutes ([nuance](../nuances/people.md#payload-reads-are-logged-before-they-are-shown-level-3)).
  The message's page lists **who viewed the payload**.
- **Errors can hold data**: a receiver's AR text or a quarantine reason may quote a field. Write
  quarantine reasons that name the field and the problem, not the patient.
