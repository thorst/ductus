# HIPAA: the technical safeguards

What the HIPAA Security Rule asks of a system that handles patient data, which Ductus setting or
feature answers each point, and what stays your organization's job. It's written for the security
or compliance officer doing the risk analysis, and for whoever configures the engine for them.

**This isn't a compliance claim.** No software is "HIPAA compliant" by itself: the rule applies to
your organization, and how you configure, run and review a system is most of it. Ductus is also
before 1.0: [don't put real patient data through it yet](security.md). Outside the United States,
or for other sensitive data, the table still works as a checklist: most privacy laws ask for the
same things.

**Which text:** [45 CFR 164.312](https://www.ecfr.gov/current/title-45/subtitle-A/subchapter-C/part-164/subpart-C/section-164.312),
the rule as it was in force in December 2026. HHS proposed a stricter one in January 2025 (a second
factor and encryption required rather than "addressable"), not final when this was written: check
where it stands when you do your analysis. [If it becomes final](#if-the-proposed-rule-becomes-final)
says where Ductus would be.

*Required* means you must do it. *Addressable* doesn't mean optional: do it, or write down why
something else is reasonable for you.

## The safeguards, one by one

| The rule asks for | What Ductus has | What you do |
|---|---|---|
| **Access control**, (a)(1): only people and programs with the right to | Roles (`viewer`, `operator`, `admin`), and `payloads` on top for reading messages: without it, contents, ordering keys (usually MRNs) and full error texts are hidden ([roles and permissions](../configure/people.md#roles-and-permissions)) | Give each person the least role that does their job; give `payloads` by name, and review who has it |
| **Unique user identification**, (a)(2)(i), required | An account per person, local or the directory's; a token per script. No shared or built-in account | Don't share logins. Turn [`auth.token_sign_in`](../reference/config/ductus.md#auth) off once everyone has an account |
| **Emergency access procedure**, (a)(2)(ii), required | A local admin signs in when the directory is down; `ductus user` on the server makes or unlocks an account without signing in | Keep one local admin, its password sealed where the on-call can reach it. Write the procedure down, and try it once a year |
| **Automatic logoff**, (a)(2)(iii), addressable | A console session ends after 12 hours with nobody at the screen, 7 days at most; a page refreshing by itself [doesn't count as use](../nuances/web-ui.md#a-page-left-open-signs-itself-out-level-2) ([`auth.session`](../reference/config/ductus.md#auth)) | 12 hours is long for a shared screen: [shorten it](#settings-to-start-from), and lock workstations |
| **Encryption at rest**, (a)(2)(iv), addressable | Secrets are encrypted in the project. **Messages are not encrypted by Ductus**: they're in Postgres as received, and in any folder a file source or destination uses | Encrypt the disks (LUKS, BitLocker, the cloud's) of the database, its backups and those folders. Files that travel: [OpenPGP](../configure/pgp.md) |
| **Audit controls**, (b), required | The audit log: sign-ins, failed ones, every payload read (written before it's shown), resend, edit, pause, deploy and account change, with who, when and from where, kept six years ([actions](../reference/audit.md)) | Review it on a schedule; send it to your SIEM (`ductus audit export`). Log database logins in Postgres: [what's read with SQL isn't in it](../nuances/people.md#the-audit-log-records-who-did-what-and-what-it-leaves-out-level-2) |
| **Integrity**, (c)(1), and a way to tell that data wasn't altered, (c)(2), addressable | A message is stored before it's acknowledged and the stored original is never edited: a correction is [a new message linked to it](resend.md#edit-and-resend), with who and why. No API changes the audit log | Whoever has the database's login can change both, so limit who does. Ductus doesn't sign or checksum stored messages. Keep Postgres's data checksums on (`SHOW data_checksums`): they catch a failing disk, not a person |
| **Person or entity authentication**, (d), required | Passwords (argon2id, breached ones refused, lockout) or the directory's, and [a second factor](../configure/people.md#a-second-factor) (codes from an app, 1.0.2); certificates for systems ([`tls.clients`](../configure/tls.md#on-what-the-engine-listens-on)) | MLLP has no sign-in: use client certificates, or `allow:` with a firewall. A second factor for everyone is `auth.second_factor: required` (the default leaves it to each person) |
| **Transmission security**, (e)(1), with integrity controls, (e)(2)(i), and encryption, (e)(2)(ii), both addressable | TLS 1.2 and 1.3 on listeners, outbound connections, the console and the database. **MLLP is plain until you turn TLS on**, as on every engine ([TLS](../configure/tls.md)) | Turn it on wherever the partner can. Where one can't, use a VPN, and write that down. The database on another server: [`sslmode=verify-full`](../install/postgres.md#tls-to-the-database) |

## Settings to start from

For an engine that carries patient data. Everything else the table needs is on by default.

```yaml
# ductus.yaml, in part
auth:
  session: { idle: 30m, max: 12h }   # defaults: 12h and 7d
  token_sign_in: false               # people sign in as themselves, never with a script's token
audit:
  keep: 6y                           # the default
  payload_reads: true                # the default
  payload_read_window: 0s            # every read is a row; default: one per person and message per 10 minutes
```

`payload_read_window: 0s` makes the log longer (about 300 bytes a read); leave the default if
"at least once in these 10 minutes" is enough for your auditors. Then check:

- `api.listen` beyond `127.0.0.1` has [`api.tls`](../reference/config/ductus.md#apitls) or a TLS
  proxy in front. Behind a proxy, the audit log's address is the proxy's: keep the proxy's log too.
- `environments/prod.yaml` has `console: warn`, so a developer's `console.log(msg)` doesn't write a
  patient to the log ([console lines](../configure/environments.md#console-lines-from-your-code)).
- `ductus doctor` in production is clean: it names connections without TLS or not verified.

## Where patient data is

A risk analysis starts from this list.

| Where | How long | Protected by |
|---|---|---|
| The message store (Postgres) | Each interface's [retention](retention.md): 1, 3 or 7 weeks; unfinished messages until they're finished | Database access, disk encryption |
| Saved outputs and earlier versions of a resent message (Postgres) | The same | The same |
| Postgres's WAL, replicas and backups | Your backup policy: a message deleted here is still in last month's backup | Yours to encrypt and expire |
| Folders of file sources and destinations | Until something deletes them: Ductus doesn't | File permissions, disk encryption |
| The engine's log | Your log's rotation | Holds no message content, except what interface code writes with `console`, an interface put at `debug`, and file names ([logs](logs.md#what-not-to-look-for-in-the-logs)) |
| Test fixtures in the project's Git repository | For good | Never commit a real message: de-identify it first |

## What stays yours

- **The administrative and physical safeguards** (164.308, 164.310): the risk analysis, training,
  sanctions, the contingency plan, who gets into the server room.
- **Business associate agreements.** You run Ductus on your own servers: it sends nothing to the
  project, so downloading it makes nobody your business associate. Your cloud host, backup service
  and log service are, when patient data reaches them. So is anyone who helps you with access to
  your engine or database.
- **Backups and recovery**: the database is the DBA's to back up ([backups](../install/postgres.md#backups-are-the-dbas)),
  and a [standby](high-availability.md#a-standby-server-started-by-hand-community-edition) is yours to practice.
- **Patching**: watch for advisories and act on them ([when a vulnerability is announced](vulnerabilities.md)).
- **A breach**: the audit log says who read which message through Ductus. Export the period
  (`ductus audit export --since 2026-12-01`) before anything else, and keep it outside the engine.

## If the proposed rule becomes final

The January 2025 proposal would make encryption (at rest and in transit) and a second factor
required, with few exceptions. With Ductus today: in transit is a setting; at rest is the disk's
or the database service's; a second factor is `auth.second_factor: required` for local accounts
([a second factor](../configure/people.md#a-second-factor), since 1.0.2) and the directory's own
for directory accounts.
