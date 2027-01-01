# resources.yaml: what interfaces share

`resources.yaml` defines, once and by a name, everything interfaces connect to that isn't a
source or a destination of their own: the databases their code queries, SFTP servers, HTTP APIs,
directories people sign in with, certificates and OpenPGP keys. Interfaces and their code use the name:

```ts
const row = await db("patient_db").one("SELECT mrn FROM patients WHERE id = $1", [id]);
const patient = await api("empi").get(`/patients/${mrn}`);
```

**Why names:** no address, login or password is ever written in an interface or its code. The
code is the same in every environment; `resources.yaml` fills in each environment's host with
`${NAME}` and its password with `${secret:NAME}` ([environments](environments.md)). The engine
logs in on the code's behalf, so the code never sees a credential. And because every connection
is named, `ductus doctor` can check each one from the server, `ductus impact` can say which
interfaces use it, and its certificate is watched for expiry.

**When not:** an interface's own source and destinations (an MLLP receiver, a folder) are in its
interface.yaml, not here, unless several share them: an SFTP server and an HTTP API are always
resources, so their login is in one place.

Every entry of every kind also takes `application`, `vendor` and `owner` (who to ask, best an
email address: its certificate's expiry alerts reach them with `to: owner`), for `ductus impact`
and alerts, and `custom:`, your own [documentation fields](documentation-fields.md).

## What uses an entry: assets

**What:** `ductus assets` lists everything interfaces share, each with how many use it: every entry
of this file, and [shared code](../write/index.md#code-shared-between-interfaces) (a file outside any
interface's folder that one loads). From the project of these guides:

```console
$ ductus assets
environment: dev
8 asset(s)

database
  provider_db     1 interface

api
  billing         1 interface
  empi            1 interface
  fhir            1 interface

shared code
  lib/codes.ts    2 interfaces, feeding 1 more
  lib/empi.ts     unused
  lib/mapping.ts  1 interface
  lib/x12.ts      1 interface

note: "unused" is what the project's files show: a name worked out in code (`db(name)`) can't be seen, nor can another project that shares the file
```

**When:** before you change one or take it down. Name it to see every interface that uses it, how,
who to ask, and the interfaces those feed through [routes](../write/routes-and-filters.md), which
see the change too:

```console
$ ductus assets lib/codes.ts
environment: dev

shared code lib/codes.ts

used by 2 interface(s):
  adt-in           imports it: PATIENT_CLASS, translate  (owner: integration-team)
  results-to-fhir  imports it: RESULT_STATUS, translate  (owner: integration-team)

which feed 1 more:
  adt-in → adt-to-billing  (owner: revenue-cycle-team)

exports:
  PATIENT_CLASS  used by adt-in
  CLASS_CODES    unused  (deprecated: use PATIENT_CLASS, which knows recurring patients (R) too)
  GENDER         unused
  RESULT_STATUS  used by results-to-fhir
  translate      used by adt-in, results-to-fhir

note: "unused" is what the project's files show: a name worked out in code (`db(name)`) can't be seen, nor can another project that shares the file
```

A shared file is listed with each thing it exports and who uses that one (1.4.4), so a change to
`RESULT_STATUS` above is a matter for `results-to-fhir` alone
([changing shared code](../write/index.md#changing-or-removing-shared-code)).

`--kind api` lists one kind, `--unused` what nothing names, whole files and single exports
(candidates for removal:
[look before you remove one](../nuances/impact.md#unused-means-nothing-in-this-projects-files-names-it-level-2)), and `--json` prints the same for a script
([`ductus assets`](../reference/cli/assets.md)).

The command reads the project's files, so it answers for a branch before it is deployed. The
console's [**Assets**](../operate/console.md#reports-impact-assets-owners-documentation-storage)
page shows the project the engine runs and adds what only the engine knows: messages a day behind
each asset, when its certificate or key ends, and the version of each interface (and of a shared
file) now running.

**Assets or impact?** `ductus assets` starts from a name in this project;
[`ductus impact`](about.md#why-fill-it-in) starts from the outside world: a vendor, an application
or a host, wherever it is named.

## Databases

[`databases`](../reference/config/resources.md#databases) are the databases interfaces' code
queries with `db("<name>")`: lookups, inserts, a nightly extract. Each is
[`postgres`](../reference/config/resources.md#databasesnamepostgres) or
[`sqlserver`](../reference/config/resources.md#databasesnamesqlserver).

```yaml
# resources.yaml
databases:
  patient_db:
    postgres:
      host: ${PATIENT_DB_HOST}
      database: patients
      user: ductus_lookup
      password: ${secret:PATIENT_DB_PASSWORD}
      tls: verify-full
      max_connections: 5
      application: Patient index
      owner: dba@hospital.org
  billing_db:
    sqlserver:
      host: ${BILLING_DB_HOST}
      database: Billing
      user: ductus
      password: ${secret:BILLING_DB_PASSWORD}
      application: Billing
      vendor: Cerner
```

- **The login**: give it only what the queries need, often read-only on a few tables or views.
  A wrong password makes messages wait and retry rather than quarantine: fixing it fixes them
  all ([nuance](../nuances/ordering.md#database-login-failures-make-messages-wait-not-fail-level-3)).
- **Connections**: each entry has a pool, shared by every interface's calls, of up to
  `max_connections` (default 5), opened as needed. A call that finds them all busy waits up to
  10 s, then fails as a temporary error (the message waits and is tried again). Raise it when
  calls queue while the database itself is quick, within what its DBA allows for every engine;
  don't raise it to cure slow queries. A busy interface with `isolation: dedicated` can have
  connections of its own ([`dedicated_pools`](delivery.md#dedicated-threads-and-connections)).
- **Postgres TLS** works as for the engine's own database: `tls: verify-full` checks the server's
  certificate against this server's trusted CAs (`ca:` names a private one); without `tls`, it's
  `prefer`, which checks nothing ([PostgreSQL's TLS](../install/postgres.md#tls-to-the-database)).
- **SQL Server is always TLS, verified**: `encrypt: mandatory` by default, `strict` (TDS 8) for
  servers set to force it; there's no unencrypted mode. `ca:` for the domain's CA where this
  server doesn't trust it; `name_in_certificate` when connecting by an alias or a listener's
  name ([nuance](../nuances/tls-sqlserver.md#sql-server-connections-are-verified-and-trust_server_certificate-is-for-labs-level-3)).
  A named instance is `instance: PROD`: its port comes from the SQL Server Browser (UDP 1434,
  which the firewall must let through).
- **SQL Server Windows logins** (`auth: windows`), where the DBA allows only those: without
  `user`, the engine logs in as the Windows service's own account (a gMSA is best: no password
  anywhere); with `user` and `password`, as that domain account. From Linux, always
  name the account: the engine gets its Kerberos ticket itself ([nuance](../nuances/sqlserver-windows-logins.md#auth-windows-the-engines-own-account-or-a-named-one-level-1),
  [from Linux](../nuances/sqlserver-windows-logins.md#from-linux-kerberos-needs-to-find-a-domain-controller-level-3)).

```yaml
# resources.yaml
databases:
  billing_db:
    sqlserver:
      host: ${BILLING_DB_HOST}
      instance: PROD
      database: Billing
      auth: windows          # as the service's account: on Windows, best a gMSA
```

**What code can do with one**, and what to watch for: one result set per call on SQL Server, a
query that writes is a write a crash can repeat, write names out (`db("patient_db")`, not
`db(name)`, so `ductus impact` can see it)
([databases and APIs](../nuances/databases-and-apis.md), [running twice](../nuances/delivery.md#your-transform-can-run-more-than-once-for-the-same-message-level-3)).

SQL Server, worth knowing before the first connection:

- **`encrypt: strict`** is TDS 8: TLS first, before anything else is said
  ([nuance](../nuances/tls-sqlserver.md#encrypt-strict-is-tds-8-tls-before-anything-level-3)). SQL Server 2022 on Linux refuses it whatever it's
  given; 2025 accepts it ([nuance](../nuances/tls-sqlserver.md#sql-server-2022-on-linux-doesnt-accept-encrypt-strict-level-3)).
- **Connecting by an alias, a listener or an address** the certificate doesn't list:
  `name_in_certificate` checks it for the right name
  ([nuance](../nuances/tls-sqlserver.md#connecting-by-a-name-the-certificate-doesnt-list-name_in_certificate-level-3)).
- **Its certificate is read through PRELOGIN**, as the connection meets it, and watched when
  verified ([nuance](../nuances/tls-sqlserver.md#sql-servers-certificate-is-read-through-prelogin-and-watched-when-verified-level-3)); verifying it costs nothing
  measurable ([measured](../nuances/tls-sqlserver.md#verification-costs-nothing-measurable-level-4)).
- **Windows logins (`auth: windows`)** from the service's own account are the *computer's*
  account on the network: give that a login ([nuance](../nuances/sqlserver-windows-logins.md#the-services-own-account-is-the-computer-on-the-network-level-3)).
  From Linux, name an account and the engine gets its Kerberos ticket itself, or name the domain
  controllers in `kdc` ([nuance](../nuances/sqlserver-windows-logins.md#from-linux-kerberos-needs-to-find-a-domain-controller-level-3);
  [what a connection costs](../nuances/sqlserver-windows-logins.md#from-linux-every-new-connection-asks-for-its-own-ticket-level-4)).
  Doctor and the start log say whether Kerberos or NTLM was used
  ([nuance](../nuances/sqlserver-windows-logins.md#kerberos-or-ntlm-doctor-and-the-start-log-say-which-level-3)). A refusal is 18452 (Windows said no)
  or 18456 (no login on SQL Server's side) ([nuance](../nuances/sqlserver-windows-logins.md#a-refused-windows-login-18452-is-windows-saying-no-18456-is-sql-server-level-2)),
  and Extended Protection set to Required refuses NTLM
  ([nuance](../nuances/sqlserver-windows-logins.md#extended-protection-set-to-required-refuses-ntlm-logins-level-3)).

## SFTP servers

[`sftp`](../reference/config/resources.md#sftp) entries are the servers `sftp` sources read from
and `sftp` destinations write to (`server: <name>`).

```yaml
# resources.yaml
sftp:
  quest:
    host: ${QUEST_SFTP_HOST}
    user: hospital
    private_key: ${secret:QUEST_SFTP_KEY}
    host_key: "SHA256:nThbg6kXUpJWGl7E1IGOCspRomTxdCARLviKw6E5SY8"
    application: Quest Lab Results
    vendor: Quest
```

- **Log in with a key** where the server takes one: `ssh-keygen -t ed25519 -f quest` makes a
  pair; the private half goes in a secret (`ductus secret set QUEST_SFTP_KEY --env prod <quest`),
  the public half (`quest.pub`) to the server's owner. A `password` works too.
- **`host_key`** is the server's key fingerprint, so a server pretending to be this one is
  refused before any password or key reaches it. Leave it out the first time: the connection
  fails, and the error gives the fingerprint the server presented. Check it with the server's
  administrator, then paste it in. When their key changes (a rebuilt server), connections fail
  until you update it: on purpose, since that's what an impostor looks like too.
- **A server that asks for the password with a prompt** (keyboard-interactive, as ProFTPD and many
  appliances do) gets the `password` as its answer. One that asks for anything more, such as a
  one-time code, can't be answered: ask its owner for an account that signs in with a key
  ([nuance](../nuances/files.md#an-sftp-server-that-asks-for-a-code-as-well-cant-be-used-level-2)).
- **An old server** that only has SHA-1 or CBC algorithms is refused, and the error says so:
  `legacy_algorithms: true` accepts them for that server only
  ([nuance](../nuances/files.md#an-sftp-server-with-only-old-algorithms-is-refused-until-you-say-otherwise-level-3)).

SFTP was never finished as a standard, and servers fill its gaps differently. These are tested
with the same steps: signing in, listing, picking up with a move and a delete, writing through a
temporary name, replacing a file, 24 MB there and back, and the connection cut while reading.

| Server | Version tested | What's different about it |
|---|---|---|
| OpenSSH | 10.0 (Debian 13) | Nothing: what most partners run |
| OpenSSH for Windows | 10.4 | A file its writer still has open is locked: pickup waits for it |
| ProFTPD (`mod_sftp`) | 1.3.8 | Takes a password only as the answer to its prompt; won't overwrite a file |
| Apache MINA SSHD | 2.15 | The Java server inside many integration products |
| SFTPGo | 2.7 | A virtual file system, often in front of cloud storage |
| OpenSSH, old algorithms only | 6.6 (2014) | Needs `legacy_algorithms: true` |

Others should work; if one doesn't, the error names the step that failed. Tell us which server it is.

## HTTP APIs

[`apis`](../reference/config/resources.md#apis) are the HTTP APIs the code calls with
`api("<name>")`, and that `http` destinations send through (`api: <name>`): a base URL, the
headers every request carries (the token), a timeout, and TLS.

```yaml
# resources.yaml
apis:
  empi:
    url: ${EMPI_URL}
    headers: { Authorization: "Bearer ${secret:EMPI_TOKEN}" }
    timeout: 10s
    application: EMPI
    owner: empi-team@hospital.org
```

- Paths in code and destinations go under the URL: `api("empi").get("/patients/1")` calls
  `${EMPI_URL}/patients/1`.
- A header the code or a destination sets itself replaces the API's of the same name
  ([nuance](../nuances/databases-and-apis.md#api-headers-the-apis-then-yours-level-2)).
- 5xx, 408 and 429 answers are retried by default
  ([nuance](../nuances/databases-and-apis.md#fetch-and-api-retry-5xx-408-and-429-by-default-level-3)).
- `ca:` for an API with a private CA's certificate, `certificate:` for one that asks for a client
  certificate (mutual TLS): both `certificates:` entries ([TLS](tls.md)).

### A token from OAuth2: `oauth2:`

Most FHIR servers, and every API that follows SMART Backend Services (Epic, Oracle Health, the
payer APIs), don't take a fixed token: you get one from their OAuth2 server, use it for a while,
and get another when it expires. `oauth2:` does that for the API, for both `api()` in code and
`http` destinations:

```yaml
# resources.yaml
apis:
  epic:
    url: https://fhir.epic.example.org/api/FHIR/R4
    oauth2:
      token_url: https://fhir.epic.example.org/oauth2/token
      client_id: ductus-epic-prod                      # what the server gave when you registered
      private_key: ${secret:EPIC_JWT_KEY}   # or client_secret: ${secret:EPIC_SECRET}
      scope: system/Patient.read system/Observation.read
```

- **Prove the client with a secret or a key.** `client_secret` goes to the token server with
  HTTP Basic (or in the form, with `client_auth: post`). `private_key` signs a short JWT for each
  token request instead (RS384 for an RSA key, ES384 for P-384), which is what SMART Backend
  Services ask for: the server keeps only your public key.
- **One token per API in each engine**, kept in memory, fetched again a minute before it expires,
  and once more if the API answers 401 to it. The token is added after the code builds the
  request: the code never sees it, and it isn't logged
  ([nuance](../nuances/databases-and-apis.md#an-oauth2-token-is-fetched-once-per-api-per-engine-and-again-after-a-401-level-2)).
- **A token that can't be had makes the message wait**: it is retried like a network failure,
  not quarantined, because no message is to blame. While it fails, the next token request waits 5
  seconds, so a broken setup doesn't flood the token server
  ([nuance](../nuances/databases-and-apis.md#when-the-token-server-refuses-messages-wait-they-arent-quarantined-level-2)).
- **Don't also set `Authorization` in `headers`**: the engine refuses it, because the token goes
  there.
- **`ductus doctor`** asks the token server for a token for each such API, and says what it
  answered.

Making the key and registering it: `ductus api key` prints a new P-384 key. Pipe it straight into
a secret, so it never sits in a file, then print the public half for the server's registration
page (its "JWK Set" or "public key" field). Here for an entry `ehr-key` with `private_key:
${secret:EHR_KEY}` and `key_id: demo-1`, in `dev` (add `--env prod` to both for production):

```text
$ ductus api key | ductus secret set EHR_KEY
saved EHR_KEY in secrets/dev.json
$ ductus api jwks ehr-key
{
  "keys": [
    {
      "crv": "P-384",
      "kty": "EC",
      "x": "779kZQ6oEtcabC5mus-4KAFfY2O0SO92jYPS6kC5B27-Ifi1lHNGWDed7njvyKZZ",
      "y": "0HqlZfEbOFsXlzAPsYnguJNMKf9wzJqGUZ5K1JJBOE8J1lYcXHV2iWd2JbGveDZG",
      "alg": "ES384",
      "use": "sig",
      "kid": "demo-1"
    }
  ]
}
```

The `kid` is `key_id` when you set it, else the key's thumbprint. Each environment has its own key
(a secret per environment), so test and production are registered separately.

## Directories

[`ldap`](../reference/config/resources.md#ldap) entries are the directories people sign in to
the web UI with (Active Directory, OpenLDAP): the server, its TLS and the service account that
looks people up. `auth.ldap` in ductus.yaml names the one to use and maps its groups to roles:
[People: users, tokens, the directory](people.md#signing-in-with-the-directory).

## Certificates

[`certificates`](../reference/config/resources.md#certificates) are the certificates the engine
presents (on its listeners, the API, and as a client certificate) and the CAs it trusts or
checks clients against, each by a name: [TLS and certificates](tls.md).

## OpenPGP keys

[`pgp`](../reference/config/resources.md#pgp) entries are the OpenPGP keys file and SFTP sources
and destinations decrypt, verify, encrypt and sign with: our secret key, and each partner's public
key, each by a name (not one a `certificates:` entry has): [OpenPGP](pgp.md#keys-in-resourcesyaml).
