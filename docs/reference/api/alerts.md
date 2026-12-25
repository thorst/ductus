# Alerts

Alerts: what is wrong, acknowledging and silencing, and where notifications go.

## `GET /api/v1/alerts`

Alerts, a page at a time: open ones first, with counts over all of them, and what happened lately. `q` searches the key, interface, destination, state and summary.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |
| `interface` | query | text | Only this interface's own and its destinations' (a certificate's: its resource). |
| `open` | query | true or false | Only open ones. |
| `silenced` | query | true or false | Only fine ones that are silenced (planned work: worth seeing, so a forgotten silence ends). |

**Answers**

- `200` (application/json): [`AlertsOverview`](#alertsoverview)

## `GET /api/v1/alerts/channels`

Where alerts go, and how sending has gone lately. Secrets are never shown. Operator.

**Who may call it:** an operator or admin.

**Answers**

- `200` (application/json): [`ChannelsOverview`](#channelsoverview)
- `403` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/alerts/channels/{name}/test`

Send a test notification to a channel now (it says it is a test). Answers 502 with the reason when it can't be sent. Operator; logged.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `name` (required) | path | text | Channel name. |

**Answers**

- `200` (application/json): [`TestResult`](#testresult)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)
- `502` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/alerts/{id}`

One alert and its history.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `id` (required) | path | number | Alert id. |

**Answers**

- `200` (application/json): [`AlertDetail`](#alertdetail)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/alerts/{id}/ack`

Acknowledge an open alert: someone is on it. No reminders until it gets worse or recovers. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `id` (required) | path | number | Alert id. |

**Answers**

- `200` (application/json): [`AlertInfo`](#alertinfo)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)
- `409` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/alerts/{id}/silence`

Silence an alert: nothing is sent about it (fired, worse, reminders, recovery) until the time is up. It still shows. Works before anything fires (planned work). A silence is not a pause: messages still wait. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `id` (required) | path | number | Alert id. |

**Body** (application/json): [`SilenceRequest`](#silencerequest)

**Answers**

- `200` (application/json): [`AlertInfo`](#alertinfo)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `DELETE /api/v1/alerts/{id}/silence`

End a silence early. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `id` (required) | path | number | Alert id. |

**Answers**

- `200` (application/json): [`AlertInfo`](#alertinfo)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## Shapes

The JSON bodies the operations above take and return.

### `AlertDetail`

| Field | Type | |
|---|---|---|
| `alert` | [`AlertInfo`](#alertinfo) |  |
| `events` | list of [`AlertEvent`](#alertevent) | Newest first (the last 100). |

### `AlertEvent`

| Field | Type | |
|---|---|---|
| `alert` | number |  |
| `at` | time (RFC 3339) |  |
| `by` (optional) | text or null | Who acknowledged or silenced it. |
| `failed` | number |  |
| `id` | number |  |
| `key` | text |  |
| `kind` | text | `fired`, `escalated`, `reminded`, `recovered`, `acknowledged`, `silenced`, `unsilenced`. |
| `sent` | number | Its notifications: sent, still to send (waiting for quiet hours to end, or being retried), and given up on. |
| `severity` (optional) | text or null |  |
| `state` (optional) | text or null | The state then (for `recovered`: what it recovered from). |
| `summary` (optional) | text or null |  |
| `waiting` | number |  |

### `AlertInfo`

| Field | Type | |
|---|---|---|
| `acknowledged_at` (optional) | time (RFC 3339) or null |  |
| `acknowledged_by` (optional) | text or null |  |
| `destination` (optional) | text or null | The destination; for a certificate, `host:port`. |
| `id` | number |  |
| `interface` | text | The interface; for a certificate, its resource; for the engine's own, its server. |
| `key` | text | `iface:<interface>`, `dest:<interface>/<destination>`, `cert:<resource>:<host>:<port>` or `engine:<server>` (the engine's own, 1.2.10). |
| `last_notified_at` (optional) | time (RFC 3339) or null | When people were last told (or will be, once quiet hours end). |
| `muted` | true or false | Its interface says `alert: { mute: true }`: nothing is ever sent about it. |
| `notifications` | number | Notifications sent since it fired. |
| `recovering_since` (optional) | time (RFC 3339) or null | Fine again since then, but not for `alerts.settle` yet (it may still reopen). |
| `severity` (optional) | text or null | `warning` or `critical` while open. |
| `silence_reason` (optional) | text or null |  |
| `silenced_by` (optional) | text or null |  |
| `silenced_until` (optional) | time (RFC 3339) or null | Set while silenced: nothing is sent until then. |
| `since` (optional) | time (RFC 3339) or null | Bad since. |
| `state` | text | `ok`, or what is wrong: `error`, `stalled`, `behind` (a destination), `stopped`, `silent`, `missed`, `keyless`, `hotspot` (an interface), `fallback` (a destination), `certificate` (expiring or expired), `hung` (the engine on its server hung and the service ended it). |
| `summary` (optional) | text or null | The health view's words, as of the last check. |

### `AlertsOverview`

| Field | Type | |
|---|---|---|
| `alerts` | list of [`AlertInfo`](#alertinfo) | A page of every interface's, destination's and certificate's alert: open ones first (critical, then oldest), then the rest by key. |
| `configured` | true or false | `alerts:` is in ductus.yaml. Without it nothing is judged or sent. |
| `critical` | number | Of those, critical. |
| `matched` | number | How many match the filters, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `open` | number | Open now, over all of them (what the header counts). |
| `recent` | list of [`AlertEvent`](#alertevent) | The latest events (of the alerts of `interface`, when given; whatever the other filters), newest first, at most 50. |
| `total` | number | Every alert of this engine's, whatever the filters. |

### `ChannelCounts`

| Field | Type | |
|---|---|---|
| `failed` | number |  |
| `last_error` (optional) | text or null |  |
| `sent` | number |  |
| `waiting` | number |  |

### `ChannelInfo`

| Field | Type | |
|---|---|---|
| `email` | list of text |  |
| `failed` | number |  |
| `last_error` (optional) | text or null |  |
| `last_sent_at` (optional) | time (RFC 3339) or null |  |
| `name` | text |  |
| `pagerduty` (optional) | text or null | It opens PagerDuty incidents: where events go (scheme and host; the routing key is a secret and never shown). Since 1.1.7. |
| `sent` | number | Notifications in the last 7 days: sent, still to send, given up on. |
| `sms` | list of text | The phone numbers it texts (since 1.1.7). |
| `waiting` | number |  |
| `webhook` (optional) | text or null | Scheme and host only: the rest of a webhook URL is often its secret. |
| `webhook_format` (optional) | text or null | `json`, `slack` or `teams`. |

### `ChannelsOverview`

| Field | Type | |
|---|---|---|
| `channels` | list of [`ChannelInfo`](#channelinfo) |  |
| `configured` | true or false |  |
| `heartbeat` (optional) | text or null | The heartbeat URL (scheme and host) and how often. |
| `owner_notifications` (optional) | [`ChannelCounts`](#channelcounts) or null |  |
| `owners` | list of [`OwnerReach`](#ownerreach) | Owners named in interface.yaml, when a rule sends to `owner`. |
| `quiet` (optional) | text or null | `"22:00-06:00"` and which severities wait, if set. |
| `repeat` (optional) | text or null | Reminders: `4h`, or none. |
| `smtp` (optional) | [`SmtpInfo`](#smtpinfo) or null |  |

### `ErrorBody`

| Field | Type | |
|---|---|---|
| `error` | text | What went wrong, in plain words. |

### `OwnerReach`

| Field | Type | |
|---|---|---|
| `addresses` | list of text | Where alerts for this owner go; empty: nowhere (no user with that name and an email, not in `owners:`, not an address). |
| `owner` | text |  |

### `SilenceRequest`

| Field | Type | |
|---|---|---|
| `for` | text | How long: `30m`, `4h`, `2d` (at most 30 days). |
| `reason` (optional) | text or null | Why (planned work, a known outage): shown to everyone who sees the alert. |

### `SmtpInfo`

| Field | Type | |
|---|---|---|
| `from` | text |  |
| `host` | text |  |
| `port` | number |  |
| `tls` | text | `starttls`, `tls` or `none`. |
| `username` (optional) | text or null |  |

### `TestResult`

| Field | Type | |
|---|---|---|
| `channel` | text |  |
| `sent` | true or false |  |

