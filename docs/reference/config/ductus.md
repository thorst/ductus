# `ductus.yaml`

`ductus.yaml`: the project's settings, for every interface in it and the engine that runs them: how long messages are kept, the REST API and web UI, how people sign in, the audit log, alerts, and the engine's own connection checks.

The file sits at the top of the project and is optional: every setting has a default, which `ductus init` writes out for the main ones. Only `alerts:`, `telemetry:` and `cold_stores:` may use the environment's `${NAME}` and `${secret:NAME}`; everything else is read as written.

Schema for editors: `docs/schema/ductus.json` (written into a project by `ductus types`). Files: `ductus.yaml`.

### `ports`

**Type:** settings, below

The port ranges `ductus new interface` picks a free port from for a new interface's listener (each interface's own port is in its interface.yaml). Set them to the ranges your firewall team opened, so new interfaces land inside. Default: MLLP `6661-6699`, HTTP `8080-8099`. Example: `ports: { mllp: 7000-7099 }`.

### `ports.mllp`

**Type:** port range (6661-6699)

The range a new MLLP interface's port is picked from, as `first-last`. Default: `6661-6699`. Example: `mllp: 7000-7099`.

### `ports.http`

**Type:** port range (6661-6699)

The range a new HTTP interface's port is picked from, as `first-last` (HTTP interfaces can also share one port). Default: `8080-8099`. Example: `http: 9080-9099`.

### `isolates`

**Type:** settings, below

Limits of the JavaScript engine that runs interface code (`heap_mb`, `superseded_mb`). Default: `heap_mb: 512`, `superseded_mb: 64`.

### `isolates.heap_mb`

**Type:** number

The memory limit, in MB, of each isolate: one copy of the JavaScript engine (V8) that runs interface code. At least `64`.

Every thread of the shared pool has an isolate (one thread per CPU core, or `--threads`), and so does every worker of an `isolation: dedicated` interface, so the code can use up to about `heap_mb` × (threads + dedicated workers) in all: size the server with that. Code that fills its isolate is stopped, its message quarantined and its interface stopped until a restart; the engine and every other interface keep running. In the shared pool the limit is shared by every interface on the thread, so the one that runs out isn't always the one that filled it (a cache in another interface that only grows).

Raise it for code that holds a lot on purpose (a large lookup table loaded once), or give that interface `isolation: dedicated`; lower it on a small server with many cores. Default: `512`. Example: `isolates: { heap_mb: 1024 }`.

### `isolates.superseded_mb`

**Type:** number

How much replaced code, in MB, an isolate may hold before the engine gives its thread a fresh one. A deploy or reload in place loads an interface's new code beside the old, and the JavaScript engine keeps every version it loaded until its isolate ends: about 14 KB plus 16 times the size of the files, per version (measured). The engine counts what each deploy replaces, and once a thread's count passes this, it makes a new thread beside it, loads every interface of the old one there, and moves them over one at a time, between messages; the old thread and its memory are then gone. So an engine deployed to many times a day stays the same size without a restart.

A move resets the module-level state of every interface on that thread (a cache, a counter), as a restart does; each interface pauses only while it moves (the message in hand finishes first). It happens only after a deploy, never on a timer. Raise it to move less often on a server with memory to spare; lower it on a small one. A fraction is allowed. Default: `64`. Example: `isolates: { superseded_mb: 128 }`.

### `lookups`

**Type:** settings, below

The cache every interface's lookups share, for those whose code says how long an answer may be used (`db("x").one(sql, params, { cache: "1h" })`). Default: `cache_mb: 64`.

### `lookups.cache_mb`

**Type:** number

The most memory, in MB, the engine keeps lookups' answers in. Past it, those used longest ago go first, and are asked for again when next needed; an answer over 1 MB is never kept. It is memory of the engine's process, beside the isolates' heaps, used only as answers come in: a project whose code never says `cache` uses none. Count on up to half as much again for the process (a full cache of 64 MB of small answers took 95 MB).

The default holds about 200,000 rows of a provider's id and number. Raise it when a busy feed's answers are asked for again before their time is up (the resource's `kept` stays low against its calls); `0` keeps nothing, so every lookup is asked. Default: `64`. Example: `lookups: { cache_mb: 256 }`.

### `require_about`

**Type:** `true` or `false`

Make `ductus validate` fail (not only warn) when an interface doesn't name the application or vendor on each side in `about:`, so `ductus impact` never misses one. Turn it on once the existing interfaces are documented, and every new one must be. Default: `false`. Example: `require_about: true`.

### `api`

**Type:** settings, below

The REST API and the web UI: where they listen, HTTPS, and who may connect. Default: `127.0.0.1:7700`, plain HTTP, this machine only.

### `api.listen`

**Type:** text

Where the REST API and the web UI listen, as `host:port`, or `off` to run without them (then `ductus status --token`, `drain`, `pause` and the web UI can't reach this engine).

The default listens on this machine only, so opening it to the network is a choice you make. For people to use the web UI from their own computers, listen on the server's address (or `0.0.0.0` for all of them) and add `tls` (the UI's sign-in needs HTTPS anywhere but on the server itself) and `allow`. Every call needs a token or a signed-in person either way. `ductus run --api-listen` (or `DUCTUS_API_LISTEN`) overrides it for one engine. Default: `127.0.0.1:7700`. Example: `listen: 0.0.0.0:7700`.

### `api.tls`

**Type:** settings, below

HTTPS only, presenting the `certificate` named here (a `certificates:` entry in resources.yaml); with `clients`, callers must present a certificate too. Needed for the web UI anywhere but on the server itself (its sign-in cookie is only sent over HTTPS), and for tokens not to cross the network readable; the start warns without it when `listen` isn't this machine only. Default: plain HTTP. Example: `tls: { certificate: ductus-api }`.

### `api.tls.certificate`

**Type:** text · **Required**

The certificate this listener presents: a `certificates:` entry in resources.yaml with the certificate and its key, for the name senders connect to. A certificate the engine can't use (expired, its key doesn't match) stops the start with the reason; renewed files are picked up within a minute, without a restart. Required. Example: `certificate: ductus-mllp`.

### `api.tls.clients`

**Type:** settings, below

Ask senders for a certificate of their own, and refuse any connection without one that `ca` issued and, with `subjects`, that names an allowed system. A client certificate says which system is connecting, beside `allow:`'s where from. Default: no client certificates asked for. Example: `clients: { ca: hospital-ca, subjects: ["CN=*.lab.hospital.org"] }`.

### `api.tls.clients.ca`

**Type:** text · **Required**

The CA that issues senders' certificates: a `certificates:` entry holding the CA's certificate (`ca_pem` or `ca_file`). Only certificates it issued are taken. Required. Example: `ca: hospital-ca`.

### `api.tls.clients.subjects`

**Type:** list of text

