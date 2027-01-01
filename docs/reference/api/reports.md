# Reports

Impact, owners, connection checks and the database's health.

## `GET /api/v1/assets`

Everything interfaces share, a page at a time: resources.yaml's databases, APIs, SFTP servers, directories, certificates and keys, and shared code, each with how many interfaces use it, who owns it, and how many messages a day pass through those that do. `q` searches the kind, name, application, vendor, owner and hosts. `GET /assets/detail` says which interfaces.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |
| `kind` | query | text | Only one kind: `database`, `api`, `sftp`, `ldap`, `certificate`, `pgp` or `code`. |
| `unused` | query | true or false | Only those nothing uses. |

**Answers**

- `200` (application/json): [`AssetPage`](#assetpage)
- `400` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/assets/detail`

One shared thing: every interface that uses it and how, those they feed through routes, who owns them, and the messages a day behind each: what to know before changing it or taking it down. A page of interfaces at a time; `q` searches their names, owners and how.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `kind` (required) | query | text | `database`, `api`, `sftp`, `ldap`, `certificate`, `pgp` or `code`. |
| `name` (required) | query | text | Its name in resources.yaml, or a shared file's path (`lib/codes.ts`). |
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |

**Answers**

- `200` (application/json): [`AssetDetail`](#assetdetail)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/certificates`

Every certificate the engine connects to, as its last check saw it (read even when this server doesn't trust them), every one it presents and every OpenPGP key interfaces use (`side: ours`, as loaded), a page at a time with counts over all of them, and when the engine checks next by itself. `q` searches the resource, host, subject and issuer.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |
| `side` | query | text | Only `remote` ones (servers the engine connects to) or only `ours`. |
| `renew` | query | true or false | Only those that need renewing: expired, or within the first warn day. |

**Answers**

- `200` (application/json): [`CertificatesOverview`](#certificatesoverview)
- `400` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/database`

The engine's database health: what its last hourly look at its own tables found.

**Who may call it:** anyone signed in (a person or a token).

**Answers**

- `200` (application/json): [`DatabaseHealth`](#databasehealth)

## `GET /api/v1/docs`

The company-defined documentation fields and every interface's, destination's and resource's values, a page at a time. Read-only: the project's files are the source of truth.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |
| `level` | query | text | Only this level: `interface`, `destination` or `resource`. |
| `interface` | query | text | Only this interface's own entry and its destinations'. |
| `field` | query | text | With `value`: only entries whose field of this key has `value` (`__no_value__` for none). |
| `value` | query | text |  |
| `missing` | query | true or false | Only entries missing a required value. |

**Answers**

- `200` (application/json): [`DocsReport`](#docsreport)
- `400` (application/json): [`ErrorBody`](#errorbody)

## `POST /api/v1/doctor`

Check every connection the engine needs, from its server: DNS, TCP (with the address a firewall request needs), TLS (certificate, expiry), then each system's own login; also the alerts' mail server, webhooks and heartbeat. Never sends anything to a destination. Listening ports aren't checked (the engine holds them). The run is kept (`/doctor/runs`), and the certificates it saw (`/certificates`). Operator.

**Who may call it:** an operator or admin.

**Body** (application/json): [`DoctorRequest`](#doctorrequest)

**Answers**

- `200` (application/json): [`Report`](#report)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/doctor/runs`

The connection checks kept (the last 30), newest first, a page at a time (`limit=1`: the latest). Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the count. |

**Answers**

- `200` (application/json): [`DoctorRunPage`](#doctorrunpage)
- `403` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/doctor/runs/{id}`

One kept connection check's report, as `POST /doctor` returned it. Operator.

**Who may call it:** an operator or admin.

**Parameters**

| | In | Type | |
|---|---|---|---|
| `id` (required) | path | number | The run's id. |

**Answers**

- `200` (application/json): [`Report`](#report)
- `403` (application/json): [`ErrorBody`](#errorbody)
- `404` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/find`

Search everything the project says, except messages (`GET /search` finds those): interfaces, destinations, assets, owners, applications and vendors by name; and, for operators and admins, variables and secrets by name (never a value), settings and code by line. Every word of `q` must be there, ignoring case; with none, nothing is found.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |
| `group` | query | text | Only one group, a page at a time: `interface`, `destination`, `asset`, `owner`, `application`, `vendor`, `variable`, `secret`, `setting` or `code`. Without it, the first 5 of each (or `limit`), and no further pages. |

**Answers**

- `200` (application/json): [`FindPage`](#findpage)
- `400` (application/json): [`ErrorBody`](#errorbody)
- `403` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/impact`

Which interfaces a vendor, application or host touches, how, and who owns them (for a vendor breach or a VPN/IP change), a page of hits at a time with counts over all of them. Exactly one of `vendor`, `application`, `host`; `q` then searches the hits (interface, owner, role, reason).

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `vendor` | query | text | e.g. `Epic Systems` (ignores case). |
| `application` | query | text | e.g. `Sunquest Lab` (ignores case). |
| `host` | query | text | An address, subnet (`10.20.30.0/24`) or host name. |
| `resolve` | query | true or false | Look host names up in DNS (from the engine's server), so names and addresses match. |
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |

**Answers**

- `200` (application/json): [`ImpactReport`](#impactreport)
- `400` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/owners`

Who owns which interface (`about.owner`), destination (`owner` on one someone else owns) and resources.yaml entry, and whether each owner is an account (username, email or display name, ignoring case, or one it had before), a team in `owners:`, or nobody the engine knows. By owner, a page at a time; `q` searches the owner, their account's name and email, and what they own.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |
| `owner` | query | text | Only the owner written exactly so (ignoring case): what moving ownership starts from. |
| `interface` | query | text | Only the owners of this interface or one of its destinations. |
| `unreachable` | query | true or false | Only owners that reach nobody or the wrong person (`disabled`, `several`, `nobody`): what `ductus owners --check` refuses. |

**Answers**

- `200` (application/json): [`OwnersPage`](#ownerspage)

## `GET /api/v1/owners/people`

The accounts that can own things (enabled ones), for choosing a new owner: name and email, by name, a page at a time; `q` searches username, name and email (the picker asks as you type).

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |

**Answers**

- `200` (application/json): [`OwnerPeoplePage`](#ownerpeoplepage)

## `POST /api/v1/owners/reassign/preview`

What moving ownership from one owner to another would change, as `ductus owners reassign --dry-run` shows it, plus a patch to apply in the project's repository. Writes nothing: the interfaces' files are the project's (in git), so the change is made there and deployed. Reads the files as they are on the engine's server now.

**Who may call it:** anyone signed in (a person or a token).

**Body** (application/json): [`ReassignRequest`](#reassignrequest)

**Answers**

- `200` (application/json): [`ReassignPreview`](#reassignpreview)
- `400` (application/json): [`ErrorBody`](#errorbody)

## `GET /api/v1/ports`

What the engine listens on (its interfaces and the API), with TLS and who may connect, by port, a page at a time: the first half of `ductus ports` (`/ports/outbound` is the other). `q` searches the port, host, protocol, interface and route.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |

**Answers**

- `200` (application/json): [`ListeningPage`](#listeningpage)

## `GET /api/v1/ports/outbound`

What the engine connects to (destinations and resources.yaml, its own database first), with TLS, by host, a page at a time: the second half of `ductus ports`. `q` searches the host, port, protocol and what uses it.

**Who may call it:** anyone signed in (a person or a token).

**Parameters**

| | In | Type | |
|---|---|---|---|
| `q` | query | text | Only those with every word of this in them (ignoring case). |
| `before` | query | text | The previous page's `next_before`. |
| `limit` | query | number | Page size, at most 1,000 (default 100); 0 for only the counts. |

**Answers**

- `200` (application/json): [`OutboundPage`](#outboundpage)

## Shapes

The JSON bodies the operations above take and return.

### `AllowedName`

| Field | Type | |
|---|---|---|
| `addresses` | list of text | The addresses let in for it: the last lookup that found some (kept when a later one fails). |
| `checked_at` (optional) | time (RFC 3339) or null | When it was last looked up. |
| `error` (optional) | text or null | Why the last lookup failed, if it did. |
| `name` | text |  |

### `AssetDetail`

One asset, what uses it and what those feed.

| Field | Type | |
|---|---|---|
| `asset` | [`AssetInfo`](#assetinfo) |  |
| `exports` | list of [`AssetExport`](#assetexport) | Shared code: what it exports and who imports each, in the file's order (the first 200). |
| `exports_total` | number | How many it exports in all. |
| `interfaces` | list of [`AssetInterface`](#assetinterface) | A page of them: those that use it by name, then those only fed by them, nearest first. |
| `matched` | number | How many match `q`, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `owners` | list of [`AssetOwner`](#assetowner) | Who to tell: the owners of the interfaces that use it, the most first (the first 100). |
| `total` | number | Every interface that uses it or is fed by one that does. |
| `unowned` | number | Interfaces that use it and name no owner. |
| `versions` | list of text | Shared code: the first 12 hex digits of the SHA-256 of the file's text as the interfaces run it (more than one when they run different texts). |

### `AssetExport`

Something a shared file exports: a function, constant or class (types aren't listed).

| Field | Type | |
|---|---|---|
| `deprecated` (optional) | text or null | What its `@deprecated` comment says to use instead; empty when it says nothing more. |
| `inside` | true or false | The rest of its own file uses it. |
| `interfaces` | number | How many interfaces' code imports it, their own or a shared file they load. |
| `line` | number | Where it's declared in the file. |
| `name` | text |  |
| `others` | list of text | The first 10 files that import it and that no interface loads: its tests, unused code. |
| `shape` (optional) | text or null | Its parameters and result, or its type, as the code writes them: `(code: string): string`. Absent where nothing is written, and for a viewer: a line of code takes an operator or an admin. |
| `unused` | true or false | No interface's code imports it, and its own file doesn't use it. |
| `used_by` | list of text | The first 10 of them by name; searching `interfaces` for the export's name finds them all. |

### `AssetInfo`

| Field | Type | |
|---|---|---|
| `application` (optional) | text or null |  |
| `endpoints` | list of text | The hosts and ports it connects to. |
| `engine` | list of text | What in ductus.yaml uses it: `people sign in with it (auth.ldap)`. |
| `expires` (optional) | time (RFC 3339) or null | The earliest expiry the engine knows of: of the certificate or key itself, or of the certificate its server presents, as last checked. |
| `feeds` | number | How many more those feed through routes. |
| `interfaces` | number | How many interfaces use it. |
| `kind` | text | `database`, `api`, `sftp`, `ldap`, `certificate`, `pgp`, or `code` (a shared file). |
| `messages_per_day` | number | Messages a day its interfaces receive: the average of the last 7 whole days, each interface counted once. An HTTP interface that answers directly (`respond`) stores none and counts none. |
| `name` | text | Its name in resources.yaml, or the shared file's path in the project (`lib/codes.ts`). |
| `owner` (optional) | text or null | Its own `owner:` (shared code has none). |
| `unused` | true or false | Nothing found uses it: no interface, and nothing in ductus.yaml. A name worked out in code (`db(name)`) can't be seen. |
| `unused_exports` | number | Shared code something uses: how many of its exports nothing does. |
| `vendor` (optional) | text or null |  |

### `AssetInterface`

| Field | Type | |
|---|---|---|
| `fed` | true or false | It doesn't use the asset itself: interfaces that do feed it through routes. |
| `how` | list of text | How it uses it (`source`, `destination lab`, `code (lib/patients.ts:12)`); for one that is only fed by those that do, the route to it (`adt → billing`). |
| `interface` | text |  |
| `messages_per_day` | number |  |
| `owners` | list of text | Who to ask about it here: the interface's owner, and a destination's own where that is what uses the asset. |
| `version` (optional) | text or null | The code version it runs (12 hex digits), once the start's deployment is recorded. |

### `AssetOwner`

| Field | Type | |
|---|---|---|
| `interfaces` | number | How many of the interfaces that use the asset are theirs, or have a destination of theirs that uses it. |
| `owner` | text | As written in `owner:`. |

### `AssetPage`

One page of the project's shared things.

| Field | Type | |
|---|---|---|
| `assets` | list of [`AssetInfo`](#assetinfo) | By kind, then name. |
| `kinds` | map of name to number | How many there are of each kind, those with any. |
| `matched` | number | How many match the filters, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `total` | number | Every asset. |
| `unused` | number | How many of all of them nothing uses. |

### `CertificateInfo`

| Field | Type | |
|---|---|---|
| `alert` (optional) | number or null | Its alert (`/alerts/{id}`), when alerts are set up. |
| `chain_earliest` (optional) | text or null | Whose that is, when it isn't the server certificate's (an intermediate). |
| `chain_not_after` (optional) | time (RFC 3339) or null | The earliest expiry in its chain (what counts). |
| `checked_at` (optional) | time (RFC 3339) or null | The last check; ours: now (read from memory). |
| `days_left` (optional) | number or null | Whole days left (UTC dates), counted to the earliest expiry in the chain; negative once expired. |
| `error` (optional) | text or null | Why the last check failed, if it did; ours: why renewed files can't be used (the pair loaded before is still presented). |
| `fingerprint` (optional) | text or null | SHA-256 of the server certificate, hex. |
| `host` | text | Ours: this server's name. |
| `issuer` (optional) | text or null |  |
| `not_after` (optional) | time (RFC 3339) or null | The server certificate's own expiry. |
| `not_before` (optional) | time (RFC 3339) or null |  |
| `pgp` | true or false | An OpenPGP key (a `pgp:` entry, ours: `side` is `ours`), not a certificate: `subject` is its user id, `fingerprint` its own (40 hex digits, as `gpg --fingerprint` shows), and `chain_earliest` the part of it that ends first (`its encryption subkey`). |
| `port` | number | Ours: 0 (see `presented`). |
| `presented` | list of text | Ours: where it is presented (`0.0.0.0:6661 MLLP over TLS (adt)`, `client certificate to hie.example.org:7443 (adt → hie)`); an OpenPGP key: what it's used for (`decrypts files `claims-in` picks up`). |
| `read_at` (optional) | time (RFC 3339) or null | When the certificate shown was read (older than `checked_at` when the last check couldn't). |
| `resource` | text | `empi` (resources.yaml), `alerts.smtp`, `alerts.<channel>`, `alerts.heartbeat`, or `<interface>/<destination>`; ours: the `certificates:` entry. |
| `side` | text | `remote` (a server the engine connects to, as its last check saw it) or `ours` (a pair the engine presents, as it loaded it). |
| `stage` (optional) | number or null | The step of the countdown it is within (a warn day; 0 once expired). |
| `state` | text | `ok`, `expiring` (within the first of `alerts.certificates.warn_before`), `expired`, or `unknown` (never read: not checked yet, or never reachable). An OpenPGP key that never expires is `ok`, with no `days_left`. |
| `subject` (optional) | text or null |  |
| `trusted` (optional) | true or false or null | This server trusts it (none for ours: whether senders do isn't known here). |

### `CertificatesOverview`

| Field | Type | |
|---|---|---|
| `alerting` | true or false | A rule names `certificate` (alerts are sent about them). |
| `certificates` | list of [`CertificateInfo`](#certificateinfo) | A page of them: earliest expiry first; never read ones last. |
| `expired` | number | Over all of them: expired, expiring (within the first warn day) and never read. |
| `expiring` | number |  |
| `last_run` (optional) | [`DoctorRun`](#doctorrun) or null |  |
| `last_scheduled` (optional) | [`DoctorRun`](#doctorrun) or null |  |
| `matched` | number | How many match the filters, on every page. |
| `mode` | text | What those checks cover: `certificates` or `full`. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `schedule_seconds` (optional) | number or null | How often the engine checks by itself, in seconds; none when `doctor.schedule: off`. |
| `total` | number | Every certificate and key listed here, whatever the filters. |
| `unknown` | number |  |
| `warn_before` | list of text | The steps of the countdown, as `alerts.certificates.warn_before` takes them (`30d`). |

### `Check`

The result for one thing the project connects to.

| Field | Type | |
|---|---|---|
| `advice` | list of text | What a failure or warning most likely means, and what to do about it. |
| `certificate` (optional) | [`SeenCertificate`](#seencertificate) or null |  |
| `endpoint` | text | `epic.local:5000 MLLP`, a folder, `0.0.0.0:6661 MLLP`. |
| `outcome` | [`Outcome`](#outcome) | The worst step. |
| `steps` | list of [`Step`](#step) |  |
| `used_by` | list of text |  |
| `what` | text | `database patient_db`, `api empi`, `destination adt → lab`, `listener`. |

### `DatabaseHealth`

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) | When it was read: the last hourly run's (or, before the first, just now). |
| `counted_since` (optional) | time (RFC 3339) or null | Since when index scans are counted (the statistics' last reset, else the server's start). |
| `database_bytes` | number | The database's whole size, and the server's major version. |
| `findings` | list of [`Finding`](#finding) |  |
| `held_back` (optional) | text or null | Why the last run did less than it could (another engine maintains the database now, or this engine's deliveries were behind). |
| `indexes` | list of [`Index`](#index) | The largest indexes (a partitioned index once), and every one a finding names. |
| `indexes_total` | number |  |
| `maintenance` | text | `database.maintenance`: `auto` (the engine runs what's needed) or `report` (it says what's needed). |
| `ran` | list of [`Ran`](#ran) | What the last run did. |
| `score` | number | 100, less 15 for each warning (notes don't count), at least 0. |
| `server_major` | number |  |
| `statements` (optional) | list of [`Statement`](#statement) or null | The 10 slowest statements on average, from `pg_stat_statements`; absent when it isn't installed in the engine's database (docs/operate/database.md says how). |
| `tables` | list of [`Table`](#table) | The largest tables and partitions, and every one a finding names. |
| `tables_total` | number |  |
| `waiting` | list of [`Waiting`](#waiting) | Maintenance found needed and not done yet, oldest first. |
| `window` | text | `database.window`, on the engine's `timezone` clock, and whether it's open now. |
| `window_open` | true or false |  |

### `DocsEntry`

One documented thing and the values it has.

| Field | Type | |
|---|---|---|
| `custom` | map of name to any JSON | Values by field key, as written in `custom:`. |
| `interface` (optional) | text or null | The interface it belongs to; none for a resource. |
| `level` | text | `interface`, `destination` or `resource`. |
| `missing` | list of text | Required fields that have no value here. |
| `name` | text | `adt-lab`, `adt-lab.default`, `api empi`. |

### `DocsField`

A field the company declared in `docs-schema.yaml`.

| Field | Type | |
|---|---|---|
| `applies_to` | list of text | `interface`, `destination`, `resource`. |
| `help` (optional) | text or null |  |
| `key` | text |  |
| `missing` | number | Of those, how many lack it (only a required field can). |
| `of` | number | Entries it applies to, over all of them. |
| `offered` | list of text | What to offer when filtering on it: the declared values of an enum (or list), else the values in use where it applies, sorted (over every entry, not the page). |
| `required` | true or false |  |
| `title` | text | The label, else the key. |
| `type` | text | `text`, `enum`, `date`, `url`, `person` or `list`. |
| `values` | list of text | What an enum (or each item of a list) may be. |

### `DocsReport`

| Field | Type | |
|---|---|---|
| `entries` | list of [`DocsEntry`](#docsentry) | A page of the entries that match: interfaces, then destinations, then resources, each by name. |
| `fields` | list of [`DocsField`](#docsfield) | In the order the file lists them, with counts over every entry. |
| `matched` | number | How many entries match the filters, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `problem_count` | number | How many there are in all. |
| `problems` | list of text | What `ductus validate` would reject (wrong or undeclared values, missing required ones): the first 100. |
| `total` | number | Every entry, whatever the filters. |

### `DoctorRequest`

| Field | Type | |
|---|---|---|
| `interfaces` (optional) | list of text | Only what these interfaces use (the engine's database is always checked). |
| `mode` (optional) | [`DoctorRunMode`](#doctorrunmode) | `full` (the default: logins included) or `certificates` (DNS, TCP and the TLS handshake of what has a certificate; nothing logs in). |
| `timeout_ms` (optional) | number or null | Longest wait per step, in milliseconds (default 5000, at most 60000). |

### `DoctorRun`

| Field | Type | |
|---|---|---|
| `at` | time (RFC 3339) |  |
| `checks` | number |  |
| `failed` | number |  |
| `id` | number |  |
| `mode` | text | `certificates` or `full`. |
| `seconds` | number |  |
| `started_by` | text | `schedule`, or who asked. |

### `DoctorRunMode`

`full`, `certificates`

### `DoctorRunPage`

One page of kept connection checks.

| Field | Type | |
|---|---|---|
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `runs` | list of [`DoctorRun`](#doctorrun) | Newest first. |
| `total` | number | All kept (the last 30). |

### `ErrorBody`

| Field | Type | |
|---|---|---|
| `error` | text | What went wrong, in plain words. |

### `FindPage`

What a search found.

| Field | Type | |
|---|---|---|
| `files` | true or false | The files' text was searched too. False for a viewer: it takes an operator or an admin. |
| `found` | list of [`Found`](#found) | In the groups' order, the best fit first in each. |
| `groups` | list of [`FoundGroup`](#foundgroup) | Every group something was found in, with how many, whichever `group` was asked for. |
| `matched` | number | How many were found: in the `group`, or in all. |
| `next_before` (optional) | text or null | Pass as `before` for the next page of the `group`; absent on the last page, and without `group`. |
| `skipped` | list of text | Files that couldn't be read, so weren't searched. |

### `Finding`

What one finding says.

| Field | Type | |
|---|---|---|
| `automatic` | true or false | The engine will run it (`auto`, and it's ours to run); with `window`, in the window. |
| `code` | text | Its `DOC` code (`CODES`). |
| `severity` | text | `warning` (it costs speed or space now) or `note`. |
| `statement` (optional) | text or null | The statement that fixes it (what the engine runs, with `auto`). |
| `target` | text | The table or index it's about. |
| `text` | text | What was measured, in words. |
| `window` | true or false |  |

### `Found`

| Field | Type | |
|---|---|---|
| `asset` (optional) | text or null | An asset's kind, as `GET /assets/detail` takes it. |
| `detail` | text | An interface's description, what an asset is and where, how often an owner is named; for a setting or code, the line. A value that may be a secret is shown as `…` and never searched. |
| `file` (optional) | text or null | The file it's in, from the project's folder. |
| `group` | text |  |
| `interface` (optional) | text or null | The interface it belongs to. |
| `line` (optional) | number or null | The line in `file`, from 1. |
| `name` | text | Its name; a setting's key (`destinations.lab.mllp.host`); empty for a line of code or a comment. |

### `FoundGroup`

| Field | Type | |
|---|---|---|
| `group` | text | As `group` takes it. |
| `matched` | number | How many were found in it. |

### `ImpactHit`

| Field | Type | |
|---|---|---|
| `endpoints` | list of text | Hosts and ports, listening ports, folders to look at. |
| `interface` | text |  |
| `owner` (optional) | text or null |  |
| `reason` | text | Why it matched. |
| `role` | text | `source`, `destination lab`, `database patient_db`, `api empi`. |

### `ImpactReport`

| Field | Type | |
|---|---|---|
| `affected` | number | Interfaces affected, of `interfaces`. |
| `hits` | list of [`ImpactHit`](#impacthit) | A page of the hits, by interface (each interface's together, in the report's order). |
| `incomplete` | list of text | Interfaces that don't name every system they connect (they may be missing here): the first 100, by name. |
| `incomplete_count` | number | How many there are in all. |
| `interfaces` | number |  |
| `known` | list of text | With no hits for a vendor or application: the names that are known. |
| `matched` | number | How many hits match `q`, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `query` | text | What was looked for, e.g. `vendor "Epic Systems"`. |
| `total` | number | Every hit. |

### `Index`

| Field | Type | |
|---|---|---|
| `bytes` | number |  |
| `leftover` | true or false | The copy an interrupted `REINDEX CONCURRENTLY` left. |
| `name` | text |  |
| `ours` | true or false | Made by Ductus's migrations. |
| `scans` | number |  |
| `table` | text |  |
| `unique` | true or false |  |
| `valid` | true or false |  |

### `ListeningPage`

One page of what the engine listens on.

| Field | Type | |
|---|---|---|
| `listening` | list of [`ListeningPort`](#listeningport) | By port (the API among its interfaces). |
| `matched` | number | How many match `q`, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `total` | number | Every listener. |

### `ListeningPort`

| Field | Type | |
|---|---|---|
| `allow` | text | Who may connect: the `allow:` list (`10.1.20.0/24, epic-bridge01`), or `anyone`. |
| `allow_detail` (optional) | [`SourceAllow`](#sourceallow) or null |  |
| `host` | text |  |
| `interface` | text | The interface, or `(engine REST API)`. |
| `port` | number |  |
| `protocol` | text | `MLLP`, `MLLP over TLS`, `HTTP` or `HTTPS`. |
| `route` (optional) | text or null | HTTP only: `GET /patients/{mrn} (respond)`. |
| `tls` | text | `none`, or what it presents and asks for (`presents ductus-mllp, clients need a certificate from hospital-ca`). |

### `OutboundPage`

One page of what the engine connects to.

| Field | Type | |
|---|---|---|
| `connects_to` | list of [`OutboundPort`](#outboundport) | The engine's own database first, then by host: what a firewall request lists. |
| `matched` | number | How many match `q`, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `total` | number | Every connection. |

### `OutboundPort`

| Field | Type | |
|---|---|---|
| `host` | text |  |
| `port` | number |  |
| `protocol` | text | `MLLP`, `MLLP over TLS`, `HTTP`, `HTTPS`, `SFTP`, `LDAP`, `LDAPS`, `Postgres`, `SQL Server`, `SQL Browser (UDP)`. |
| `tls` | text | For MLLP, HTTP and directories: `none`, `TLS` (the platform's trusted certificates), or TLS with what it trusts and presents (`TLS: hie-ca trusted, client certificate ductus-client`). Empty for SFTP (SSH) and databases. |
| `used_by` | text | The interface (`adt → lab`), or `resources.yaml: <name>`. |

### `Outcome`

`ok`, `warn`, `fail`

### `Owned`

| Field | Type | |
|---|---|---|
| `destination` (optional) | text or null | Set for a destination owned by someone other than its interface's owner. |
| `interface` | text |  |

### `OwnedResource`

| Field | Type | |
|---|---|---|
| `kind` | text | `database`, `api`, `sftp server` or `directory`. |
| `name` | text |  |

### `OwnerGroup`

| Field | Type | |
|---|---|---|
| `advice` (optional) | text or null | How the owner should be written instead, when it reaches someone but isn't written as their email (renamed, reused, a username or display name), in words. |
| `owner` (optional) | text or null | Absent for what nobody owns (listed last). |
| `owns` | list of [`Owned`](#owned) | Interfaces, and destinations owned by someone other than their interface's owner. |
| `person` (optional) | [`OwnerPerson`](#ownerperson) or null |  |
| `reach` (optional) | text or null | Who the owner is: `user` (an account, in `person`), `renamed` (an account by a name it had before, which nobody has now: in `person`, the former name in `was`), `reused` (the account that has the name now, in `person`; another had it before, in `was`), `disabled` (an account that is disabled or refused by the directory, in `person`), `several` (names more than one account: none is chosen), `team` (in `owners:` in ductus.yaml), `address` (an email address, not an account) or `nobody`. Absent for the unowned. `renamed` and `reused` still reach `person` (alerts too); `disabled`, `several` and `nobody` reach no one. |
| `resources` | list of [`OwnedResource`](#ownedresource) | resources.yaml entries with this `owner`. |
| `suggest` (optional) | text or null | What to write instead (the account's email), for the move's `to`. |
| `was` (optional) | [`OwnerWas`](#ownerwas) or null |  |
| `you` | true or false | The owner is the caller (or the person whose token calls). |

### `OwnerPeoplePage`

One page of the people who can own things.

| Field | Type | |
|---|---|---|
| `matched` | number | How many match `q`, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `people` | list of [`OwnerPerson`](#ownerperson) | By name (else username), ignoring case. |
| `total` | number | Every enabled account. |

### `OwnerPerson`

An account, as an owner.

| Field | Type | |
|---|---|---|
| `disabled` | true or false | Disabled, or refused by the directory. |
| `display_name` (optional) | text or null |  |
| `email` (optional) | text or null |  |
| `username` | text |  |

### `OwnerWas`

A name an account had before.

| Field | Type | |
|---|---|---|
| `kind` | text | `username`, `email` or `display_name`. |
| `until` | time (RFC 3339) | When it stopped being theirs. |
| `value` | text |  |
| `whose` | text | The account that had it (its username now). |

### `OwnersPage`

One page of owners.

| Field | Type | |
|---|---|---|
| `groups` | list of [`OwnerGroup`](#ownergroup) | By owner (ignoring case); what nobody owns last. |
| `matched` | number | How many match the filters, on every page. |
| `next_before` (optional) | text or null | Pass as `before` for the next page; absent on the last page. |
| `total` | number | Every owner, and the unowned group if there is one. |
| `unreachable` | number | Owners that reach nobody or the wrong person, over all of them. |

### `Ran`

A maintenance statement the engine ran.

| Field | Type | |
|---|---|---|
| `action` | text |  |
| `at` | time (RFC 3339) |  |
| `bytes_after` | number |  |
| `bytes_before` | number |  |
| `error` (optional) | text or null |  |
| `target` | text |  |
| `took_ms` | number |  |

### `ReassignFile`

| Field | Type | |
|---|---|---|
| `interface` (optional) | text or null | The interface whose interface.yaml this is; absent for resources.yaml. |
| `lines` | list of [`ReassignLine`](#reassignline) |  |
| `path` | text | Relative to the project, `/`-separated. |
| `resources` | list of text | resources.yaml entries whose owner changes. |

### `ReassignLine`

| Field | Type | |
|---|---|---|
| `after` | text |  |
| `before` | text |  |
| `line` | number | 1-based. |

### `ReassignPreview`

| Field | Type | |
|---|---|---|
| `changed` | number | Owner values that would change, over all files. |
| `command` | text | The same change made with the CLI in the project's folder. |
| `files` | list of [`ReassignFile`](#reassignfile) | Files that would change, each with its changed lines. |
| `known` | list of text | The owners there are, when nothing matched `from`. |
| `patch` | text | The whole change as a unified diff, for `git apply` in the project's repository. |
| `refused` | list of [`ReassignRefused`](#reassignrefused) | Files with `owner: <from>` that can't be changed safely by a program (an unusual layout): change them by hand. While any is listed, `patch` and `command` are empty. |
| `to_person` (optional) | [`OwnerPerson`](#ownerperson) or null |  |
| `to_reach` | text | The new owner, as `reach` in `/owners` says it. |
| `warning` (optional) | text or null | Said when the new owner isn't an account (or names a disabled one, or several). |

### `ReassignRefused`

| Field | Type | |
|---|---|---|
| `error` | text |  |
| `interface` (optional) | text or null | Absent for resources.yaml. |
| `path` | text |  |

### `ReassignRequest`

| Field | Type | |
|---|---|---|
| `from` | text | The current owner (ignores case). |
| `interfaces` (optional) | list of text | Only these interfaces. With neither `interfaces` nor `resources`, everything moves. |
| `resources` (optional) | list of text | Only these resources.yaml entries (by name). |
| `to` | text | The new owner. |

### `Report`

The whole report: what `ductus doctor` prints and `--report` saves.

| Field | Type | |
|---|---|---|
| `checks` | list of [`Check`](#check) |  |
| `environment` | text |  |
| `generated_at` | text |  |
| `host` | text |  |
| `notes` (optional) | list of text | Lines about this machine said before the checks (on Windows: the service's account). |
| `seconds` | number |  |
| `version` | text |  |

### `SeenCertificate`

A server's certificate as a check saw it.

| Field | Type | |
|---|---|---|
| `chain_earliest` (optional) | text or null | Whose that is, when it isn't the server certificate's (an intermediate). |
| `chain_not_after` (optional) | time (RFC 3339) or null | The earliest expiry in the chain the server presented. |
| `error` (optional) | text or null | Why the check failed: couldn't connect, not trusted, expired. |
| `fingerprint` (optional) | text or null | SHA-256 of the server certificate (DER), hex. |
| `host` | text |  |
| `issuer` (optional) | text or null |  |
| `not_after` (optional) | time (RFC 3339) or null |  |
| `not_before` (optional) | time (RFC 3339) or null |  |
| `port` | number |  |
| `resource` | text | What it belongs to: `empi` (resources.yaml), `alerts.smtp`, `alerts.<channel>`, `alerts.heartbeat`, `<interface>/<destination>`. |
| `subject` (optional) | text or null | The server certificate's common name (or organisation); none if none was read. |
| `trusted` | true or false | This server trusts it (the system's trusted certificates). |

### `SourceAllow`

A listener's `allow:` list and how it's doing.

| Field | Type | |
|---|---|---|
| `entries` | list of text | The list as written: addresses, subnets and host names. |
| `last_refused_address` (optional) | text or null | The last refused connection's address and time. |
| `last_refused_at` (optional) | time (RFC 3339) or null |  |
| `names` | list of [`AllowedName`](#allowedname) | Each host name in it with what it resolves to now. |
| `refused` | number | Connections refused since the engine started (0 when this engine doesn't hold the listener). |

### `Statement`

| Field | Type | |
|---|---|---|
| `calls` | number |  |
| `mean_ms` | number |  |
| `query` | text |  |
| `total_ms` | number |  |

### `Step`

One step of a check: `DNS`, `connect`, `TLS`, `login`, `HTTP`, `commits`, `folder`, `port`.

| Field | Type | |
|---|---|---|
| `detail` | text |  |
| `name` | text |  |
| `outcome` | [`Outcome`](#outcome) |  |

### `Table`

| Field | Type | |
|---|---|---|
| `bytes` | number | All of it: the table, its TOAST and its indexes. |
| `changed_since_analyze` | number |  |
| `dead_rows` | number |  |
| `family` | text | The partitioned table it belongs to (`messages`), or its own name. |
| `free_share` (optional) | number or null | Estimated share of its heap holding no live row (0–1). |
| `last_analyze` (optional) | time (RFC 3339) or null |  |
| `last_vacuum` (optional) | time (RFC 3339) or null |  |
| `name` | text |  |
| `rows` (optional) | number or null |  |

### `Waiting`

| Field | Type | |
|---|---|---|
| `action` | text | `vacuum`, `analyze`, `compact`, `reindex` or `drop-leftover`. |
| `first_needed` | time (RFC 3339) |  |
| `last_error` (optional) | text or null |  |
| `last_tried` (optional) | time (RFC 3339) or null |  |
| `target` | text |  |
| `task` | text |  |
| `tries` | number |  |
| `why` | text |  |

