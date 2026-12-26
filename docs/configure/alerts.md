# Alerts and owners

The engine judges every interface and destination every 15 seconds. When one is in a state your
rules name (stalled, behind, silent…), it **tells people once**, reminds them while nobody has
acknowledged it, tells them again if it gets worse, and says when it's fine again. **Nothing
alerts until you write rules**: until then, states show in the web UI only.

All of it is the [`alerts`](../reference/config/ductus.md#alerts) section of ductus.yaml, the one
section read per environment (so test and production can mail different people, and webhook
URLs can be secrets):

```yaml
# ductus.yaml, in part
alerts:
  smtp:
    host: smtp.hospital.org
    from: ductus@hospital.org
    username: ductus@hospital.org
    password: ${secret:SMTP_PASSWORD}
  channels:
    oncall: { email: interfaces-oncall@hospital.org }
    chat: { webhook: { url: "${secret:TEAMS_WEBHOOK}", format: teams } }
  rules:
    - { when: [error, stalled, stopped, hung], severity: critical, to: [oncall, chat] }
    - { when: [behind, fallback, silent, missed, keyless, hotspot, certificate, database], severity: warning, to: [chat] }
  repeat: 4h
  quiet: { between: "22:00-06:00", severities: [warning] }
  heartbeat: { url: "${secret:HEARTBEAT_URL}", every: 5m }
```

## Channels: where alerts go

A **channel** is a name rules send to: an email list, a chat webhook, a PagerDuty service, phone
numbers to text, or several of them.

- **Send to teams, not people**: a team's mailing list or chat channel. People change jobs, go on
  leave and sleep; a team's list doesn't.
- **Email** needs `smtp`: your organization's relay or submission server, verified by its
  certificate (`tls: starttls` on 587 by default, `tls` on 465, `none` only for a relay on the
  same network segment). Ask the mail team to let `from` through their filters.
- **Webhooks**: `format: teams` (a Microsoft Teams Workflows webhook), `slack` (also Mattermost,
  Rocket.Chat), or `json` (every field, for your own incident tool). A webhook's URL is its own
  password, so keep it in a secret
  ([nuance](../nuances/alerts.md#webhook-urls-are-secrets-level-2)).
- **PagerDuty**: `pagerduty: { routing_key: "${secret:PAGERDUTY_KEY}" }`, the integration key of
  an "Events API v2" integration on a PagerDuty service. An alert opens an incident when it fires,
  updates it when it gets worse, and resolves it when it recovers; PagerDuty's own schedules and
  escalation page the person on call. `url:` sends to the EU service
  (`https://events.eu.pagerduty.com/v2/enqueue`). Reminders aren't sent there: PagerDuty repeats
  on its own ([nuance](../nuances/alerts.md#pagerduty-keeps-its-own-incident-acknowledge-it-there-level-2)).
- **Text messages**: `sms: ["+15551234567"]`, numbers in international form, through the service
  in `alerts.sms`: Twilio, or AWS SNS. A text carries the alert's one-line title
  ([nuance](../nuances/alerts.md#a-text-message-carries-the-headline-only-level-1)); send texts for
  critical rules only.

  ```yaml
  # ductus.yaml, in part
  alerts:
    sms: { twilio: { account: AC0123456789abcdef, token: "${secret:TWILIO_TOKEN}", from: "+15550100" } }
    # or: sms: { sns: { region: us-east-1, access_key: AKIAIOSFODNN7EXAMPLE, secret_key: "${secret:AWS_SECRET_KEY}" } }
    channels:
      pager: { pagerduty: { routing_key: "${secret:PAGERDUTY_KEY}" } }
      phones: { sms: ["+15551234567", "+15557654321"] }
  ```

  SNS needs an IAM user's key with `sns:Publish`
  ([nuance](../nuances/alerts.md#aws-sns-takes-a-key-not-the-servers-role-level-2)). Each number
  is its own delivery, so a number that fails doesn't text the others twice.
- **Try one** without an engine: `ductus alerts test oncall` sends a test notification now. To a
  PagerDuty channel it opens a test incident and resolves it at once.

## Rules: what alerts, and how badly

Each rule names states (`when`), a `severity`, and channels (`to`). A state is matched by the
**first** rule that names it; a state no rule names doesn't alert, and `ductus validate` says
which.

| State | Means | Usually |
|---|---|---|
| `error` | A destination has quarantined messages someone must look at | critical |
| `stalled` | A destination has had messages waiting over a minute and sent none: its receiver is down, or a message keeps failing; or its `hold_after` held it (a person has to resume it) | critical |
| `stopped` | An interface's code was stopped (it ran away, or ran out of memory) | critical |
| `behind` | A queue is past its `monitor.behind` | warning |
| `fallback` | A destination's receiver is down and its messages go to its [`fallback:`](destinations.md#when-the-receiver-is-down-fallback-and-hold_after) instead: nothing waits, but the receiver isn't getting them | warning |
| `silent` | Nothing received within `monitor.active_within` | warning, or critical for a core feed |
| `missed` | Nothing received by `monitor.active_by` | warning |
| `keyless` | An interface's ordering or dedupe keys read empty in most of its latest messages (`monitor.empty_keys`, on by default): usually a key path that doesn't match the sender's messages | warning |
| `hotspot` | One lane of an interface carries most of its latest messages (`monitor.hotspot`, on by default): usually one key sending far more than the rest, so its messages go one at a time ([traffic](../operate/monitoring.md#where-messages-arrive-traffic)) | warning, or none: it's about the traffic, not a fault |
| `certificate` | A certificate the engine presents or connects to nears expiry (30, 14, 7 days) or expired (always critical) | warning |
| `hung` | The engine on a server hung (its scheduler stopped, or its process did) and the service ended it and started it again ([the watchdog](../nuances/engines.md#a-hung-engine-is-ended-after-30-s-and-started-again-level-3)). One alert per server (`engine:<server>`), raised by the engine's next start and fine again an hour after the last hang. A hang is a defect: send us its report (`ductus report hang`; [what a hang leaves](../nuances/engines.md#a-hang-leaves-a-report-and-a-third-within-10-minutes-leaves-the-service-stopped-level-3)) | critical |
| `database` | Maintenance the engine's own tables need has waited a day: with `database: { maintenance: auto }` the engine couldn't do it (it kept failing, its deliveries were behind each time, or the work needs its window and the window never came while it ran); with `report`, nobody ran the statement. One alert for the database (`database`), whichever engines share it; fine again once the work is done. The [Database page](../operate/database.md) lists each task with its statement | warning |

`behind`, `silent` and `missed` need an interface's [`monitor`](keeping-and-watching.md#whats-expected-monitor)
settings: nothing is expected until you say so (`keyless` is on by default for interfaces with
keys, and `hotspot` for interfaces with an `ordering.key` and at least 2 lanes; `fallback` comes with a destination's
`fallback:`). **A paused destination never alerts** (it's paused
on purpose; one its `hold_after` paused is *stalled*), and an alert that's open when someone pauses stays open, quietly, until it's resumed
([nuance](../nuances/alerts.md#a-pause-never-alerts-and-holds-an-alert-open-level-2)).

- **`warning`**: worth knowing today; held during quiet hours. **`critical`**: act now; never
  held. A warning that becomes critical is told again. On Windows a critical alert is also in the
  Event Log (1020).
- **`repeat`** (default `4h`): while an alert is open and unacknowledged, its recipients are
  reminded this often; `0` never. **Acknowledging** it on the Alerts page stops the reminders until
  it gets worse or recovers. Acknowledging isn't fixing, and silencing isn't pausing
  ([nuance](../nuances/alerts.md#silencing-is-not-pausing-and-acknowledging-is-not-fixing-level-1)).
- **`settle`** (default `2m`): how long a state must be fine before its alert is over, so a
  receiver flapping up and down is one alert, not dozens. **`recovery`** (default on) tells the
  recipients when it is.
- **`quiet`**: hours when warnings wait until morning; one that comes and goes in the night is
  never sent, only kept in the history. Keep `critical` out of `severities`
  ([nuance](../nuances/alerts.md#quiet-hours-hold-warnings-until-morning-critical-ones-never-wait-level-2)).
  The hours are on ductus.yaml's [`timezone`](ductus-yaml.md#the-sites-time-zone), by default
  the server's zone.
- **`certificates.warn_before`** (default `[30d, 14d, 7d]`): the steps before a certificate expires.
  Make the first long enough for your slowest renewal (a vendor's CA, a change board).

## Owners as recipients

`to: owner` in a rule, or an interface's [`alert.to`](keeping-and-watching.md#who-hears-alert),
also tells whoever owns the interface or destination: its `owner`, else `about.owner`
([nuance](../nuances/alerts.md#who-owner-is-level-2)). An owner who is an account is mailed at the
account's email; one written as an address is mailed at it; a team without an account gets its
address from [`owners`](../reference/config/ductus.md#owners):

```yaml
# ductus.yaml, in part
owners:
  Lab Systems: { email: lab-systems@hospital.org }
```

**Lead with team channels, and add `owner` where a person should hear directly** (an interface
one analyst built and looks after, a certificate one person renews). Owners change; a rule that
sends only to owners goes quiet when one leaves, which is why `ductus owners --check` fails on an
owner that reaches nobody ([owners](about.md#owners)).

## The heartbeat: when the engine itself is down

An engine that is down, or can't reach its database, can't send alerts. `heartbeat` calls a URL
every `every` (default 5 minutes) while the engine runs, for a service **elsewhere** that raises
its own alarm when the calls stop: healthchecks.io, Better Stack, Uptime Kuma, or a monitoring
tool's push check. Set its grace period to about twice `every`. **Set it in production**: it's the
only way anyone hears that the engine is gone
([nuance](../nuances/alerts.md#an-engine-that-is-down-sends-nothing-use-the-heartbeat-level-2)).

## What to know

- **Notifications are sent at least once**: through an outbox in the database, retried until the
  channel takes them. A failing channel shows on the Alerts page, not as another alert
  ([nuance](../nuances/alerts.md#notifications-are-sent-at-least-once-and-a-failing-channel-only-shows-in-the-ui-level-3)).
- **After a start**, states the engine hasn't watched for a minute yet don't alert, so a restart
  doesn't page everyone ([nuance](../nuances/alerts.md#a-restart-doesnt-alert-on-what-it-hasnt-watched-yet-level-3)).
- **It costs little**: 35 ms a round at 1,001 interfaces, measured
  ([nuance](../nuances/alerts.md#judging-alerts-costs-little-and-runs-all-the-time-level-4)).
- **History** (what fired, who was told, who acknowledged) is kept a year (`alerts.keep`).
- An interface can add recipients (`alert: { to: [...] }`) or be muted (`alert: { mute: true }`):
  [keeping and watching](keeping-and-watching.md#who-hears-alert).