Which of that CA's certificates are taken: a certificate matching any one pattern. A pattern is `ATTR=value` parts separated by commas, all of which must match, with `*` and `?` wildcards and case ignored: `CN`, `O`, `OU`, `C`, `L`, `ST`, `DC`, or `DNS` for the certificate's DNS names. Needed when the CA issues certificates to more than your senders (a hospital-wide CA). Default: any certificate the CA issued. Example: `subjects: ["CN=bridges*.hospital.org", "O=Quest, OU=Lab"]`.

### `api.allow`

**Type:** list of text

Who may connect: addresses, subnets and host names (the operators' and developers' networks, the monitoring server). Anyone else is disconnected before anything is read. List `127.0.0.1` too, or commands run on the server itself (`ductus status --token`, `drain`) are refused. Default: anyone who can reach `listen`. Example: `allow: [127.0.0.1, 10.1.50.0/24]`.

### `link`

**Type:** settings, below

The receiving side of the Ductus link (docs/link-protocol.md): where other Ductus engines connect to send to this engine's interfaces with `source: link`. One port for the whole engine (each sender names the interface it sends to), always TLS with a certificate on both sides. Needed only on an engine that receives over a link. Default: none (no link listener). Example: `link: { listen: 0.0.0.0:7701, tls: { certificate: engine-b, clients: { ca: site-a-ca } } }`.

### `link.listen`

**Type:** text · **Required**

Where the link listens, as `host:port`: one port for every interface with `source: link` (the sender names the interface), so one firewall rule between two sites covers them all. Required. Example: `listen: 0.0.0.0:7701`.

### `link.tls`

**Type:** settings, below · **Required**

The certificate this engine presents (`certificate`, a `certificates:` entry with its key) and the CA that issues the sending engines' certificates (`clients: { ca }`). Both are required: a link is always TLS 1.3 with a certificate on each side, and an interface's `source: { link: { from } }` names which of that CA's engines may send to it. Required. Example: `tls: { certificate: engine-b, clients: { ca: site-a-ca } }`.

Its settings are those of [`api.tls`](#apitls).

### `link.allow`

**Type:** list of text

Who may connect: addresses, subnets and host names (the sending engines' servers). Anyone else is disconnected before the handshake. Default: anyone who can reach `listen` (the certificates still decide). Example: `allow: [10.2.0.0/16]`.

### `listeners`

**Type:** settings, below

Limits every listening port shares: the interfaces' MLLP and HTTP ports, the REST API's and the link's. Default: `max_connections: 1000`.

### `listeners.max_connections`

**Type:** number

The most connections each listening port holds at once (each MLLP or HTTP port, the REST API's, the link's). Past it a new connection is closed before anything is read, and the log says so once a minute per port.

Each connection holds a file descriptor and a little memory; without a limit, anyone who can reach a port could open connections until the engine had no descriptor left to open a file or a database connection with. A sender keeps one connection or a few open, so the default leaves plenty of room. Raise it for an HTTP API many clients call at once with connections kept open; keep the ports' sum under the engine's file limit (the Linux service's `LimitNOFILE`, 65,536). Default: `1000`. Example: `listeners: { max_connections: 5000 }`.

### `fetch`

**Type:** settings, below

Where interface code's `fetch()` may send requests: `allow:`, a list of host names (`lab.example.org`), domains (`*.hie.org`: every name under it), addresses and subnets. Anything else is refused with an error the message is quarantined with, and so is a redirect to anything else. `api("name")` calls go to their resources.yaml URL and aren't checked against it.

Code can send a message wherever `fetch()` reaches; this makes "where" something the release's reviewer reads in one place rather than in every interface's code, and stops code that builds a URL from a message's contents from being sent anywhere a sender chooses. Link-local addresses (`169.254.0.0/16`, where clouds answer with a server's own credentials) are refused with or without it. Default: none (any `http`/`https` address but link-local ones). Example: `fetch: { allow: [lab.example.org, "*.hie.org", 10.20.0.0/16] }`.

### `fetch.allow`

**Type:** list of text · **Required**

The hosts `fetch()` may reach: names, `*.` and a domain, addresses, subnets. A name matches the URL's host as written (`lab.example.org`, not its address); an address or subnet matches a URL with an address, or a name that resolves into it. Required (with `fetch:`). Example: `allow: [lab.example.org, "*.hie.org", 10.20.0.0/16]`.

### `retention`

**Type:** 1w, 3w or 7w

How long messages are kept, for every interface whose interface.yaml has no `retention`: `1w`, `3w` or `7w` (or the same in days: `7d`, `21d`, `49d`).

Only these three, on purpose: each is a set of partitions of the message tables, and old messages go by dropping a whole partition at once, which costs nothing however busy the feed (deleting rows one by one would slow the busiest tables). A message is kept at least its window and is gone within a day (`1w`) or a week (`3w`, `7w`) after it. Messages still waiting for a destination, and quarantined ones (see `quarantined`), are never deleted: past the window they move to the held area until they're delivered or resolved.

Pick the window that covers how far back you look into problems; longer history belongs in the source system or an archive. Shortening it later deletes messages, so it waits for `ductus retention confirm <interface>`. Default: `7w`. Example: `retention: 3w`.

### `quarantined`

**Type:** `keep`, `purge`

What happens to quarantined messages once the retention window has passed, for every interface whose interface.yaml doesn't say: `keep` them in the held area until someone resends, corrects or dismisses them, or `purge` them with the rest.

In most engines unresolved quarantines pile up for years; here they're kept until a person decides, with no second time limit. Watch them with `ductus retention` and the `ductus_held_messages` metric. `purge` suits feeds whose senders resend anyway. Default: `keep`. Example: `quarantined: purge`.

### `archive`

**Type:** settings, below

The archive's windows for interfaces with `archive: true` (1.3.3), and what an interface's own `archive: { … }` doesn't say: how long payloads stay (`payloads`), how long their index rows do (`index`, at least as long), and `rules` by message type and status (an interface's own `rules` replace these). Nothing is archived until an interface says `archive`. Set it once for the site's record-keeping rule; an interface states its own only where it differs. Default: everything kept forever. Example: `archive: { payloads: 1y, index: 7y, rules: [{ status: filtered, payloads: 0 }] }`.

### `archive.payloads`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

How long messages' payloads (as received) stay in the archive. Default: `forever` (or ductus.yaml's `archive.payloads`). Example: `payloads: 1y`.

### `archive.index`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

