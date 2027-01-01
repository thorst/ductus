# The console (web UI)

The engine serves its web UI on the same address as its REST API:
[`api.listen`](../reference/config/ductus.md#api), `http://127.0.0.1:7700/` by default. Nothing is
installed on anyone's desktop, and there's no second port: whoever can reach the API can open the
console in a browser.

## Getting to it

- **On the server itself** it works as installed: `http://127.0.0.1:7700/`.
- **From people's desks** it needs the API on the network, which means TLS: `api.listen:
  0.0.0.0:7700` with `api.tls` (the browser's sign-in cookie is only sent over https, or to
  localhost) and an `allow:` list of the networks your team works from
  ([nuance](../nuances/web-ui.md#the-ui-works-over-https-or-at-localhost-on-the-engines-own-server-level-4),
  [the API on the network](../configure/ductus-yaml.md#the-web-ui-and-the-api)).
- **Signing in** is with a username and password (local accounts, or the directory with
  `auth.ldap`), or with an API token ([people](../configure/people.md)). What you see and may do
  follows your role: **viewer** reads; **operator** also pauses, resends, edits, dismisses,
  drains and runs connection checks; **admin** also manages users and tokens. Reading message
  **payloads** is a permission of its own (`payloads`), and so is the **audit** log (`audit`):
  a role alone doesn't give them ([nuance](../nuances/people.md#reading-payloads-is-a-permission-not-part-of-a-role-level-4)).
- **Live**: the header shows "Live" while the console gets the engine's updates as they happen;
  "Offline" means it lost the engine (stopped, or the network), and it reconnects by itself.

## The pages

The menu has three groups: the day to day first, then reports, then the engine itself.

### Find: the box on every page

**Find anything…** in the header (1.4.2) searches everything the project says, except messages:
interfaces, destinations, [assets](#reports-impact-assets-owners-documentation-storage), owners,
applications and vendors by name, each leading to its page; and, for operators and admins,
variables and secrets by name, and settings and code by line, with the file and line number.
**Ctrl+K** (⌘K on a Mac) goes to the box from any page. On a phone it's the magnifying glass.

Type any part of a name, a host, a port, a table or a field: `6661`, `lab01`, `patient_db`,
`sunquest`. With more than one word, all of them have to be there, in any order; capitals don't
matter. The page shows the first five of each kind; **Show all** lists one kind in full, and the
address keeps the search, so it can be sent to a colleague.

- **A viewer finds names only**, and the page says so: settings name internal hosts and paths, and
  code can hold anything.
- **A secret's value is never shown or searched**, a password typed into a file by mistake included
  ([what is hidden, and what isn't searched](../nuances/web-ui.md#find-hides-what-may-be-a-secret-and-never-looks-in-messages-level-2)).
- **For a message**, by key, control id or text, use [**Search**](messages.md#finding-a-message).

The command is [`ductus find`](../configure/index.md#finding-where-something-is-ductus-find); the
API, `GET /find`.

### Overview

The engine at a glance: what needs attention (the worst first), open alerts, certificates
expiring, and other engines sharing the database. Start a shift here. A cluster member (the
official build's [clustering](high-availability.md#a-cluster-engines-that-share-interfaces-official-build)) shows a
**Cluster** card: every member, what it runs and how many lanes it reads, its role and pools. "Cut off from the database"
across the top means the engine lost its database connection: it's still receiving, and sending
waits until it's back ([nuance](../nuances/engines.md#losing-the-database-connection-pauses-sending-not-receiving-level-3)).

### Interfaces

Every interface with its health, source, how many messages wait and are quarantined, when it
last received, and its owner; worst first. **Mine** shows the interfaces you own (an operator who
owns something starts there). Filter by name, owner, host or port, tick **Only those needing
attention**, or pick a documentation field's value.

### An interface

**Overview**: who sends and who receives (`about:`), for an HTTP interface an **OpenAPI** button
that downloads the document its callers need ([who may call](../configure/sources.md#who-may-call-how-often-with-what-body)),
each destination's card (health, waiting,
quarantined, last sent, its pause and reason, its paused keys; **Pause** / **Resume**, **Pause a
key** ([one patient](cli.md#pause-one-key)) and **Resend a period**, with a Preview of what would
go first ([resend a period](resend.md#resend-a-period-to-one-destination))), the interface's open
alerts, counts and timings since the engine started, its tests as the gate last ran them for the
running release (release mode: [the Tests card](releases.md#from-the-web-ui-the-releases-page)),
and its documentation fields.

**Flow**: where the interface's messages go and where their time goes, since the engine
started: what it received, and per destination what's waiting, what it sent, filtered and
quarantined, its in/out per minute, and a bar of its stages (receive, wait, code, send) at p50,
p95 or p99, with the database and API calls code makes below
([where the time goes](monitoring.md#where-the-time-goes-the-flow-view)).

**Try**: run a message through the interface's code on the engine and see what each destination
would do, sending nothing: paste one or start from a fixture, then **Run**. **Save as fixture**
keeps it as a test. Needs the `payloads` permission; each try is in the audit log
([the Try tab](../write/debugging.md#from-the-console-the-try-tab)).

**Messages**: the interface's messages, newest first, filtered by status. Each row opens the
message. Finding a message by its content (an MRN, a name) isn't there yet:
[the message store and search](messages.md#finding-a-message).

### A message

What was received and what each destination did with it:

- **Payload**: the message as received, with each HL7 field's path shown as you point at it
  (`PID-3.1`). Needs the `payloads` permission, and opening it is logged *before* it's shown
  ([nuance](../nuances/people.md#payload-reads-are-logged-before-they-are-shown-level-3)).
- **Destinations**: per destination, its status, attempts, error and when it was sent, and what
  it was sent (recomputed by running its code again, unless it has `save_output: true`). A
  delivery its destination sent to its [fallback](../configure/destinations.md#when-the-receiver-is-down-fallback-and-hold_after)
  says "to its fallback" under its status.
  **Resend** (a quarantined delivery), **Replay** (a sent or filtered one), **Dismiss**.
- **Edit and resend**: a corrected copy, sent to the destinations you choose.
- **Try with today's code** (whoever may read the payload): opens the interface's Try tab on this
  message, showing what each destination would do with it now beside what it did then
  ([the Try tab](../write/debugging.md#from-the-console-the-try-tab)).
- **Debug in VS Code** (whoever may read the payload): opens the message in VS Code with the
  [Ductus extension](../write/vscode.md#debug-this-message), which runs it through *your* copy of
  the interface's code under the debugger, sending nothing (`ductus try --message --from
  --inspect`). The read is logged here as any payload read. Without the extension, the link does
  nothing; the command it stands for is in [debugging](../write/debugging.md#one-message-ductus-try).
- **Who viewed the payload** and **History**: every read, resend, edit and dismissal, with who,
  when, and the reason.
- **Came over the Ductus link**, for a message a link brought: the sending engine, its interface
  and message id, how long the hop took, and where a relayed message was first received
  ([where a message came from](../configure/link.md#where-a-message-came-from)). **Signed on the
  way**, when its engines sign: whether that's proven, and who changed it
  ([prove it](../configure/link.md#prove-it-sign-and-signed)).

What each action does exactly: [resend, replay and correct](resend.md).

### Quarantine

Every quarantined delivery across the interfaces you can see, filtered by interface and
destination, with the reason. Select many and **resend** or **dismiss** them in one go, after
fixing what caused them.

### Alerts

What's open (acknowledge it to stop the reminders; silence it for a while), what's silenced,
the history, and each channel: where it sends (addresses, a webhook's host, PagerDuty, the
numbers it texts), how many were sent or failed, the last error, and **Test**
([alerts in practice](alerts.md)).

### Hotspots

Where each destination's backlog sits: the lanes messages wait in, each lane's first message
(its key, age, attempts and last error), and what it means ("blocked by message 1234: look at
this message", "every worker blocked: the receiver is down")
([hotspots](monitoring.md#where-a-backlog-sits-hotspots)). Opened for one interface (from its
page, or a *hotspot* state), it starts with **Traffic**: where its latest 1,000 messages went, per
lane and worker, its busiest keys and, in a cluster, which member reads the busy lanes
([traffic](monitoring.md#where-messages-arrive-traffic)).

### Reports: Impact, Assets, Owners, Documentation, Storage

- **Impact**: which interfaces a vendor, application or host touches, and who owns them: the
  first question when a vendor reports a breach or a VPN changes.
- **Assets** (1.4.1): everything interfaces share: each database, API, SFTP server, directory,
  certificate and key in resources.yaml, and each shared code file, with how many interfaces use it,
  its owner, the messages a day those interfaces receive (the average of the last 7 whole days) and
  when its certificate or key ends. Filter by kind or to **Only those nothing uses**
  ([what "unused" can't see](../nuances/impact.md#unused-means-nothing-in-this-projects-files-names-it-level-2)). Open one before changing it: every interface that uses it and
  how, those they feed through routes, **Who to tell** (the owners), and the version each runs.
  A shared file's page lists its **Exports** too (1.4.4): each function and constant with the
  interfaces that use it, deprecated ones struck through with what to use instead, and those nothing
  uses; operators and admins also see how each is declared ([changing shared code](../write/index.md#changing-or-removing-shared-code)).
  Resource names on the Owners page, an interface's Flow tab and the engine's own certificates on
  Connections link to it. The command is
  [`ductus assets`](../configure/resources.md#what-uses-an-entry-assets).
- **Owners**: who owns what, and whether each owner reaches a person; **Update** previews moving
  ownership from one person to another (a patch for the project, not a change in place).
- **Documentation**: the company's own documentation fields for every interface, destination
  and resource, and which are missing.
- **Storage** (1.3.5): what each interface stores a day, by message type (today so far, and the
  last 7 and 28 days' averages), the hot store on disk and the size it settles at at that rate, and
  each archive's size now and in 30, 90 and 365 days
  ([how much space](retention.md#how-much-space)).

### Engine: Retention, Database, Drain, Connections, Releases, Users, Tokens, Audit, License

- **Retention**: each interface's retention, changes in progress, shorter values waiting for a
  confirmation (type the interface's name to confirm), what the held area keeps, and what goes in
  the next 7 days (**Upcoming**: partitions that drop, archives' purges)
  ([retention and storage](retention.md)).
- **Database**: the health of the engine's own tables: a score, each finding with the statement
  that fixes it (which the engine runs itself with `maintenance: auto`), what's waiting and since
  when, what the last hourly run did, the largest tables and indexes, and the slowest statements
  ([the database's health](database.md)).
- **Drain**: stop taking new messages and deliver what's stored, before a server move or a change
  that needs empty queues; **Stop when drained** ([drain](cli.md#drain-before-a-change)).
- **Connections**: `ductus doctor` from the engine's own server (**Check now**), the last
  scheduled checks, and every certificate the engine presents or connects to, with its expiry.
- **Releases**: what this engine runs and this environment's rules, the releases stored here
  (where each went, its checks), what ran here; a release's page says what it would change here
  and shows its checks' reports. With the `deploy` permission: upload, **Check against**,
  **Deploy…** (check first, then deploy reusing that check, now or **At a time**), the deploys
  scheduled here with **Cancel**, **Roll back to it…**, download, and
  **Bring here** from the engine this one pulls from
  ([the Releases page](releases.md#from-the-web-ui-the-releases-page)).
- **Users** and **Tokens** (admins): accounts, roles, permissions, lockouts; API tokens.
- **Audit** (the `audit` permission): who did what, filtered by person, action, interface or
  message.
- **License**: which build this is and, on the official build, the license in force, when it
  ends, and (admins) **Install a license file**; a banner above every page says when one is
  ending or has lapsed ([editions and license files](license.md)).
- **API reference**: every REST operation, with who may call it.

### Your account

Your role and permissions, your password (local accounts), **My activity** (your own audit
rows), and the appearance: light, dark, high contrast, or your own colors.

The theme and colors are saved with your account, so they follow you to any browser
([nuance](../nuances/people.md#theme-and-colors-follow-the-account-level-1)); a palette of your own may be hard to read, and the
check warns but never stops you ([nuance](../nuances/web-ui.md#your-own-colors-can-be-unreadable-on-purpose-level-1)). A session acts as whoever
signed in, ends after 12 hours unused or 7 days, and at once when the account is disabled
([nuance](../nuances/web-ui.md#a-console-session-acts-as-whoever-signed-in-level-2)).

## What the console can't do

Change the project: interfaces, code and settings live in Git and are deployed
([the project](../configure/index.md)). The console operates what's deployed; it doesn't edit it.
That keeps every change reviewed and versioned, and is why ownership moves are previews.
