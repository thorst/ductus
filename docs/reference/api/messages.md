# Messages

The message browser, the quarantine, and resending or correcting messages.

## `GET /api/v1/archive/{interface}/{id}`

An archived message's payload, as received. Needs the `payloads` permission; the read is in the audit log before it's returned, as `GET /messages/{id}`'s is. 404 when the archive doesn't have it, or no longer keeps its payload (past its payload window). 503 when the audit log can't be written, or the message's segment is in the cold tier and its store can't be read now (the answer names the store, segment and object; the store's reason is in the log).

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `interface` (required) | path | text | Interface name. |
| `id` (required) | path | number | Message id. |
| `received_at` (required) | query | time (RFC 3339) | Its `received_at`, as a search gave it (the archive is found by it). |

**Answers**

- `200` (application/json): [`ArchivedMessage`](#archivedmessage)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)
- `503` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/interfaces/{name}/destinations/{destination}/resend`

Send a period's messages again to one destination: what it quarantined, what it didn't get (`missing`: also filtered, and messages from before the destination was added), or `all`. Each message keeps its id and goes ahead of what waits in its lane, as a resend; in batches of 500, at most 100,000 messages per request (more is refused with the count: split the period). `dry_run` counts without changing anything. One audit row (`destination.resend`) for the request, a `message_actions` row per delivery. Operator; `key` also needs `payloads`.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |
| `destination` (required) | path | text | Destination name. |

**Body** (application/json): [`PeriodResendRequest`](#periodresendrequest)

**Answers**

- `200` (application/json): [`PeriodResendResult`](#periodresendresult)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)
- `409` More than 100,000 messages (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/interfaces/{name}/fixtures`

The files in an interface's `fixtures/` folder as this engine runs it (the release's, in release mode), to try one. Anyone signed in: fixtures are in Git, made-up messages.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |

**Answers**