How long their index rows stay (when, MRN, control id, status, type: about 160 bytes each), at least as long as the payloads. Default: `forever` (or ductus.yaml's `archive.index`). Example: `index: 7y`.

### `archive.rules`

**Type:** list of settings, below

Other windows by message type and status, the first match deciding. Given here, they replace ductus.yaml's `archive.rules`. Default: none. Example: `rules: [{ status: filtered, payloads: 0 }]`.

### `archive.rules.type`

**Type:** text

The message type it's for, as MSH-9 has it (message code and trigger event): `ADT^A08`, or with `*` for any part: `ADT^*`, `*^A08`. A message that isn't HL7 v2 has no type, so only a rule without `type` matches it. Example: `type: ORU^R01`.

### `archive.rules.status`

**Type:** `sent`, `filtered`, `quarantined`, `duplicate`

The status it's for: `sent`, `filtered`, `quarantined` or `duplicate`, as it was when the message was archived (a quarantined message resolved later keeps it). Example: `status: filtered`.

### `archive.rules.payloads`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

How long these messages' payloads are kept; `0` keeps none (only their index rows). Default: the interface's `payloads`. Example: `payloads: 90d`.

### `archive.rules.index`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

How long these messages' index rows are kept: at least as long as their payloads. Default: the interface's `index`. Example: `index: 1y`.

### `archive.cold`

**Type:** settings, below

Move segments older than `after` to an object store named in ductus.yaml's `cold_stores` (1.3.6, the official build; the community edition keeps them in Postgres and says so). The index stays in Postgres, so searches still find everything; reading a cold message fetches its segment's object. Given here, it replaces ductus.yaml's `archive.cold`. Default: none (everything stays in Postgres). Example: `cold: { after: 90d, store: offsite }`.

### `archive.cold.after`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0 · **Required**

How old a segment's newest message must be before the segment moves: a length in days, weeks, months or years, at least `1d`. Searches and reads of what's older fetch an object a segment from the store (milliseconds on a LAN, more over the internet), so pick a length past which people rarely look. Shorter than the interface's `payloads`, or nothing would ever move (payloads past that window are deleted instead). Required. Example: `after: 90d`.

### `archive.cold.store`

**Type:** text · **Required**

The store to move them to: a name in ductus.yaml's `cold_stores`. Required. Example: `store: offsite`.

### `archive.cold.lock`

**Type:** 90d, 12w, 18mo, 7y, forever, or 0

Lock each segment's object in the store (WORM, 1.3.8) until its newest message is this old: until then nobody can change or delete it, neither Ductus nor the account's administrator, and **the lock can't be undone or shortened**. Needs an S3 bucket with Object Lock on, or an Azure container with version-level immutability (a `folder` can't lock). Longer than `after`, and at most as long as the payloads are kept (a rule's too). Turned on or lengthened later, it locks what already moved to this store too. Default: none (objects aren't locked). Example: `lock: 7y`.

### `cold_stores`

**Type:** names, each with settings, below

The archive's cold tier (1.3.6, the official build): object stores by name, for `archive.cold.store`. Each is S3 or S3-compatible (`s3: { bucket, region, endpoint, access_key, secret_key, prefix }`), Azure Blob Storage (`azure: { account, container, key, endpoint, prefix }`) or a folder such as a mounted NAS share (`folder: { path }`). Every engine on the database reads cold segments through the stores its own ductus.yaml names, so give them all the same. May use `${NAME}` and `${secret:NAME}` (keys belong in secrets). Default: none. Example: `cold_stores: { offsite: { s3: { bucket: hospital-ductus-archive, region: us-east-2, access_key: "${secret:ARCHIVE_S3_KEY}", secret_key: "${secret:ARCHIVE_S3_SECRET}" } } }`.

### `cold_stores.<name>.s3`

**Type:** settings, below

Amazon S3, or a store that speaks its protocol (give its `endpoint`). Example: `s3: { bucket: hospital-ductus-archive, region: us-east-2 }`.

### `cold_stores.<name>.s3.bucket`

**Type:** text · **Required**

