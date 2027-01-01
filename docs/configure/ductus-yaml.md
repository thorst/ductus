# ductus.yaml: the project's settings

`ductus.yaml` sits at the top of the project and holds what applies to every interface in it
and to the engine that runs them: how long messages are kept, where the web UI listens, how
people sign in, the audit log, the site's time zone, alerts, and the engine's own checks. **It's optional**: every
setting has a default, and `ductus init` writes the main ones out so you can see them.

```yaml
# ductus.yaml
ports:
  mllp: 6661-6699
  http: 8080-8099
retention: 7w
quarantined: keep
api:
  listen: 127.0.0.1:7700
isolates:
  heap_mb: 512
require_about: false
```

That is `ductus init`'s file, and also exactly the defaults. Every setting is in the
[reference](../reference/config/ductus.md); this page says what each section is for and when
to change it.

Only the `alerts:` section may use `${NAME}` and `${secret:NAME}`
([environments](environments.md)): mail servers and webhooks differ per environment, but how long
messages are kept and who may sign in shouldn't.

## Ports for new interfaces

[`ports`](../reference/config/ductus.md#ports) is where `ductus new interface` picks a new
interface's port from: the first free one in the range. It doesn't limit anything: each
interface's port is written in its own interface.yaml, and the engine listens on whatever that
says. **Set it** to the ranges your firewall team opened, so new interfaces land inside them with
no new request ([ports and firewalls](../ports.md)). Default: MLLP `6661-6699`, HTTP `8080-8099`.

## How long messages are kept

[`retention`](../reference/config/ductus.md#retention) is how long every interface keeps its
messages, unless its interface.yaml says otherwise: **`1w`, `3w` or `7w`** (the default), or the
same in days (`7d`, `21d`, `49d`).

```yaml
# ductus.yaml, in part
retention: 3w
quarantined: keep
```

- **Why only three:** each window is a set of partitions of the message tables, and old messages
  go by dropping a whole partition at once, which costs nothing however busy the feed. Deleting
  rows one at a time, as engines with any number of days must, slows the busiest tables and
  bloats them ([nuance](../nuances/retention.md#retention-is-1-3-or-7-weeks-not-any-number-of-days-level-1)).
- **Kept at least the window**, and gone within a day (`1w`) or a week (`3w`, `7w`) after it.
- **Nothing waiting is ever deleted.** A message still waiting for a destination past the window
  moves to the held area and is sent when it can be
  ([nuance](../nuances/retention.md#pending-messages-are-never-purged-past-the-window-theyre-held-level-2)).
- **Choose** the window that covers how far back your team looks into problems: `1w` for busy
  feeds nobody looks back on, `7w` where problems surface weeks later (billing, a monthly
  reconciliation). Longer history belongs in the source system or an archive, not here.
- **Shortening it later deletes messages**, so the engine waits for
  `ductus retention confirm <interface>` before it applies; a longer window applies at once
  ([nuance](../nuances/retention.md#shortening-retention-deletes-messages-so-it-needs-a-confirmation-level-2)).

[`quarantined`](../reference/config/ductus.md#quarantined) says what happens to quarantined
messages (ones a destination refused for good, or the code rejected) once the window has passed:
**`keep`** (the default) holds them in the held area until a person resends, corrects or
dismisses them; `purge` lets them go with the rest. Keep is the safe choice: a quarantined
message is a question nobody has answered yet. `purge` suits a feed whose sender resends anyway.
Watch what's held with `ductus retention` and the `ductus_held_messages` metric.

## The archive's windows

[`archive`](../reference/config/ductus.md#archive) (1.3.3) gives the windows of every interface
with `archive: true`, and of the parts an interface's own windows don't give: how long the archive
keeps each message's payload and its index row, with rules by message type and status. Not set:
forever, which is what an archive turned on with no windows anywhere keeps.

```yaml
# ductus.yaml, in part
archive:
  payloads: 1y               # what was received
  index: 7y                  # that it came: who, what type, when, its status
  rules:
    - { status: filtered, payloads: 0, index: 1y }
```

- **An interface's own win**: its `payloads` and `index` where it gives them, and its `rules`
  instead of these (not added to them), so an interface reads whole on its own page.
- **Changing them is a deploy of every interface that uses them**: windows that would delete
  sooner wait for `ductus retention confirm <interface>`, each interface on its own
  ([nuance](../nuances/retention.md#shorter-archive-windows-need-a-confirmation-level-2)).
- **Choose** what your obligations name: a regulator's or a contract's years for the index (that
  a message came, and what it was), less for payloads of the kinds nobody looks back on.
- **The index window is at least the payload window**; `ductus validate` refuses a file where it
  isn't. When an interface's payload window and these index windows clash, the engine raises the
  index window to the payload window and says so in its log.

How the windows work and what to watch: [the archive's windows](../operate/retention.md#the-archives-windows).

## The cold tier's stores

[`cold_stores`](../reference/config/ductus.md#cold_stores) (1.3.6, the official build) names the
object stores the archive's [cold tier](../operate/retention.md#the-cold-tier) moves old segments
to, and `archive.cold` (here, for every archiving interface, or an interface's own) says when and
where:

```yaml
# ductus.yaml, in part
cold_stores:
  offsite:
    s3:
      bucket: hospital-ductus-archive        # made beforehand
      region: us-east-2
      access_key: "${secret:ARCHIVE_S3_KEY}"
      secret_key: "${secret:ARCHIVE_S3_SECRET}"
  nas:
    folder: { path: /mnt/archive/ductus }    # a mounted share, the same path on every engine
archive:
  payloads: 7y
  cold: { after: 90d, store: offsite }       # segments older than 90 days leave Postgres
```

- **Three kinds**: `s3` (Amazon S3, or MinIO, Wasabi, Ceph with their `endpoint`), `azure` (Azure
  Blob Storage: `account`, `container`, `key`) and `folder` (a NAS share mounted on the server).
  Without keys, the engine signs in with what its environment provides (`AWS_ACCESS_KEY_ID`, an
  instance's or pod's role; `AZURE_STORAGE_ACCOUNT_KEY`, a managed identity).
- **Keys in secrets**: `cold_stores` may use `${secret:NAME}` and `${NAME}`, read for the
  environment the engine runs in.
- **The same stores on every engine** that uses the database: a segment's row names its store, and
  each engine reads it through its own ductus.yaml's
  ([nuance](../nuances/retention.md#every-engine-on-the-database-needs-the-same-cold_stores-level-3)).
- **`lock` needs a store that can lock** (1.3.8): an S3 bucket with Object Lock, or an Azure container
  with version-level immutability, never a `folder`
  ([locked archives](../operate/retention.md#locked-archives-worm)).
- **`after` comes before the payloads go**: an `after` at or past `payloads` would move nothing,
  and `ductus validate` refuses it.
- **The community edition** reads the settings and keeps every segment in Postgres, saying so
  (`ductus validate`'s DUC246, and the engine's log).


## The web UI and the API

[`api`](../reference/config/ductus.md#api) is where the REST API and the web UI listen (one port
for both), whether over HTTPS, and who may connect. **By default only this machine can reach
them**: `127.0.0.1:7700`, plain HTTP.

```yaml
# ductus.yaml, in part
api:
  listen: 0.0.0.0:7700
  tls: { certificate: ductus-api }
  allow: [127.0.0.1, 10.1.50.0/24]
```

- **`listen`**: `host:port`, or `off` to run without the API and the web UI (then the command
  line's `status --token`, `drain` and `pause` can't reach this engine either). Listen on the
  server's address, or `0.0.0.0`, for people to use the web UI from their own computers.
  `DUCTUS_API_LISTEN` (or `--api-listen`) overrides it for one engine.
- **`tls`**: the certificate it presents, a `certificates:` entry in resources.yaml. **Needed as
  soon as `listen` isn't this machine only**: the web UI's sign-in cookie is only sent over HTTPS,
  and tokens would otherwise cross the network readable. The start and `ductus validate` warn
  without it ([TLS for the web UI](tls.md#the-web-ui-and-the-api)).
- **`allow`**: the addresses, subnets and host names that may connect (operators', developers',
  the monitoring server). List `127.0.0.1` too, or commands on the server itself are refused.

Every call needs a token or a signed-in person either way: the network settings decide who can
reach the port, not who may do what ([people](people.md)).

By default the API and the console listen on this machine only. Anyone else reaches them once you
set `api.listen` to an address on the network, and then they need `tls`
([nuance](../nuances/drain-and-api.md#the-api-listens-on-this-machine-only-until-you-open-it-level-4)).

## Memory for lookups

[`lookups`](../reference/config/ductus.md#lookups) holds one setting,
[`cache_mb`](../reference/config/ductus.md#lookupscache_mb) (default 64): the most memory the
engine keeps lookups' answers in, for code that says how long one may be used
([caching](../write/lookups.md#caching)). Leave it unless the Overview shows a database asked again
and again for answers still within their time.

## Listeners' connections and `fetch()`

```yaml
# ductus.yaml, in part
listeners: { max_connections: 1000 }                  # the default
fetch: { allow: [lab.example.org, "*.hie.org", 10.20.0.0/16] }
```

[`listeners`](../reference/config/ductus.md#listeners) holds limits every listening port shares;
[`fetch`](../reference/config/ductus.md#fetch), where interface code's `fetch()` may go.

- **[`listeners.max_connections`](../reference/config/ductus.md#listenersmax_connections)** is the
  most connections each listening port holds at once (each MLLP or HTTP port, the API's, the
  link's): past it, a new one is closed unread and logged once a minute. It keeps a flood on one
  port from taking the file descriptors every other interface and the database need. The default,
  1,000, is far above what senders use; raise it for an HTTP API many clients keep connections
  open to ([nuance](../nuances/listeners.md#a-listener-holds-at-most-1000-connections-level-3)).
- **[`fetch.allow`](../reference/config/ductus.md#fetchallow)** lists where interface code's
  `fetch()` may send: host names, `*.` and a domain, addresses, subnets. Anything else, and a
  redirect to anything else, fails with the reason and the message is quarantined. **Without it**,
  code may reach any `http`/`https` address except link-local ones (`169.254.x.x`, where clouds
  answer with the server's own credentials), which are refused always. `api("name")` calls go to
  their resources.yaml URL and aren't held to it. Set it so a release's reviewer reads where
  messages can go in one place, and so code that builds a URL from a message can't be sent
  somewhere a sender chooses ([nuance](../nuances/databases-and-apis.md#fetch-reaches-only-what-fetchallow-lists-and-never-a-link-local-address-level-3)).

## Signing in

[`auth`](../reference/config/ductus.md#auth) sets how people sign in to the web UI and the API:
how long a session lasts (12 hours idle, 7 days at most), the shortest password (12 characters),
how many wrong passwords lock a username (5 in 15 minutes, for 15 minutes), whether people may
make their own API tokens, and a directory (Active Directory, OpenLDAP) to sign in with. The
defaults suit most sites; [People: users, tokens, the directory](people.md) explains each, and
when to change it.

## The audit log

[`audit`](../reference/config/ductus.md#audit) is how long the record of who did what is kept
(sign-ins, resends, edits, pauses, account changes, payload reads) and whether reading a
message's payload is recorded.

```yaml
# ductus.yaml, in part
audit:
  keep: 6y              # the default: HIPAA's usual documentation period
  payload_reads: true   # the default: who looked at patient data
```

- **`keep`**: at least a year, in years (`6y`) or any duration. Six years is the usual HIPAA
  documentation period; ask your compliance office for yours. Older rows are deleted hourly.
- **`payload_reads`**: with patient data, who looked matters as much as who changed. Turn it off
  only where messages hold no personal data. Reading needs the `payloads` permission either way
  ([nuance](../nuances/people.md#payload-reads-are-logged-before-they-are-shown-level-3)).

The audit log and the messages it names are kept for different times: the log for `audit.keep`
(six years), a message for its interface's retention, so an audit row can outlive the payload it
mentions ([nuance](../nuances/people.md#copies-of-payloads-and-the-audit-log-are-kept-for-different-times-level-3)). An engine that crashed shows in the log as a
start whose previous run never stopped ([nuance](../nuances/people.md#a-crash-shows-in-the-audit-log-level-3)).

## The site's time zone

[`timezone`](../reference/config/ductus.md#timezone) is the clock every wall-clock setting is
read on: schedules' `cron`, `monitor` hours and deadlines (`between`, `active_by`, `from`), the
hour of the week each destination learns its normal traffic for, and alerts' quiet hours. The
times in notifications and health summaries ("missed Thu 09:00") are told on it too. An IANA
name: `America/Chicago`, `Europe/Amsterdam`, `Asia/Kolkata`, `UTC`.

```yaml
# ductus.yaml, in part
timezone: America/Chicago
```

- **Default: the server's own zone**, as the operating system says (on Windows, the service
  account's). A site whose servers run on its own clock needs nothing.
- **Set it** when the server doesn't: most containers and many cloud servers run on UTC, and
  there `cron: "0 6 * * *"` runs at midnight in Chicago and `between: "06:00-22:00"` means
  01:00 to 17:00 ([nuance](../nuances/files.md#cron-and-monitor-times-are-on-the-sites-clock-the-servers-unless-you-set-timezone-level-2)).
- **Daylight saving follows the zone's rules**, from the zone database built into the binary, so
  Windows, Linux and a container without zone files agree: a time the clock skips in spring
  runs at the first minute after the gap, a time it shows twice in autumn runs once
  ([nuance](../nuances/files.md#daylight-saving-a-skipped-time-runs-at-the-next-minute-a-repeated-time-runs-once-level-3)).
- **The rules are as new as your Ductus.** Each release carries the IANA database that was
  current when it was built (1.0.2 has 2026f; the release notes say when it changes). Countries change their clocks with a few months' notice. When yours announces a
  change, check that a Ductus release carries it before the change takes effect, and upgrade to
  it. 1.0.2 is the first with British Columbia's, Alberta's and Manitoba's permanent summer time
  (from 1 November 2026), Cuba's and Morocco's 2026 changes. Earlier versions read those zones'
  clocks an hour off from those dates.
- **A schedule can name its own** (`schedule: { cron: "0 6 * * *", timezone: America/New_York
  }`) for a partner in another zone ([schedules](sources.md#schedules)). Monitor hours and quiet
  hours are the site's: there's one per engine.
- **Changing it** takes a restart or a handover like any ductus.yaml change. Schedules lose no
  run (the last run is kept as a moment, not a clock time), but the learned normals per hour of
  the week shift by the difference until a few weeks relearn them
  ([nuance](../nuances/monitoring.md#changing-timezone-shifts-what-each-hour-has-learned-level-3)).

## Alerts and owners

[`alerts`](../reference/config/ductus.md#alerts) says where notifications go (a mail server,
channels: email lists and chat webhooks), which health states alert and how badly, and when to
remind and to stay quiet. [`owners`](../reference/config/ductus.md#owners) gives the address of
owners that aren't accounts (a team's mailing list, by the name interfaces give). Nothing alerts
until you write rules: [Alerts and owners](alerts.md) is the whole story.

## The engine's own connection checks

[`doctor`](../reference/config/ductus.md#doctor) is what the engine checks by itself, as
`ductus doctor` would: **every six hours, only as far as each server's certificate** (DNS, TCP,
the TLS handshake; nothing logs in). That's what makes certificates alert 30, 14 and 7 days
before they expire, including the ones of servers the engine connects to.

```yaml
# ductus.yaml, in part
doctor:
  schedule: 6h          # the default; `off` to turn it off
  mode: certificates    # the default; `full` also logs in
```

- **`mode: full`** also logs in to each database, SFTP server and the directory, so a changed
  password is noticed before a message needs it. Use it where the servers' owners agree to a
  login every `schedule` (a service account's logins show in their logs).
- **Turn it off** only if something else watches every certificate the engine connects to.
- The first check runs a minute or two after the engine starts, at a random moment, so engines
  started together don't check together
  ([nuance](../nuances/certificates.md#the-engine-checks-certificates-by-itself-and-logs-in-to-nothing-level-2)).

## The engine's own tables

[`database`](../reference/config/ductus.md#database) says who maintains the engine's tables in
Postgres. By default the engine does: every hour it reads Postgres's statistics of its own tables
and runs what they call for, what holds a table only in the window.

```yaml
# ductus.yaml, in part
database:
  maintenance: auto        # the default; `report`: it says what's needed and runs nothing
  window: "01:00-05:00"    # the default: when it may compact a partition or rebuild an index
```

- **`maintenance: report`** where a DBA team runs all maintenance on the server: the Database page,
  `GET /database` and `ductus doctor` give them the statements.
- **`window`**: your quietest hours, on `timezone`'s clock.

[The database's health](../operate/database.md) is the whole story.

## Memory for interface code

[`isolates.heap_mb`](../reference/config/ductus.md#isolates) is the memory limit, in MB, of each
copy of the JavaScript engine that runs interface code (an *isolate*). Default: `512`.

There is one isolate per thread of the shared pool (one thread per CPU core, or
`DUCTUS_THREADS`), and one per worker of each interface with `isolation: dedicated`. So interface
code can use up to about `heap_mb` × (threads + dedicated workers) in all; most interfaces use
a few MB, so that's a ceiling, not what you'll see.

- **Code that fills its isolate** is stopped, its message quarantined and its interface stopped
  until a restart. The engine and every other interface keep running.
- **In the shared pool the limit is shared** by every interface on the thread, so the one that
  runs out isn't always the one that filled it: a cache in another interface that only grows
  ([nuance](../nuances/runaway.md#the-heap-limit-is-shared-by-everything-in-an-isolate-level-4),
  [what you keep is what costs](../nuances/transforms.md#short-lived-objects-are-cheap-what-you-keep-is-what-costs-level-4)).
- **Raise it** for code that holds a lot on purpose (a large lookup table loaded once), or give
  that interface `isolation: dedicated` with its own isolates. **Lower it** on a small server
  with many cores, so the ceiling fits in its memory.

[`isolates.superseded_mb`](../reference/config/ductus.md#isolates) is how much *replaced* code an
isolate may hold. Default: `64`. A deploy or reload in place loads an interface's new code
beside the old, and an isolate never lets go of code it loaded: about 14 KB plus 16 times the
files' size stays behind per version replaced. Once a thread's count passes `superseded_mb`, the
engine gives that thread a fresh isolate on its own, right after the deploy: a new thread loads
every interface of the old one, they move over one at a time between messages, and the old
thread ends with its memory. So an engine deployed to many times a day stays the same size
without a restart.

- **What it costs:** every interface on that thread starts with fresh module-level state, as at
  a restart (a module-level cache is empty again,
  [nuance](../nuances/releases.md#a-thread-that-holds-too-much-replaced-code-gets-a-fresh-isolate-and-its-interfaces-start-over-level-3)),
  and each pauses while it moves, as for a deploy in place. The log says `renewed: …` with the
  time it took and the longest pause.
- **When:** at the default, after roughly 2,000 deploys of a 1 KB interface on one thread; a pool
  thread running 125 interfaces each deployed daily, every two to three weeks.
- **Lower it** on a small server (the memory comes back sooner); **raise it** to renew less often
  where memory is plentiful. Example: `isolates: { superseded_mb: 128 }`.

## Insisting on documentation

[`require_about`](../reference/config/ductus.md#require_about) makes `ductus validate` fail, not
only warn, when an interface doesn't name the application or vendor on each side in its
`about:`. That's what lets `ductus impact --vendor "Epic Systems"` answer "what does this
vendor's outage touch?" completely. **Turn it on** once the existing interfaces are documented,
so every new one must be. Default: `false`.