- `200` (application/json): [`FixtureList`](#fixturelist)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/interfaces/{name}/fixtures/{file}`

One of an interface's fixtures, as text. A name with a path in it is refused.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |
| `file` (required) | path | text | The fixture's file name. |

**Answers**

- `200` (application/json): [`FixtureText`](#fixturetext)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/interfaces/{name}/messages`

An interface's messages, newest first, a page at a time.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |
| `status` | query | text | Only messages with this overall status. |
| `before` | query | number | Only messages older than this id (the previous page's `next_before`). |
| `limit` | query | number | Page size, at most 500 (default 50). |

**Answers**

- `200` (application/json): [`MessagePage`](#messagepage)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/interfaces/{name}/try`

One message through an interface's code as this engine runs it, every destination (or one), **sending nothing**: what each would send, filter or quarantine, and why, with what its code wrote to `console`. Lookups are made (today's data, said), writes aren't (said). A stored message (`message`) comes with what each destination did then. The code is the release that runs (release mode), or the project folder's files as they are now (folder mode: what a reload would run, so `code_version` can differ from what runs). Runs here, beside the traffic, one at a time per engine (429 when another has run 10 s). Needs the `payloads` permission (its answers carry what lookups return, and a stored message is a payload read); audited as `message.try`. 409 for an interface that answers HTTP requests itself (`respond`); 422 when the code couldn't be loaded, saying why.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Interface name. |

**Body** (application/json): [`TryRequest`](#tryrequest)

**Answers**

- `200` (application/json): [`TryAnswer`](#tryanswer)
- `400` No message, both, too big, or no such destination (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)
- `409` The interface answers HTTP requests itself (application/json): [`ErrorBody`](#errorbody)
- `422` The code couldn't be loaded (application/json): [`ErrorBody`](#errorbody)
- `429` Another try runs on this engine (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/messages/dismiss`

Dismiss many messages' quarantined deliveries at once (the quarantine screen's "dismiss selected"), in one transaction, with one reason. Operator.

**Who may call it:** an operator or admin.

**Body** (application/json): [`BulkDismissRequest`](#bulkdismissrequest)

**Answers**

- `200` (application/json): [`DismissResult`](#dismissresult)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/messages/resend`

Send many messages again at once (the quarantine screen's "resend selected"): as `POST /messages/{id}/resend` for each, in one transaction. Operator.

**Who may call it:** an operator or admin.

**Body** (application/json): [`BulkResendRequest`](#bulkresendrequest)

**Answers**

- `200` (application/json): [`BulkResendResult`](#bulkresendresult)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/messages/{id}`

One message: what was received, and what each destination did with it.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `id` (required) | path | number | Message id. |

**Answers**

- `200` (application/json): [`MessageDetail`](#messagedetail)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/messages/{id}/dismiss`

Dismiss a message's quarantined deliveries: nobody will fix or resend them, so they leave the quarantine (the delivery becomes `filtered`, "dismissed by NAME: reason"). Nothing is deleted: the message and what happened to it stay, and the dismissal is in the audit log with the reason. Works the same in the held area. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `id` (required) | path | number | Message id. |

**Body** (application/json): [`DismissRequest`](#dismissrequest)

**Answers**

- `200` (application/json): [`DismissResult`](#dismissresult)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)
- `409` Nothing quarantined to dismiss (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/messages/{id}/edit`

Queue a corrected copy of a message. The original stays as it was received; its quarantined deliveries to the copy's destinations are marked replaced. The copy is a new message (new id, so a new `meta.id`), never deduplicated, with the original's `origin`. Refused for a destination where the original is still pending (it may be being sent right now). Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `id` (required) | path | number | The message to correct. |

**Body** (application/json): [`EditRequest`](#editrequest)

**Answers**

- `201` (application/json): [`EditResult`](#editresult)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)
- `409` Still pending for a destination (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/messages/{id}/resend`

Send a message again: its quarantined deliveries, or those to the destinations named (whatever they ended as: a replay). Each goes back to pending in place and is sent next in its lane. Pending deliveries are left alone. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `id` (required) | path | number | Message id. |

**Body** (application/json): [`ResendRequest`](#resendrequest)

**Answers**

- `200` (application/json): [`ResentMessage`](#resentmessage)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)
- `409` Nothing to resend (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/quarantine`

Quarantined deliveries across this engine's interfaces (or one interface or destination), newest message first: what needs a person. Counts per destination are in `GET /interfaces`.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `interface` | query | text | Only this interface's. |
| `destination` | query | text | Only this destination's (with `interface`, that interface's; without, any interface's destination of that name). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 500 (default 100). |

**Answers**

- `200` (application/json): [`QuarantinePage`](#quarantinepage)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/search`

Messages across the hot store and the archive, newest first (a message in both is listed once). By `key` or `control_id`, an index lookup; by `text`, `type`, or `interface`, `status` and dates alone, a scan of at most 31 days that works about a second a call and says how far it got. A key, control id or text needs the `payloads` permission; without it the keys found are left out. Each search is in the audit log (`message.search`, its terms in `detail`) before it answers.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `key` | query | text | The ordering key's value, exactly (the MRN, for HL7: `ordering.key`). Needs `payloads`. |
| `control_id` | query | text | MSH-10, exactly. Needs `payloads`. |
| `text` | query | text | Text the message contains, as it was received (case matters): a scan. Needs `payloads`. |
| `type` | query | text | MSH-9's code and event (`ADT^A08`); `*` matches any run of characters (`ADT^*`). |
| `interface` | query | text | Only this interface's. |
| `status` | query | text | Only this status: `pending`, `sent`, `quarantined`, `filtered` or `duplicate`. |
| `from` | query | time (RFC 3339) | Received at or after (RFC 3339). |
| `to` | query | time (RFC 3339) | Received before (RFC 3339). |
| `page` | query | text | The previous page's `next`, with the same terms. |
| `limit` | query | number | At most this many (default 50, at most 500). |

**Answers**

- `200` (application/json): [`SearchResults`](#searchresults)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `503` (application/json): [`ErrorBody`](#errorbody)

## Shapes

The JSON bodies the operations above take and return.

### `ActionInfo`

| Field | Type | |
|---|---|---|
| `action` | text | `resend` (the delivery went back to pending), `edit` (a corrected copy was queued) or `dismiss` (a quarantined delivery was closed without sending). |
| `at` | time (RFC 3339) |  |
| `by` | text | The user or token that did it. |
| `copy` (optional) | number or null | `edit`: the copy's id. |
| `destination` | text |  |
| `previous_attempts` (optional) | number or null |  |
| `previous_code_version` (optional) | text or null | The code version (12 hex characters) that had decided the delivery before (none: no code did, or an engine before 0.7.3.2). |
| `previous_error` (optional) | text or null | Its error before (hidden as `last_error` is). |
| `previous_status` (optional) | text or null | The delivery before: `sent`, `filtered` or `quarantined` (none: there was none). |
| `reason` (optional) | text or null |  |

### `ArchivedMessage`

| Field | Type | |
|---|---|---|
| `id` | number |  |
| `interface` | text |  |
| `payload` | text | The message as received (text; bytes that aren't UTF-8 are replaced with the Unicode replacement character, U+FFFD). |
| `received_at` | time (RFC 3339) |  |

### `BulkDismissRequest`

| Field | Type | |
|---|---|---|
| `destination` (optional) | text or null | Only the destination with this name in each message's interface. Without it: all quarantined deliveries of each message. |
| `ids` | list of number | Message ids (at most 500), from any interfaces. |
| `reason` | text | Why. Required; kept with every dismissal and in the audit log. |

### `BulkResendRequest`

| Field | Type | |
|---|---|---|
| `destination` (optional) | text or null | Resend to the destination with this name in each message's interface, whatever its delivery ended as (a replay). Without it: every destination that quarantined each message. |
| `ids` | list of number | Message ids (at most 500), from any interfaces. |
| `quarantined_only` (optional) | true or false or null | Only deliveries still quarantined, even with `destination` named (what the quarantine screen sends: a delivery someone resolved meanwhile is skipped, not replayed). Default: true without `destination`, false with it. |
| `reason` (optional) | text or null | Why (kept with each action). |

### `BulkResendResult`

| Field | Type | |
|---|---|---|
| `resent` | list of [`ResentMessage`](#resentmessage) | The messages sent again, by id. |
| `skipped` | list of number | Ids with nothing to resend: not found, not run by this engine, a duplicate, or no delivery that matched (pending already, or not quarantined). |

### `DecidedBy`

The code version that decided a delivery, and the deployment that brought it.

| Field | Type | |
|---|---|---|
| `deployed` (optional) | [`Deployed`](#deployed) or null |  |
| `hash` | text | All 64. |
| `version` | text | Its first 12 hex characters, as everywhere else. |

### `DeliveryInfo`

| Field | Type | |
|---|---|---|
| `attempts` | number |  |
| `decided_by` (optional) | [`DecidedBy`](#decidedby) or null |  |
| `destination` | text |  |
| `fallback` | true or false | Sent to the destination's `fallback:` receiver while its own was down (1.2.8): the destination's receiver never got it. |
| `last_error` (optional) | text or null | The last failure, or why it was filtered or quarantined. `hidden (needs the payloads permission)` for callers without it: the text can quote the message. |
| `output` (optional) | text or null | What was sent, for destinations with `save_output: true`. |
| `status` | text | `pending`, `sent`, `filtered` or `quarantined`. |

### `Deployed`

When a version was deployed, by whom and why.

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `by` | text |  |
| `reason` (optional) | text or null |  |

### `DismissRequest`

| Field | Type | |
|---|---|---|
| `destinations` (optional) | list of text or null | Dismiss only these destinations' quarantined deliveries. Without it: all of the message's. |
| `reason` | text | Why nobody will fix or resend these. Required: it is kept in the audit log. |

### `DismissResult`

| Field | Type | |
|---|---|---|
| `dismissed` | list of [`ResentMessage`](#resentmessage) | The messages with a delivery dismissed (`previous_status` is `quarantined`; `previous_error` is why it was). |
| `skipped` | list of number | Ids with nothing to dismiss: not found, not run by this engine, or no delivery still quarantined (someone resolved it meanwhile). |

### `EditRequest`

| Field | Type | |
|---|---|---|
| `destinations` (optional) | list of text or null | Where the copy goes. Without it: the destinations that quarantined the original. |
| `payload` | text | The corrected message, in full (HL7 segments separated by `\r`). |
| `reason` (optional) | text or null | Why (kept with the action). |

### `EditResult`

| Field | Type | |
|---|---|---|
| `destinations` | list of text | Where the copy goes. |
| `id` | number | The copy's id (a new message, queued at the back of its lane). |
| `interface` | text |  |
| `original` | number | The message it corrects. |
| `replaced` | list of text | Destinations whose quarantined delivery of the original is now filtered ("replaced by edited copy N"). |

### `ErrorBody`

| Field | Type | |
|---|---|---|
| `error` | text | What went wrong, in plain words. |

### `FixtureList`

An interface's fixtures.

| Field | Type | |
|---|---|---|
| `fixtures` | list of text | The files in its `fixtures/` folder, by name (at most 500). |

### `FixtureText`

A fixture's text.

| Field | Type | |
|---|---|---|
| `name` | text |  |
| `text` | text |  |

### `FoundMessage`

| Field | Type | |
|---|---|---|
| `archived` | true or false | In the archive: `GET /archive/{interface}/{id}` reads it. A scan doesn't look for a hot message in the archive: false for those. |
| `control_id` (optional) | text or null |  |
| `hot` | true or false | In the hot store: `GET /messages/{id}` reads it, with its deliveries. |
| `id` | number |  |
| `interface` | text |  |
| `message_type` (optional) | text or null | MSH-9's code and event (`ADT^A08`); none for a message that isn't HL7 v2. |
| `ordering_key` (optional) | text or null | Absent for callers without the `payloads` permission (keys are usually patient identifiers). |
| `payload_kept` | true or false | Its payload can still be read. False: archived without it, or past its payload window (`archive.payloads`): only that it came is kept. |
| `received_at` | time (RFC 3339) |  |
| `size` | number | Its size as received, in bytes. |
| `status` | text | `pending`, `sent`, `quarantined`, `filtered` or `duplicate`. An archived message's is the status it was archived with. |

### `FunctionInfo`

| Field | Type | |
|---|---|---|
| `file` | text |  |
| `name` | text |  |

### `LinkFirstInfo`

| Field | Type | |
|---|---|---|
| `engine` | text |  |
| `id` | number |  |
| `received_at` | time (RFC 3339) |  |

### `LinkFrom`

Where a message a Ductus link brought came from.

| Field | Type | |
|---|---|---|
| `engine` | text | The sending engine (its certificate's name). |
| `first` | [`LinkFirstInfo`](#linkfirstinfo) | The engine that received it first, its id there and when: the sending engine's, unless the sending engine had it over a link too (a relay; since 1.1.7). |
| `id` | number | The message's id on the sending engine. |
| `interface` (optional) | text or null | The sending interface, when its messages named it. |
| `received_at` | time (RFC 3339) | When the sending engine received it: with this message's `received_at`, how long the hop took. |
| `resend` | number | How many times a person there resent it (0: the first time). |
| `signed` (optional) | [`LinkSignedInfo`](#linksignedinfo) or null |  |

### `LinkSignedInfo`

A linked message's signatures, checked now from what's kept: the message as stored included.

| Field | Type | |
|---|---|---|
| `problem` (optional) | text or null | What doesn't, when it doesn't. |
| `proven` (optional) | true or false or null | Everything checks out. Absent when the interface doesn't check (`signed` on its source). |
| `steps` | list of [`LinkStepInfo`](#linkstepinfo) |  |

### `LinkStepInfo`

What one engine signed. Its word only, unless `proven`.

| Field | Type | |
|---|---|---|
| `changed` | true or false | Whether it sent something else than it received. |
| `engine` | text |  |
| `id` | number |  |
| `interface` | text |  |
| `received_at` | time (RFC 3339) |  |

### `MessageDetail`

[`MessageSummary`](#messagesummary) or object

### `MessagePage`

| Field | Type | |
|---|---|---|
| `keys_hidden` | true or false | The caller may not read payloads, so `ordering_key` is left out of every message. |
| `messages` | list of [`MessageSummary`](#messagesummary) | Newest first. |
| `next_before` (optional) | number or null | Pass as `before` for the next (older) page; absent on the last page. |

### `MessageSummary`

| Field | Type | |
|---|---|---|
| `control_id` (optional) | text or null | MSH-10 for HL7. |
| `id` | number |  |
| `interface` | text |  |
| `last_error` (optional) | text or null | Why it was quarantined or filtered (per destination when there are several). `hidden (needs the payloads permission)` for callers without it: the text can quote the message. |
| `ordering_key` (optional) | text or null | Absent for callers without the `payloads` permission (keys are usually patient identifiers): the answer's `keys_hidden` (`payload_hidden` for one message) is then true. |
| `origin` (optional) | number or null | Routed from another interface: the id of the message there (`GET /messages/{origin}`). |
| `received_at` | time (RFC 3339) |  |
| `size` | number | Payload size in bytes. |
| `status` | text | `pending`, `sent`, `filtered`, `quarantined` or `duplicate`: the overall status (pending until every destination is done). |
| `updated_at` | time (RFC 3339) |  |

### `PeriodResendRequest`

| Field | Type | |
|---|---|---|
| `dry_run` (optional) | true or false | Count what would go, change nothing (the Preview). |
| `key` (optional) | text or null | Only the messages with this ordering key (needs the `payloads` permission). |
| `reason` (optional) | text or null | Why (kept with each action and in the audit log). |
| `since` | time (RFC 3339) | Messages received at or after this time. |
| `until` (optional) | time (RFC 3339) or null | Received before this time. Default: now. |
| `which` (optional) | [`ResendWhich`](#resendwhich) | Which deliveries: `quarantined` (default), `missing` or `all`. Pending deliveries and the ones a key pause holds are never touched; duplicates never sent. |

### `PeriodResendResult`

| Field | Type | |
|---|---|---|
| `destination` | text |  |
| `dry_run` | true or false | Nothing was changed: these are what would go. |
| `filtered` | number |  |
| `interface` | text |  |
| `limit` | number | The most one request sends; a dry run over more says so here, a real one is refused. |
| `messages` | number | Messages sent again (or that would be): one delivery each, counted below by what it was. |
| `none` | number | Messages with no delivery for the destination (it was added after them): one is made. |
| `quarantined` | number |  |
| `sent` | number |  |
| `since` | time (RFC 3339) |  |
| `until` | time (RFC 3339) |  |
| `which` | [`ResendWhich`](#resendwhich) |  |

### `QuarantinePage`

| Field | Type | |
|---|---|---|
| `deliveries` | list of [`QuarantinedDelivery`](#quarantineddelivery) | Newest message first; a message quarantined by two destinations is listed twice. |
| `keys_hidden` | true or false | The caller may not read payloads, so `ordering_key` is left out (keys are usually patient identifiers). |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |

### `QuarantinedDelivery`

| Field | Type | |
|---|---|---|
| `attempts` | number |  |
| `control_id` (optional) | text or null | MSH-10 for HL7. |
| `destination` | text |  |
| `id` | number | The message's id. |
| `interface` | text |  |
| `last_error` (optional) | text or null | Why. `hidden (needs the payloads permission)` for callers without it: the text can quote the message. |
| `ordering_key` (optional) | text or null | Absent for callers without the `payloads` permission (`keys_hidden`). |
| `quarantined_at` | time (RFC 3339) |  |
| `received_at` | time (RFC 3339) |  |
| `size` | number | Payload size in bytes. |

### `ReplayedFrom`

The archived message a replay copied.

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) | When the replay queued this copy. |
| `audit_id` (optional) | number or null | The replay's audit row (`archive.replay`: who, why, what it asked for). |
| `id` | number |  |
| `interface` | text | The archived message's interface, id and when it was received. |
| `received_at` | time (RFC 3339) |  |

### `ResendRequest`

| Field | Type | |
|---|---|---|
| `destinations` (optional) | list of text or null | Resend to these destinations, whatever their delivery ended as (sent and filtered too: a replay). Without it: every destination that quarantined the message. |
| `reason` (optional) | text or null | Why (kept with the action). |

### `ResendWhich`

Which of a period's deliveries to send again.

`quarantined`, `missing`, `all`

### `ResentDelivery`

| Field | Type | |
|---|---|---|
| `destination` | text |  |
| `previous_attempts` | number |  |
| `previous_error` (optional) | text or null |  |
| `previous_status` | text | What the delivery was before: `sent`, `filtered` or `quarantined`. |

### `ResentMessage`

| Field | Type | |
|---|---|---|
| `destinations` | list of [`ResentDelivery`](#resentdelivery) | The deliveries now pending again. |
| `id` | number |  |
| `interface` | text |  |

### `SearchResults`

| Field | Type | |
|---|---|---|
| `messages` | list of [`FoundMessage`](#foundmessage) | Newest first (a scan: the hot store's, then the archive's). |
| `next` (optional) | text or null | There may be more: pass it as `page`, with the same terms. A scan stops after about a second's work, so a page of a scan can be short, even empty, with a `next`. |
| `scanned_to` (optional) | time (RFC 3339) or null | A scan: how far back it has read (everything received from here to `to` was searched). |
| `unindexed` | number | By key or control id: the hot store's partitions read without that index, made before 1.3.4 (slower, still searched); 0 once database maintenance has built it on them (DOC023). |

### `ThenInfo`

| Field | Type | |
|---|---|---|
| `code_version` (optional) | text or null | The code version that decided it (12 hex characters). |
| `error` (optional) | text or null |  |
| `output` (optional) | text or null | What it sent, when the destination keeps it (`save_output`). |
| `status` | text | Its delivery's status then: `sent`, `filtered`, `quarantined`, `pending`... |

### `TriedInfo`

One destination's code on the message.

| Field | Type | |
|---|---|---|
| `console` | text | What its call wrote to `console`, a line each. |
| `decision` | text | `sent`, `filtered`, `quarantined`, or `not_decided` (it wrote somewhere, which a try doesn't do, or a lookup failed for now: `reason` says which). |
| `destination` | text |  |
| `function` (optional) | [`FunctionInfo`](#functioninfo) or null |  |
| `looked_up` | true or false | It looked something up: the answer is today's data. |
| `output` (optional) | text or null | What it would send. |
| `reason` (optional) | text or null | Why it filters (`kill("…")`; absent: it returned null) or quarantines, or why it isn't decided. |
| `then` (optional) | [`ThenInfo`](#theninfo) or null |  |

### `TryAnswer`

What each destination's code would do with the message now.

| Field | Type | |
|---|---|---|
| `code_version` (optional) | text or null | The code version tried (12 hex characters): the running release's, or in folder mode the folder's files as they are now (another version than the interface's `code` when they changed since it loaded them). |
| `destinations` | list of [`TriedInfo`](#triedinfo) | In the interface's order. |
| `format` | text | The interface's `format` (what a test's `input()` parses the fixture as). |
| `interface` | text |  |
| `loading` | text | What the code wrote to `console` while its modules loaded. |
| `message` (optional) | number or null | The stored message tried; absent for a pasted one. |
| `received_at` | time (RFC 3339) | The code's clock: when the message was received (now, for a pasted one). |
| `waited_ms` | number | How long it waited for a try before it on this engine. |
| `without_resources` (optional) | text or null | The environment's databases and APIs couldn't be set up, so the code ran without them, and why. |

### `TryRequest`

| Field | Type | |
|---|---|---|
| `destination` (optional) | text or null | Only this destination's code; absent: every destination. |
| `message` (optional) | number or null | A message stored here, by its id: tried with what each destination did with it then. |
| `payload` (optional) | text or null | The message as its sender sends it (at most 1 MiB). Or `message`. |