The bucket, made beforehand (the engine doesn't make it). Required. Example: `bucket: hospital-ductus-archive`.

### `cold_stores.<name>.s3.region`

**Type:** text

The bucket's region. Default: `AWS_REGION` from the engine's environment, else `us-east-1`. Example: `region: us-east-2`.

### `cold_stores.<name>.s3.endpoint`

**Type:** text

The address of an S3-compatible store (MinIO, Wasabi, Ceph): `https://minio.hospital.org:9000`. An `http://` address is allowed (inside a hospital network), and sends the archive unencrypted: use it only where that network is trusted. Default: Amazon's. Example: `endpoint: https://s3.wasabisys.com`.

### `cold_stores.<name>.s3.access_key`

**Type:** text

The access key's id, from a secret. Give both keys or neither: without them the engine uses what its environment provides (`AWS_ACCESS_KEY_ID`, an instance's or a pod's role). Default: none. Example: `access_key: "${secret:ARCHIVE_S3_KEY}"`.

### `cold_stores.<name>.s3.secret_key`

**Type:** text

The secret access key, from a secret. Default: none. Example: `secret_key: "${secret:ARCHIVE_S3_SECRET}"`.

### `cold_stores.<name>.s3.prefix`

**Type:** text

A folder inside the bucket to keep the archive under, so one bucket can serve several sites. Default: none (the bucket's top). Example: `prefix: prod`.

### `cold_stores.<name>.azure`

**Type:** settings, below

Azure Blob Storage. Example: `azure: { account: hospitalarchive, container: ductus, key: "${secret:ARCHIVE_AZURE_KEY}" }`.

### `cold_stores.<name>.azure.account`

**Type:** text · **Required**

The storage account's name. Required. Example: `account: hospitalarchive`.

### `cold_stores.<name>.azure.container`

**Type:** text · **Required**

The container, made beforehand (the engine doesn't make it). Required. Example: `container: ductus`.

### `cold_stores.<name>.azure.key`

**Type:** text

The account's access key, from a secret. Default: none (the engine's environment provides the sign-in: `AZURE_STORAGE_ACCOUNT_KEY`, a managed identity). Example: `key: "${secret:ARCHIVE_AZURE_KEY}"`.

### `cold_stores.<name>.azure.endpoint`

**Type:** text

The address of the Blob service when it isn't Azure's public one (a sovereign cloud, or the Azurite emulator for a test: `http://127.0.0.1:10000/devstoreaccount1`). Default: Azure's. Example: `endpoint: https://hospitalarchive.blob.core.usgovcloudapi.net`.

### `cold_stores.<name>.azure.prefix`

**Type:** text

A folder inside the container to keep the archive under. Default: none. Example: `prefix: prod`.

### `cold_stores.<name>.folder`

**Type:** settings, below

A folder on the engine's server, such as a mounted NAS share: every engine on the database must see the same folder at the same path. Example: `folder: { path: /mnt/archive/ductus }`.

### `cold_stores.<name>.folder.path`

**Type:** text · **Required**

The folder, made beforehand, which the engine's account may write: an absolute path (`/mnt/archive/ductus`, `\\nas\archive\ductus` on Windows). Required. Example: `path: /mnt/archive/ductus`.

### `auth`

**Type:** settings, below

How people sign in to the web UI and the API: sessions, passwords, lockout, API tokens, and a directory (Active Directory, OpenLDAP). Local accounts are made with `ductus user` on the server. Default: local accounts and tokens, with the session and password rules below.

### `auth.session`

**Type:** settings, below

How long a browser session lasts: `idle` (unused) and `max` (in all). Default: 12 hours idle, 7 days at most.

### `auth.session.idle`

**Type:** duration

A session ends after this long with nobody at the screen, and the person signs in again: a shift, with room to spare, so an analyst isn't signed out mid-task. A page left open refreshes by itself; that doesn't count. Shorten it where screens are shared or left unlocked; for a status screen on a wall, make it as long as `max`. No longer than `max`. Default: `12h`. Example: `idle: 30m`.

### `auth.session.max`

**Type:** duration

A session ends this long after sign-in however much it's used, so a stolen session cookie doesn't last forever. Default: `7d`. Example: `max: 1d`.

### `auth.password`

**Type:** settings, below

What a local account's password must be (`min_length`). Directory accounts follow the directory's rules. Default: at least 12 characters.

### `auth.password.min_length`

**Type:** number

The shortest password a local account may have, at least 8. Length matters more than mixing kinds of characters, so there's no rule for those (a few ordinary words together work well); a password can't contain the username, be one character repeated, be one of the ~27,000 most common ones (from public breaches), or be little more than a word anyone here would guess (`words`). Applies to new passwords; existing ones keep working. Default: `12`. Example: `min_length: 16`.

### `auth.password.words`

**Type:** list of text

Words of your own that a password may not be made of, besides Ductus's (ductus, hospital, health, clinic, hl7, interface, password, admin, welcome …): your organisation's name and its short forms, the site, the city, a project's code name. A password that is one of these words plus digits and symbols (`StMarys2026!`) is refused; one that uses such a word among others of its own (`st marys tulip lantern`) is fine. Case doesn't matter. Default: none. Example: `words: [stmarys, smh, riverside]`.

### `auth.lockout`

**Type:** settings, below

How many wrong passwords lock a username, and for how long. Default: 5 within 15 minutes lock it for 15 minutes.

### `auth.lockout.attempts`

**Type:** number

How many wrong passwords for one username, within `window`, lock it, at least 1. It slows anyone guessing; a person who forgot waits `for`, or an admin unlocks them (`ductus user unlock`). Directory accounts count here and in the directory. Default: `5`. Example: `attempts: 10`.

### `auth.lockout.window`

**Type:** duration

How far back wrong passwords are counted. Default: `15m`. Example: `window: 1h`.

### `auth.lockout.for`

**Type:** duration

How long a locked username stays locked. Default: `15m`. Example: `for: 30m`.

### `auth.token_sign_in`

**Type:** `true` or `false`

Whether the sign-in page also takes an API token instead of a username and password: how the first people get in before accounts exist. Turn it off once everyone has an account; `ductus user` on the server always works. Default: `true`. Example: `token_sign_in: false`.

### `auth.user_tokens`

**Type:** `true` or `false`

Whether people may make API tokens of their own (for scripts, under Account in the web UI). A person's token can do no more than they can, and stops when their account is disabled. Turn it off to keep tokens to the ones admins make. Default: `true`. Example: `user_tokens: false`.

### `auth.second_factor`

**Type:** `optional`, `required`

Whether local accounts must have a second factor: a 6-digit code from an authenticator app (Google Authenticator, Microsoft Authenticator, 1Password, …) after the password, set up under Account. `optional`: each person chooses; `required`: someone without one is led to set it up at their next sign-in, and can do nothing else until they have. Directory accounts keep their directory's controls, and tokens are unaffected. Needs the engine's `DUCTUS_SECRET_KEY`, which keeps the apps' keys encrypted. Default: `optional`. Example: `second_factor: required`.

### `auth.ldap`

**Type:** settings, below

Sign-in with a directory (Active Directory, OpenLDAP), beside local accounts: which `ldap:` entry in resources.yaml, where people are, and which groups give which role. People in none of the groups can't sign in. Default: local accounts only. Example: `ldap: { resource: corp-ad, user_base: "OU=Staff,DC=hospital,DC=org", groups: { admin: "CN=Ductus Admins,OU=Groups,DC=hospital,DC=org" } }`.

### `auth.ldap.resource`

**Type:** text · **Required**

The directory to use: the name of an `ldap:` entry in resources.yaml (its address, TLS and service account). Required. Example: `resource: corp-ad`.

### `auth.ldap.user_base`

**Type:** text · **Required**

Where people are searched for, as a DN: the whole subtree under it. Narrow it to the branch your staff are in, so service accounts and contacts can't sign in by accident. Required. Example: `user_base: "OU=Staff,DC=hospital,DC=org"`.

### `auth.ldap.user_filter`

**Type:** text

How a person is found from the name they type: an LDAP filter where `{username}` stands for it, escaped so it can't change the filter. More than one entry found is refused. `(sAMAccountName={username})` is Active Directory's sign-in name; OpenLDAP and FreeIPA use `(uid={username})`; `(|(sAMAccountName={username})(mail={username}))` takes either. Default: `(sAMAccountName={username})`. Example: `user_filter: "(uid={username})"`.

### `auth.ldap.attributes`

**Type:** settings, below

Which of the person's attributes hold their name, email, sign-in name and lasting id. The defaults suit Active Directory. Default: `displayName`, `mail`, the filter's attribute, and `auto` for the id.

### `auth.ldap.attributes.display_name`

**Type:** text

The attribute with the person's name as others see it in the web UI and the audit log. Default: `displayName`. Example: `display_name: cn`.

### `auth.ldap.attributes.email`

**Type:** text

The attribute with the person's email address: shown in the web UI, matched against owner texts (`about.owner: anna@hospital.org`), and used to find owners in the directory before their first sign-in. Default: `mail`. Example: `email: userPrincipalName`.

### `auth.ldap.attributes.username`

**Type:** text

The attribute with the sign-in name, so a refresh notices it change and renames the account. Needed only when `user_filter` doesn't match `{username}` against one attribute plainly (`ductus validate` warns then). Default: the attribute the filter first matches `{username}` against (`sAMAccountName` for the default filter). Example: `username: uid`.

### `auth.ldap.attributes.id`

**Type:** text

The attribute that tells one person from another through any rename: `auto` (Active Directory's `objectGUID`, else the standard `entryUUID`), another attribute's name (`nsUniqueId`), or `none`. With an id, a renamed person keeps their account, and a sign-in name given to someone new gets a new account instead of the old one's role and history. `none` matches by sign-in name only, so those two can't be told apart (validate warns). Default: `auto`. Example: `id: nsUniqueId`.

### `auth.ldap.groups`

**Type:** settings, below · **Required**

Which directory groups give which role (`admin`, `operator`, `viewer`) and which add a permission (`permissions.payloads`, `permissions.audit`). The highest role a person's groups give wins; a person in none can't sign in. At least one role group. Required. Example: `groups: { operator: "CN=Interface Team,OU=Groups,DC=hospital,DC=org" }`.

### `auth.ldap.groups.admin`

**Type:** text, or a list

The group (a DN), or groups, whose members are admins: everything operators can do, plus accounts, tokens and every permission. Write several one per line in a YAML list, not as `[a, b]` (DNs have commas). Default: none. Example: `admin: "CN=Ductus Admins,OU=Groups,DC=hospital,DC=org"`.

### `auth.ldap.groups.operator`

**Type:** text, or a list

The group or groups whose members are operators: what viewers can do, plus resend, edit, dismiss, pause, drain and run connection checks. Default: none. Example: `operator: "CN=Interface Team,OU=Groups,DC=hospital,DC=org"`.

### `auth.ldap.groups.viewer`

**Type:** text, or a list

The group or groups whose members are viewers: they see interfaces, health, queues and messages' details, but change nothing (and see payloads only with `payloads`). Default: none. Example: `viewer: "CN=Help Desk,OU=Groups,DC=hospital,DC=org"`.

### `auth.ldap.groups.permissions`

**Type:** settings, below

Groups that add a permission on top of the role: `payloads` (read message contents, usually patient data), `audit` (read the audit log) and `deploy` (store and check releases; operators and admins only). Admins have them all anyway. Default: none.

### `auth.ldap.groups.permissions.payloads`

**Type:** text, or a list

The group or groups whose members may read message payloads (and edit them, as operators): the people who need to see patient data to do their work. Every read is in the audit log. Default: none. Example: `payloads: "CN=Ductus PHI,OU=Groups,DC=hospital,DC=org"`.

### `auth.ldap.groups.permissions.audit`

**Type:** text, or a list

The group or groups whose members may read and export the audit log: compliance and security staff. Default: none. Example: `audit: "CN=Ductus Auditors,OU=Groups,DC=hospital,DC=org"`.

### `auth.ldap.groups.permissions.deploy`

**Type:** text, or a list

The group or groups whose members may store releases on an engine and check them against its environment (and, from 0.7.4.4, deploy them): what they deploy runs as interface code with every secret and payload, so give it as carefully as `payloads`. Only operators and admins get it: a viewer in this group doesn't. Default: none. Example: `deploy: "CN=Ductus Release Managers,OU=Groups,DC=hospital,DC=org"`.

### `auth.ldap.nested`

**Type:** `true` or `false`

Count members of groups inside the configured groups too (a department group placed in "Ductus Operators"). Active Directory answers this itself; other directories are walked group by group, at most 8 levels deep. Default: `false` (direct members only). Example: `nested: true`.

### `auth.ldap.group_base`

**Type:** text

Where groups are searched for when nested groups are walked (not Active Directory, which answers by itself), as a DN. Default: the directory's own top (its naming context). Example: `group_base: "ou=groups,dc=example,dc=org"`.

### `auth.ldap.refresh`

**Type:** duration

How often the engine asks the directory again about everyone with a session or a token, and about directory people who own something (at least `1m`). Someone removed from the groups, disabled or deleted there loses access within this long, sessions and tokens alike; a renamed person keeps their account. Shorter means quicker revocation and more directory searches. Default: `15m`. Example: `refresh: 5m`.

### `audit`

**Type:** settings, below

The audit log of who did what (sign-ins, resends, edits, pauses, account changes, payload reads): how long it's kept and whether reading a message's payload is logged. Default: kept 6 years, payload reads logged.

### `audit.keep`

**Type:** duration (or years: 6y)

How long audit rows, and the record of what was done to messages, are kept: at least a year, in years (`6y`, 365 days each) or any duration (`2190d`). Older rows are deleted hourly. Six years is the usual HIPAA documentation period; ask your compliance office for yours. The log is the record of who did what, so it can't be shorter than a year. Default: `6y`. Example: `keep: 7y`.

### `audit.payload_reads`

**Type:** `true` or `false`

Log who reads a message's payload (in the web UI or through the API), before it's shown: with patient data, who looked matters as much as who changed. Turn it off only where messages hold no personal data. Reading needs the `payloads` permission either way. Default: `true`. Example: `payload_reads: false`.

### `audit.payload_read_window`

**Type:** duration

One person reading the same message again within this long counts as one read, one row (a page that reloads itself would otherwise write a row each time). `0s` writes a row for every read. Default: `10m`. Example: `payload_read_window: 0s`.

### `timezone`

**Type:** time zone (America/Chicago)

The time zone the engine's wall-clock settings are read in, as an IANA name: schedules' `cron` (unless a schedule names its own `timezone`), `monitor` hours (`between`) and deadlines (`active_by`, `from`), the hour-of-week "normal" each destination learns, and alerts' quiet hours; also the times in notifications and health summaries.

Set it when the server's own zone isn't the one the site works in: most containers and many cloud servers run on UTC, and a `cron: "0 6 * * *"` there runs at midnight in Chicago. The zone database is inside the binary, so Windows and Linux read a name alike, daylight saving included. Changing it moves the learned hour-of-week normals by the difference until a few weeks relearn them. Default: the server's zone (what the operating system says; on Windows, the service account's). Example: `timezone: America/Chicago`.

### `alerts`

**Type:** settings, below

Where notifications go and when: a mail server, channels (email lists, chat webhooks), and rules saying which health states alert, how badly and to whom. The engine judges every interface and destination every 15 seconds and tells people once, then reminds, and says when it's fine again.

May use `${NAME}` and `${secret:NAME}` (as `telemetry` may, and nothing else), read for the environment the engine runs in (webhook URLs and mail passwords are secrets). Default: no alerts (states show in the web UI only). Example: `alerts: { channels: { oncall: { email: oncall@hospital.org } }, rules: [{ when: [error, stalled], severity: critical, to: [oncall] }] }`.

### `alerts.smtp`

**Type:** settings, below

The mail server that email channels (and owners' email) go through. Needed only for email; webhooks need none. Default: none. Example: `smtp: { host: smtp.hospital.org, from: ductus@hospital.org }`.

### `alerts.smtp.host`

**Type:** text · **Required**

The mail server's host name: your organization's relay or submission server. Its certificate must be for this name. Required. Example: `host: smtp.hospital.org`.

### `alerts.smtp.port`

**Type:** number

The mail server's port. Default: `587` with `tls: starttls`, `465` with `tls: tls`, `25` with `tls: none`. Example: `port: 2525`.

### `alerts.smtp.tls`

**Type:** `starttls`, `tls`, `none`

How the connection is protected:

- `starttls`: a plain connection turned into TLS before anything else (submission, port 587); refused if the server can't.
- `tls`: TLS from the first byte (port 465).
- `none`: no encryption, for a relay on this machine or its network segment only; mail and any password cross readable.

Default: `starttls`. Example: `tls: tls`.

### `alerts.smtp.username`

**Type:** text

The account to log in as, when the server asks for one (most submission servers do; an internal relay often doesn't). Goes with `password`. Default: none (no login). Example: `username: ductus@hospital.org`.

### `alerts.smtp.password`

**Type:** text

The account's password, from a secret (`${secret:SMTP_PASSWORD}`). Goes with `username`. Example: `password: "${secret:SMTP_PASSWORD}"`.

### `alerts.smtp.from`

**Type:** text · **Required**

The address notifications come from. Use one your mail server lets this account send as, and that recipients' filters let through (ask the mail team to add it to their allow list). Required. Example: `from: ductus@hospital.org`.

### `alerts.smtp.ca`

**Type:** text

A CA to trust for the mail server besides the ones this server trusts (a `certificates:` entry in resources.yaml), for an internal relay with a private CA's certificate. Not with `tls: none`. Default: the system's trusted CAs only. Example: `ca: hospital-ca`.

### `alerts.smtp.certificate`

**Type:** text

A client certificate to present to the mail server (a `certificates:` entry with its key), for servers that admit senders by certificate. Not with `tls: none`. Default: none. Example: `certificate: ductus-client`.

### `alerts.sms`

**Type:** settings, below

The service that sends text messages, for channels with `sms:`: Twilio or AWS SNS (one of them). Default: none. Example: `sms: { twilio: { account: ${TWILIO_ACCOUNT}, token: "${secret:TWILIO_TOKEN}", from: "+15550100" } }`.

### `alerts.sms.twilio`

**Type:** settings, below

Twilio's Messages API. Default: none. Example: `twilio: { account: ACxxxx, token: "${secret:TWILIO_TOKEN}", from: "+15550100" }`.

### `alerts.sms.twilio.account`

**Type:** text · **Required**

The account's SID (`AC…`). Required. Example: `account: ${TWILIO_ACCOUNT}`.

### `alerts.sms.twilio.token`

**Type:** text · **Required**

The account's auth token (or an API key's secret). Keep it in a secret. Required. Example: `token: "${secret:TWILIO_TOKEN}"`.

### `alerts.sms.twilio.from`

**Type:** text · **Required**

The number texts come from: one of the account's numbers, in international form. Required. Example: `from: "+15550100"`.

### `alerts.sms.twilio.url`

**Type:** text

Where Twilio's API is, for a stand-in in tests. Default: `https://api.twilio.com`.

### `alerts.sms.sns`

**Type:** settings, below

AWS SNS, which texts a phone number directly (no topic). Default: none. Example: `sns: { region: us-east-1, access_key: AKIA…, secret_key: "${secret:AWS_SECRET}" }`.

### `alerts.sms.sns.region`

**Type:** text · **Required**

The AWS region whose SNS sends the texts (one where SMS is offered). Required. Example: `region: us-east-1`.

### `alerts.sms.sns.access_key`

**Type:** text · **Required**

An IAM user's access key id, with `sns:Publish`. Required. Example: `access_key: ${AWS_ACCESS_KEY}`.

### `alerts.sms.sns.secret_key`

**Type:** text · **Required**

Its secret access key. Keep it in a secret. Required. Example: `secret_key: "${secret:AWS_SECRET_KEY}"`.

### `alerts.sms.sns.session_token`

**Type:** text

A temporary credential's session token, when the key is one. Default: none.

### `alerts.sms.sns.url`

**Type:** text

Where SNS is, for a VPC endpoint or a stand-in in tests. Default: `https://sns.<region>.amazonaws.com/`.

### `alerts.channels`

**Type:** names, each with settings, below

Where alerts can go, by a name rules use in `to:`: each an email list, a chat webhook, a PagerDuty service, phone numbers to text, or several of them. Send to teams (a mailing list, a chat channel) rather than to one person: people change and sleep; a team's list doesn't. `ductus alerts test <channel>` sends a test from the command line, no engine needed. Default: none. Example: `channels: { oncall: { email: interfaces-oncall@hospital.org }, chat: { webhook: { url: "${secret:CHAT_WEBHOOK}", format: teams } } }`.

### `alerts.channels.<name>.email`

**Type:** text, or a list

The address, or addresses, notifications are mailed to: best a team's list (`interfaces-oncall@hospital.org`), or a pager's email gateway. Needs `alerts.smtp`. Default: none. Example: `email: [interfaces-oncall@hospital.org, lab-it@hospital.org]`.

### `alerts.channels.<name>.webhook`

**Type:** settings, below

A chat or incident tool's incoming webhook that notifications are posted to (Teams, Slack, or your own tool with `format: json`). Default: none. Example: `webhook: { url: "${secret:CHAT_WEBHOOK}", format: teams }`.

### `alerts.channels.<name>.webhook.url`

**Type:** text · **Required**

The webhook's URL. A chat webhook's URL is its own password (anyone with it can post to the channel), so keep it in a secret: `${secret:CHAT_WEBHOOK}`. The engine shows only its scheme and host anywhere. Required. Example: `url: "${secret:CHAT_WEBHOOK}"`.

### `alerts.channels.<name>.webhook.format`

**Type:** `json`, `slack`, `teams`

What the posted body looks like:

- `json`: Ductus's own JSON, every field, for scripts and incident tools.
- `slack`: Slack incoming webhooks (also Mattermost and Rocket.Chat).
- `teams`: Microsoft Teams Workflows webhooks (an Adaptive Card; the old Office 365 connectors are being retired).

Default: `json`. Example: `format: teams`.

### `alerts.channels.<name>.webhook.ca`

**Type:** text

A CA to trust for the webhook's server besides the ones this server trusts (a `certificates:` entry in resources.yaml), for an internal tool with a private CA's certificate. Default: the system's trusted CAs only. Example: `ca: hospital-ca`.

### `alerts.channels.<name>.webhook.certificate`

**Type:** text

A client certificate to present to the webhook's server (a `certificates:` entry with its key), for tools that admit callers by certificate. Default: none. Example: `certificate: ductus-client`.

### `alerts.channels.<name>.pagerduty`

**Type:** settings, below

A PagerDuty service to open incidents on (Events API v2): an alert opens one when it fires, updates it when it gets worse, and resolves it when it recovers; PagerDuty's own escalation pages the people on call. Default: none. Example: `pagerduty: { routing_key: "${secret:PAGERDUTY_KEY}" }`.

### `alerts.channels.<name>.pagerduty.routing_key`

**Type:** text · **Required**

The service's integration key (an "Events API v2" integration on the service in PagerDuty). Anyone with it can open incidents there, so keep it in a secret. Required. Example: `routing_key: "${secret:PAGERDUTY_KEY}"`.

### `alerts.channels.<name>.pagerduty.url`

**Type:** text

Where events are sent, when it isn't PagerDuty's US service: the EU service (`https://events.eu.pagerduty.com/v2/enqueue`), or a stand-in for tests. Default: `https://events.pagerduty.com/v2/enqueue`. Example: `url: https://events.eu.pagerduty.com/v2/enqueue`.

### `alerts.channels.<name>.sms`

**Type:** text, or a list

Phone numbers that get a text message (the alert's one-line title), in international form (`+` and the country code). Needs `alerts.sms` (Twilio or AWS SNS). Keep it for critical alerts: a text at 3 AM for a warning teaches people to ignore texts. Default: none. Example: `sms: ["+15551234567"]`.

### `alerts.rules`

**Type:** list of settings, below

Which health states alert, how badly, and to whom. Each state is matched by the first rule that names it; a state no rule names doesn't alert (`ductus validate` says which). Default: none (nothing alerts). Example: `rules: [{ when: [error, stalled, stopped, hung], severity: critical, to: [oncall, chat] }, { when: [behind, fallback, silent, missed, keyless, hotspot, certificate], severity: warning, to: [chat] }]`.

### `alerts.rules.when`

**Type:** list of `error`, `stalled`, `behind`, `stopped`, `silent`, `missed`, `certificate`, `keyless`, `hotspot`, `fallback`, `hung`, `database` · **Required**

The health states this rule covers:

- `error`: a destination has quarantined messages someone must look at.
- `stalled`: a destination has had messages waiting for over a minute and sent none (its receiver is down, or a message keeps failing).
- `behind`: a destination's queue is past its `monitor.behind`.
- `fallback`: a destination's receiver is down and its messages go to its `fallback:` instead: nothing waits, but the receiver isn't getting them. Worth a warning: someone should look at the receiver, and at what it missed once it's back.
- `stopped`: an interface's code was stopped (it ran away or ran out of memory).
- `silent`: nothing received within `monitor.active_within`.
- `missed`: nothing received by `monitor.active_by`.
- `keyless`: an interface's ordering or dedupe keys read empty in most of its latest messages (`monitor.empty_keys`): usually a key path that doesn't match the sender's.
- `hotspot`: one lane of an interface carries most of its latest messages (`monitor.hotspot`): they're sent one at a time, usually because one key sends far more than the rest. Worth a warning, rarely more.
- `certificate`: a certificate the engine uses or connects to nears expiry, or expired.
- `hung`: the engine hung and its service ended it and started it again (open for an hour).
- `database`: maintenance the engine's tables need has waited a day (with `database: { maintenance: auto }` the engine couldn't do it; with `report`, nobody did). One alert for the database, whichever engines share it.

A paused destination never alerts: it's paused on purpose (one its `hold_after` paused is `stalled`: a person has to resume it). Required. Example: `when: [error, stalled, stopped]`.

### `alerts.rules.severity`

**Type:** `warning`, `critical` · **Required**

How bad these states are: `warning` (worth knowing today; held during quiet hours) or `critical` (act now; never held). An alert that goes from warning to critical is told again. An expired certificate is always critical. Required. Example: `severity: critical`.

### `alerts.rules.to`

**Type:** list of text · **Required**

Who is told: channel names from `channels`, and `owner` (whoever owns the destination or its interface: its `owner`, else `about.owner`, mailed at their account's email, an `owners:` entry, or the text itself if it's an address). Lead with team channels; add `owner` where a person should hear directly. Required. Example: `to: [oncall, chat, owner]`.

### `alerts.repeat`

**Type:** duration, or 0

While an alert stays open and nobody has acknowledged it, remind its recipients this often; `0` never reminds. Acknowledging (on the Alerts page) stops reminders until it gets worse or recovers. Keep it long where a channel pages someone. Default: `4h`. Example: `repeat: 1h`.

### `alerts.recovery`

**Type:** `true` or `false`

Tell the people who heard about an alert when it's fine again (after `settle`), so they can stand down. Default: `true`. Example: `recovery: false`.

### `alerts.settle`

**Type:** duration, or 0

How long a state must be fine before its alert counts as over. Bad again sooner, and the same alert goes on: a receiver flapping up and down is one alert, not dozens. `0` ends it at once. Default: `2m`. Example: `settle: 10m`.

### `alerts.quiet`

**Type:** settings, below

Hours when notifications of some severities wait until morning (warnings, overnight). A warning that comes and goes in the night is never sent, only kept in the history; one that turns critical goes at once. Default: none. Example: `quiet: { between: "22:00-06:00", severities: [warning] }`.

### `alerts.quiet.between`

**Type:** hours (06:00-22:00) · **Required**

The quiet hours, in ductus.yaml's `timezone` (by default the server's zone: mind a server or container that runs on UTC): `"22:00-06:00"`. Notifications due in them wait until they end. Required. Example: `between: "21:00-07:00"`.

### `alerts.quiet.severities`

**Type:** list of `warning`, `critical`

Which severities wait during the quiet hours. Keep `critical` out: a critical alert that waits until morning wasn't critical. Default: `[warning]`. Example: `severities: [warning]`.

### `alerts.heartbeat`

**Type:** settings, below

A URL the engine calls every `every` while it runs, for a service elsewhere that raises its own alarm when the calls stop (healthchecks.io, Better Stack, Uptime Kuma, a monitoring tool's push check). An engine that is down, or can't reach its database, can't send alerts itself: this is how anyone hears about it. Set it in production. Default: none. Example: `heartbeat: { url: "${secret:HEARTBEAT_URL}", every: 5m }`.

### `alerts.heartbeat.url`

**Type:** text · **Required**

The URL the engine calls (an HTTP GET) while it runs: the "ping" or "push" URL the watching service gives you. It often holds a secret: `${secret:HEARTBEAT_URL}`. Use a service that doesn't run on the engine's server, or it goes down with it. Required. Example: `url: "${secret:HEARTBEAT_URL}"`.

### `alerts.heartbeat.every`

**Type:** duration

How often it's called. Set the watching service's grace period to about twice this. Default: `5m`. Example: `every: 1m`.

### `alerts.heartbeat.ca`

**Type:** text

A CA to trust for the heartbeat's server besides the ones this server trusts (a `certificates:` entry in resources.yaml). Default: the system's trusted CAs only. Example: `ca: hospital-ca`.

### `alerts.heartbeat.certificate`

**Type:** text

A client certificate to present to the heartbeat's server (a `certificates:` entry with its key). Default: none. Example: `certificate: ductus-client`.

### `alerts.keep`

**Type:** duration (or years: 6y)

How long alerts' history (what fired, who was told, who acknowledged) is kept, in years (`1y`) or any duration. Default: `1y`. Example: `keep: 2y`.

### `alerts.certificates`

**Type:** settings, below

When an expiring certificate alerts (`certificate` in a rule): the steps before expiry. Default: 30, 14 and 7 days.

### `alerts.certificates.warn_before`

**Type:** list of duration

How long before a certificate expires its alert is told, in whole days: it fires at the first step (with the rule's severity) and is told again at each later one, then as critical once expired. No reminders between steps: the steps are the reminders. Counted from the earliest expiry in the certificate's chain. Pick the first step to leave time for your slowest renewal (a vendor's CA, a change board). Default: `[30d, 14d, 7d]`. Example: `warn_before: [45d, 14d, 3d]`.

### `owners`

**Type:** names, each with settings, below

Owners that aren't accounts here, by the name interfaces give in `about.owner`, with the address that reaches them: a team's mailing list (`"Lab Systems": { email: lab-systems@hospital.org }`). Alert rules with `to: owner` mail it. Owners who are accounts (best written as their email) need no entry. Default: none.

### `owners.<name>.email`

**Type:** text, or a list

The address, or addresses, that reach this owner: a team's mailing list. Alert rules with `to: owner` mail it for the interfaces and destinations this owner owns. Default: none. Example: `email: lab-systems@hospital.org`.

### `doctor`

**Type:** settings, below

Connection checks the engine runs by itself, as `ductus doctor` would: by default every six hours, only as far as each server's certificate (nothing logs in), so expiring certificates alert 30, 14 and 7 days ahead. Default: `schedule: 6h`, `mode: certificates`.

### `doctor.schedule`

**Type:** duration, or off

How often the engine checks its connections: a duration of at least `1m`, or `off`. The first check is a minute or two after the engine starts (at random, so engines started together don't check together). Each check takes well under a second for a handful of servers. Turn it off only if something else watches every certificate the engine connects to. Default: `6h`. Example: `schedule: 1h`.

### `doctor.mode`

**Type:** `certificates`, `full`

What a check covers:

- `certificates`: DNS, TCP and the TLS handshake of every connection with a certificate. Nothing logs in, so no service account's log fills up and none is ever locked out.
- `full`: everything `ductus doctor` checks, logins included (databases, SFTP, the directory), so a changed password is noticed before a message needs it.

Use `full` where the servers' owners agree to a login every `schedule`. Default: `certificates`. Example: `mode: full`.

### `database`

**Type:** settings, below

The engine's care of its own tables in Postgres: whether it runs the maintenance its measurements call for (`maintenance`), and the hours it may run what locks a table (`window`). Default: `maintenance: auto`, `window: "01:00-05:00"`. See docs/operate/database.md.

### `database.maintenance`

**Type:** `auto`, `report`

Who maintains the engine's tables:

- `auto`: the engine. Every hour it reads Postgres's statistics of its tables and runs what they call for, one statement at a time and never while its deliveries are behind: a `VACUUM` where autovacuum has fallen behind, an `ANALYZE` where statistics are stale, and in the `window`, a `VACUUM FULL` of a partition that is mostly empty space (after a shorter retention deleted most of it) and a `REINDEX CONCURRENTLY` of an invalid index. Each is logged and recorded in the audit log.
- `report`: a DBA. The engine runs nothing; the Database page, `GET /database` and `ductus doctor` show what's needed and the statement to run.

Either way the engine never touches the server's settings, its backups, or tables and indexes it didn't make, and never drops an index of its own. Use `report` where a DBA team runs all maintenance on the server and wants nothing run they didn't schedule. Default: `auto`. Example: `maintenance: report`.

### `database.window`

**Type:** hours (06:00-22:00)

The hours (on `timezone`'s clock) the engine may run maintenance that holds a table or reads it whole: compacting a partition (`VACUUM FULL` holds it for as long as it takes: seconds for a few hundred MB, minutes for gigabytes) and rebuilding an invalid index. Vacuums and analyzes that block nothing run any hour. Pick your quietest hours; work needed for a day without being done opens the `database` alert. Default: `"01:00-05:00"`. Example: `window: "22:00-04:00"`.

### `telemetry`

**Type:** settings, below

The engine's metrics pushed to an observability tool with OTLP (OpenTelemetry's protocol), besides `GET /api/v1/metrics` that Prometheus scrapes: `otlp: { endpoint, interval, headers }`. May use `${NAME}` and `${secret:NAME}` (a service's key goes in a header). Default: none (nothing pushed, no timer). Example: `telemetry: { otlp: { endpoint: http://localhost:4318 } }`.

### `telemetry.otlp`

**Type:** settings, below

Push the metrics to an OpenTelemetry collector or an observability service that takes OTLP over HTTP (Datadog, Dynatrace, Splunk, New Relic, Honeycomb, Grafana Cloud, Azure Monitor through a collector...), every `interval`. The same families and labels as `/metrics`, so dashboards and alerts read alike from either.

Use it where your tool takes pushes and can't scrape the engine (a cloud service that can't reach the server, a site whose monitoring is OpenTelemetry). Where Prometheus or an agent already scrapes `/metrics`, there's nothing to add. Off unless set: without it the engine runs no timer for it. Default: none. Example: `otlp: { endpoint: http://localhost:4318 }`.

### `telemetry.otlp.endpoint`

**Type:** text · **Required**

The collector's address, as `http://` or `https://`. Metrics go to its `/v1/metrics`, added unless the address already ends with it: give the base address your tool's docs give (`https://otlp.example.com/otlp` posts to `https://otlp.example.com/otlp/v1/metrics`). A local OpenTelemetry Collector listens on `http://localhost:4318`. Required. Example: `endpoint: https://otel-collector.hospital.org:4318`.

### `telemetry.otlp.interval`

**Type:** duration

How often the metrics are pushed, at least `1s`. Each push reads the queue sizes (one query, as a scrape does) and sends every series; most tools keep one point a minute or less. A push that fails isn't sent again: counters and histograms are totals since the engine started, so the next push carries what the failed one would have. Default: `60s`. Example: `interval: 15s`.

### `telemetry.otlp.traces`

**Type:** settings, below

Also send traces: a share of messages followed from receipt to each destination, so a slow one shows where its time went (the queue, the code, the receiver). To the same collector, at `/v1/traces`. No span holds a payload, an ordering key or a control id.

Use it when your tool shows traces and "why was this one slow" is a question you have; the metrics already say what's slow in general. Default: none (off). Example: `traces: { sample: 0.05 }`.

### `telemetry.otlp.traces.sample`

**Type:** number

The share of messages traced, over 0 and up to 1 (all of them). Each traced message is three or four spans, plus two or three per further destination, and most tools bill by the span: a feed of 100,000 messages a day at `0.01` is about 4,000 spans a day. `1` suits a test environment, or a feed of a few thousand a day. Default: `0.01`. Example: `sample: 0.05`.

### `telemetry.otlp.headers`

**Type:** names, each with text

HTTP headers sent with each push: how most services take their key. Keep the key in a secret (`${secret:NAME}`), read for the environment the engine runs in. Default: none. Example: `headers: { dd-api-key: "${secret:DD_API_KEY}" }`.

### `telemetry.otlp.ca`

**Type:** text

A CA to trust for the collector besides the ones this server trusts (a `certificates:` entry in resources.yaml), for an internal collector with a private CA's certificate. Default: the system's trusted CAs only. Example: `ca: hospital-ca`.

### `telemetry.otlp.certificate`

**Type:** text

A client certificate to present to the collector (a `certificates:` entry with its key), for collectors that admit senders by certificate. Default: none. Example: `certificate: ductus-client`.

