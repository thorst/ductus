# Database schema

What Ductus keeps in PostgreSQL, for transparency (and for DBAs tuning the server). **This is not an API.** Tables and columns can change in any release; read and change data through the REST API (`/api/v1`) and the `ductus` commands, which keep working across versions. Queries written against these tables may break on upgrade.

**Don't add indexes to these tables, change them, or query them directly.** Their partitions, indexes and the statements against them are tuned together: a query from outside can hold locks a partition drop or a retention change waits for, and an index we didn't plan for slows every insert of the busiest table and can conflict with a later migration. Once the tables are changed, we can't vouch for the engine's speed. If something is missing (a report, a search, a field the API doesn't give you), [open an issue](https://github.com/thorst/ductus/issues): what you need is likely needed by others, and an API for it keeps working across versions. What's yours: the server's settings, backups and the disks ([sizing](operate/sizing.md)).

Changes only ever add (migrations in `crates/ductus-store/migrations`, see [architecture.md](architecture.md) invariant 4), so an older engine still runs on a newer schema: that's what makes rollback safe. A test checks that every table and column is described here.

Statuses (`status` columns): `0` pending, `1` sent, `2` filtered, `3` quarantined, `4` duplicate (messages only), `5` paused (deliveries only, 1.1: held by a pause of its message's key, `key_pauses`; its message stays pending).

## `messages`

Every message received, as received (the original is never changed). **Partitioned by retention tier, then by time** (migration 0010): `messages_t21` holds the 3-week tier (21 days), and its partitions cover a period each, named by their first day (`messages_t21_20261005`): a day for the 1w tier, a week (from Monday, midnight UTC) for 3w and 7w, about 24 partitions in all. They're created 3 days ahead; a partition is dropped once its whole period is older than its tier's days (see `retention`).

**The held area** (migration 0014) is tier `0`: `messages_held`, partitioned by month (`messages_held_202609`, bounds at midnight UTC). When a partition expires with messages someone still needs (pending, or quarantined for an interface that keeps them), those move here with their deliveries, and the partition drops. A month that's over is dropped once nothing in it is unfinished. The held tables are created when first needed.

| column | type | |
|---|---|---|
| `id` | bigint | From a sequence: arrival order within an interface. With `received_at`, the primary key (a partitioned table's key must include the partition column). |
| `received_at` | timestamptz | When it was stored. |
| `interface` | text | The interface's name. |
| `status` | smallint | Overall status: pending until every destination is done; then quarantined if any destination quarantined it, else sent if any sent it, else filtered. |
| `partition_key` | integer | The lane, from the ordering key in the interface's newest lane generation (`lane_generations`); a resend moves it to the newest generation. |
| `ordering_key` | text | The ordering key's value (e.g. the MRN), if the interface has one. |
| `control_id` | text | MSH-10 for HL7, when present. |
| `payload` | bytea | The message as received. |
| `last_error` | text | Why it was quarantined or filtered (`destination: reason; ...` with several destinations). |
| `updated_at` | timestamptz | Last status change. |
| `origin_id` | bigint | Routed from another interface (`source: internal`): the `id` of the message there. NULL for messages received from outside. Not indexed. |
| `tier` | smallint | The retention tier the row is stored in, in days (7, 21, 49: 1w, 3w, 7w): its interface's retention when it was stored, until a retention change moves it. 49 for rows stored by engines that don't know tiers. 0: in the held area. |

Indexes: primary key `(id, received_at, tier)` (a partitioned table's key must include its partition columns); `messages_pending (interface, partition_key, id) WHERE status = 0`; `messages_by_interface (interface, id)` (the message browser, newest first); `messages_quarantined (interface, id) WHERE status = 3`. Since migration 0056 (1.3.4), for search: `messages_by_key (ordering_key, received_at)` and `messages_by_control_id (control_id)`, made `ON ONLY` (instantly, holding up no write) on `messages` and each tier's table and attached; every partition made since gets them, and database maintenance builds them on the partitions made before (DOC023).

## `deliveries`

One row per queued message and destination: each destination's work queue and its status. Inserted in the same statement as the message. **Partitioned** like `messages` (`deliveries_t21_20261005`, same tier and bounds).

| column | type | |
|---|---|---|
| `message_id` | bigint | `messages.id`. |
| `received_at` | timestamptz | `messages.received_at` (finds the partition). |
| `destination_id` | integer | `destinations.id`. |
| `partition_key` | integer | The message's lane (copied, so the queue index needs no join); a resend puts the delivery back in its key's lane in the newest lane generation. |
| `status` | smallint | This destination's status. `5` while a key pause holds it (`paused_deliveries` lists them; no index on `deliveries` finds them). |
| `attempts` | integer | Failed attempts so far. |
| `last_error` | text | Last failure or the reason it was filtered/quarantined. |
| `output` | bytea | Exactly what was sent, only for destinations with `save_output: true`. |
| `updated_at` | timestamptz | Last change. |
| `tier` | smallint | Always its message's tier (a retention change, or the move to the held area, moves both in one statement). |
| `code_version` | integer | The code version that decided it (`code_versions.id`; migration 0027, 0.7.3.2): set with its final status by the engine's workers, sent, filtered or quarantined, also when the receiver refused it (the code decided to send). Null while pending (a resend clears it, keeping it in `message_actions.previous_code_version`), when a person decided it (dismissed, replaced by an edited copy), when the engine did without running code (a destination removed from interface.yaml, an older engine's status taken over at start), and on deliveries decided by engines before 0.7.3.2. No foreign key (it would cost a lookup per delivery saved; versions are never deleted). 4 bytes once set, nothing while null. Which deployment brought that version: the last `deployment_changes` row for the interface with `to_version` = this, at or before `updated_at`. |
| `resends` | integer | How many times a person resent it (migration 0038, 0.8.10): each resend adds one. Part of a [Ductus link](link-protocol.md)'s message id, so a resend is a new message to the receiving engine while a retry isn't. 0 on deliveries from before 0.8.10. |
| `fallback` | boolean | True when the destination sent it to its `fallback:` receiver while its own was down (migration 0052, 1.2.8); null otherwise (a resend clears it), and on every delivery before 1.2.8. Nothing on the rows that don't set it. |

Indexes: primary key `(message_id, received_at, destination_id, tier)`; `deliveries_queue (destination_id, message_id, partition_key) WHERE status = 0`, which is each destination's queue in arrival order (the lane is checked inside the index; migration 0011 replaced `deliveries_pending`, which had the lane second); `deliveries_quarantined (destination_id, message_id) WHERE status = 3` (quarantine counts without reading the table).

## `destinations`

Every destination the engine has been configured with. Deliveries refer to it by `id` (a small integer instead of repeating names in every row).

| column | type | |
|---|---|---|
| `id` | integer | Identity. |
| `interface` | text | The interface's name. |
| `name` | text | The destination's name, as under `destinations:` (`default` on databases that ran an interface with the singular `destination:` before 0.7.4). |

Indexes: primary key `id`; unique `(interface, name)`.

## `dedupe_keys`

Keys of recently seen messages, for interfaces with `dedupe:`. Claimed in the same transaction as the message insert. Old keys are deleted hourly.

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `key` | text | The message's key values, joined. |
| `seen_at` | timestamptz | Last time it was seen (a repeat outside the window renews it). |

Indexes: primary key `(interface, key)`; `seen_at` (for the hourly cleanup).

## `link_streams`

The streams a receiving [Ductus link](link-protocol.md) has taken (since 0.8.10): one per sending destination and receiving interface. Made at a stream's first connection.

| column | type | |
|---|---|---|
| `key` | serial | What `link_received` refers to it by. |
| `engine` | text | The sending engine: its certificate's name. |
| `stream` | text | The sender's stream id (a hash of its engine, interface and destination). |
| `interface` | text | The receiving interface here. |
| `sender_interface` | text | The sending interface, as its messages name it (the latest seen); null until one does. |
| `first_seen` | timestamptz | The stream's first connection. |
| `last_seen` | timestamptz | Its latest connection. |

Indexes: primary key `key`; unique `(engine, stream, interface)`.

## `link_received`

The link id of every message a stream brought (since 0.8.10), written in the same transaction as the message: a message the sender sends again (after a lost ack, a reconnect, a crash of either side) is found here and acknowledged without being stored twice. Also where the message browser finds where a message came from. Rows older than the longest retention of the link's receiving interfaces are deleted hourly, 10,000 at a time.

| column | type | |
|---|---|---|
| `stream` | integer | `link_streams.key`. |
| `lane` | integer | With `id` and `resend`, the link id: the sending destination's lane. |
| `id` | bigint | The message's id on the sending engine. |
| `resend` | integer | How many times a person there resent it (0: the first time); a resend is a new message here. |
| `message_id` | bigint | The message here. |
| `received_at` | timestamptz | When it was stored here (with `message_id`, its partition). |
| `sent_received_at` | timestamptz | When the sending engine received it. |
| `first_engine` | text | The engine that first received it, when the sending engine had it over a link too (a relay; migration 0046, 1.1.7). Null when the sending engine received it first. |
| `first_id` | bigint | Its id there. |
| `first_received_at` | timestamptz | When that engine received it. |
| `provenance` | text | What each engine on its way signed, as the JSON array of steps of the [link's protocol](link-protocol.md#provenance) (migration 0063, 1.4.12). Null when it came unsigned. |

Indexes: primary key `(stream, lane, id, resend)`; `message_id` (where a message came from); `received_at` (for the hourly cleanup).

## `link_certificates`

The certificates linked messages were signed with (migration 0063, 1.4.12): each once, however many messages it signed, and kept after its renewal, so an old message can be checked again. Public certificates only, never a key.

| column | type | |
|---|---|---|
| `fingerprint` | text | SHA-256 of the signer's certificate (DER), in hex: `cert` in `link_received.provenance`. |
| `chain` | bytea[] | The certificate, then its intermediates, each as DER. |
| `first_seen` | timestamptz | When it first came. |

Indexes: primary key `fingerprint`.

## `source_state`

What sources remember between runs, always written in the same transaction as the messages it accounts for: file progress (`file:<name>`: size, time, byte offset, records, done) and schedules (`schedule`: anchor, previous run).

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `key` | text | What it is (`file:lab.csv`, `schedule`). |
| `value` | jsonb | The state. |
| `updated_at` | timestamptz | Last change. |

Index: primary key `(interface, key)`.

## `api_tokens`

REST API tokens (`ductus token create`, or `POST /api/v1/tokens`). Only a hash of each token is kept; the token itself is shown once. Revoked tokens stay, for the record.

| column | type | |
|---|---|---|
| `id` | integer | Identity. |
| `name` | text | Who or what uses it (`ci`, `monitoring`). One live token per name. |
| `role` | smallint | `0` viewer (reads), `1` operator (also drain and connection checks), `2` admin (also tokens). |
| `hash` | bytea | SHA-256 of the token (tokens are 32 random bytes, so a slow password hash adds nothing). |
| `created_at` | timestamptz | When it was made. |
| `last_used_at` | timestamptz | Last use, to the minute (written at most once a minute per token). |
| `revoked_at` | timestamptz | When it was revoked; it stops working at once. |
| `user_id` | integer | The user it belongs to (`users.id`); none for a service token made by an admin. A user's token stops working when the user is disabled and never goes above the user's role or permissions. |
| `permissions` | text[] | Extra permissions (`payloads`, `audit`); admins have all. |

Indexes: primary key `id`; unique `hash`; `api_tokens_live_name (name) WHERE revoked_at IS NULL` (unique); `api_tokens_user (user_id)`.

## `users`

People who sign in (`ductus user create`, or `POST /api/v1/users`). Passwords are argon2id hashes; no password is ever stored or logged. Accounts are disabled, never deleted: the audit trail names them.

| column | type | |
|---|---|---|
| `id` | integer | Identity. |
| `username` | text | Sign-in name; not case sensitive (unique on `lower(username)`). |
| `display_name` | text | For people reading the UI. |
| `email` | text | Where alerts for this person go. |
| `role` | smallint | `0` viewer, `1` operator, `2` admin (as tokens). |
| `permissions` | text[] | `payloads` (may read message payloads), `audit` (may read the audit log). Admins have both. |
| `source` | text | Where the password is checked: `local`, or `ldap` (a directory; no hash kept). |
| `password_hash` | text | argon2id, a self-describing string; null when the password lives elsewhere. |
| `must_change_password` | boolean | Set when an admin made or reset the password: the next sign-in can do nothing but change it. |
| `disabled_at` | timestamptz | When it was disabled: sessions and tokens stop at once. |
| `failed_logins` | integer | Wrong passwords counted within the lockout window. |
| `last_failed_at` | timestamptz | The latest wrong password (starts a new window when the last one is over). |
| `locked_until` | timestamptz | Past the limit, the account is refused until then. |
| `created_at` | timestamptz | |
| `last_sign_in_at` | timestamptz | |
| `directory_checked_at` | timestamptz | `ldap` accounts: when the directory was last asked about them (each sign-in, and every `auth.ldap.refresh` while they have a session or a token). |
| `directory_refused_at` | timestamptz | `ldap` accounts: when the directory said no (in no Ductus group, disabled or deleted there). The account can't act (sessions ended, tokens stopped), like a disabled one, until a directory check says yes again; separate from `disabled_at`, which is an admin's decision here. |
| `directory_id` | text | `ldap` accounts: the person's id in the directory, `<attribute>:<value>` (`entryUUID:…`, or `objectGUID:hex:…` for Active Directory's 16 bytes; `auth.ldap.attributes.id`). Set at the first sign-in or refresh that reads it (null before 0.6.7.1, and with `id: none`). A refresh looks the person up by it. |
| `second_factor_key` | bytea | Local accounts with a second factor (1.0.2): the authenticator app's key, sealed with the engine's `DUCTUS_SECRET_KEY` (ChaCha20-Poly1305, bound to this `id`): a 12-byte nonce, then the ciphertext. Null: no second factor. Cleared by a reset (`ductus user reset-second-factor`, the Users page). |
| `second_factor_pending` | bytea | A key shown for scanning and not yet confirmed with a code from the app (sealed the same way); it becomes `second_factor_key` when confirmed. |
| `second_factor_at` | timestamptz | When the second factor was set up. |
| `second_factor_step` | bigint | The last 30-second step (Unix seconds / 30) whose code was taken: a code older or the same is refused, so each works once. |
| `recovery_codes` | bytea[] | The SHA-256 of each one-time recovery code not used yet (ten at a time); a used one is removed. |

Directory accounts (`source = 'ldap'`) are made at their first sign-in; their role, permissions, display name and email are the directory's, rewritten at every sign-in and refresh (migration 0022 added the two `directory_` columns). An account is the directory's *person* once its `directory_id` is known (0.6.7.1, migration 0025): when the directory renames their sign-in name, `username` takes the new one; when it gives a departed person's sign-in name to someone new, the earlier account is renamed `<name>#<id>` (its own `id`) and refused, so its tokens stay dead, and the new person gets an account of their own.

Indexes: primary key `id`; unique `users_username (lower(username))`; unique `users_directory_id (directory_id) WHERE directory_id IS NOT NULL`.

## `user_names`

What an account was called before (0.6.7.1, migration 0025): every change of its username, display name or email (an admin's edit, the directory's at a sign-in or refresh, a name moved aside) keeps the old value here, in the same transaction as the change. Kept as long as the account. Empty old values aren't kept.

| column | type | |
|---|---|---|
| `id` | bigint | Identity. |
| `user_id` | integer | `users.id` (deleted with it). |
| `kind` | text | `username`, `email` or `display_name`. |
| `value` | text | The value it had. |
| `until` | timestamptz | When it changed. |

Indexes: primary key `id`; `user_names_value (lower(value))`; `user_names_user (user_id)`.

## `user_settings`

A user's own choices, so they follow them to any machine. Today: the theme and the custom colors.

| column | type | |
|---|---|---|
| `user_id` | integer | `users.id`. Primary key. |
| `theme` | text | `system`, `light`, `dark`, `contrast` or `custom`. |
| `colors` | jsonb | The five custom colors and the values worked out from them, as the UI saves them. |
| `updated_at` | timestamptz | |

## `api_sessions`

Web UI sessions: a browser signs in with a username and password, or a token (`POST /api/v1/session`), and gets a cookie instead of keeping either. A session acts with its user's or token's role and ends when the user is disabled or the token revoked, when it's been idle too long (12 hours unless `auth.session` says otherwise), or at most 7 days after sign-in. Expired sessions are deleted when the next one is made.

| column | type | |
|---|---|---|
| `id` | integer | Identity. |
| `hash` | bytea | SHA-256 of the cookie's value (32 random bytes). |
| `token_id` | integer | The token it signed in with (`api_tokens.id`); none for a user's session. |
| `user_id` | integer | The user it signed in as (`users.id`); none for a token's session. Exactly one of the two is set. |
| `created_at` | timestamptz | Sign-in. |
| `last_seen_at` | timestamptz | Last use, to the minute (written at most once a minute). |
| `expires_at` | timestamptz | When it ends at the latest, whatever its use. |

Indexes: primary key `id`; unique `hash`; `api_sessions_expires (expires_at)`; `api_sessions_user (user_id)`.

## `message_actions`

What people did to messages through the API (`POST /api/v1/messages/{id}/resend`, `/messages/resend`, `/messages/{id}/edit`, and a period sent again to one destination, `.../destinations/{destination}/resend`, 1.1): one row per message and destination acted on, with the delivery as it was before, so nothing an action changes is lost. A **resend** puts the delivery back to pending in place (same message, same id); an **edit** queues a corrected copy (a new message) and marks the original's quarantined delivery to that destination filtered ("replaced by edited copy N"). Not dropped with the messages' partitions: it's the record of who did what (step 8's audit log builds on it; no purge yet).

| column | type | |
|---|---|---|
| `id` | bigint | Identity. |
| `at` | timestamptz | When. |
| `action` | text | `resend`, `edit` or `dismiss` (a quarantined delivery closed without sending: it became `filtered`, "dismissed by NAME: reason"). |
| `token_id` | integer | The API token used (`api_tokens.id`). |
| `user_id` | integer | The person who acted (`users.id`), when it was one (their token's owner counts). |
| `actor` | text | The user's or token's name at the time (names can be reused). |
| `reason` | text | Why, if given. |
| `message_id` | bigint | The message acted on (for an edit: the original). |
| `received_at` | timestamptz | Its `received_at` (with `message_id`, finds it in its partition while it's kept). |
| `interface` | text | Its interface. |
| `destination_id` | integer | The destination (`destinations.id`). |
| `previous_status` | smallint | The delivery's status before (as `deliveries.status`); none if the message had no delivery for that destination (a period resend gave it one: a destination added after the message). |
| `previous_attempts` | integer | Its attempts before (a resend starts them over). |
| `previous_error` | text | Its `last_error` before. |
| `previous_output` | bytea | What was sent before, for destinations with `save_output: true` (sending again replaces it). A copy of a payload, so it is set to NULL once the action is older than the interface's message retention (the row stays). |
| `previous_code_version` | integer | The code version that had decided the delivery (`deliveries.code_version` before: `code_versions.id`; migration 0027, 0.7.3.2); null when no code had, or an engine before 0.7.3.2 did. |
| `copy_id` | bigint | `edit`: the copy's message id. |
| `audit_id` | bigint | The `audit_log` row of the request that made this action (one request, e.g. a bulk resend, makes one audit row and one action per delivery). No foreign key: both are trimmed after `audit.keep`. |

Indexes: primary key `id`; `message_actions_message (message_id)`; `message_actions_copy (copy_id) WHERE copy_id IS NOT NULL`; `message_actions_audit (audit_id) WHERE audit_id IS NOT NULL`; `message_actions_outputs (at) WHERE previous_output IS NOT NULL` (finds the copies to clear). Rows older than `audit.keep` (default 6 years) are deleted hourly in batches of 5,000.

## `audit_log`

Who did what, to what, from where, and how it ended. Written in the transaction of the change itself where there is one (a resend, a dismissal, an account change), and before the action where there isn't (a pause, a drain; the action is refused if the row can't be written). Payload reads are written before the payload is returned. Not tied to users or tokens by a foreign key: it must say who acted long after the account is gone. Rows older than `audit.keep` are deleted hourly in batches of 5,000.

| column | type | |
|---|---|---|
| `id` | bigint | Identity. |
| `at` | timestamptz | When. |
| `actor_kind` | text | `user`, `token`, `system` (the engine, or someone at the server's command line) or `anonymous` (a sign-in as a name nobody has; what they typed isn't kept, it may be a password). |
| `actor_id` | integer | `users.id` or `api_tokens.id`, by `actor_kind`. |
| `user_id` | integer | The person behind it: the user, or the owner of a user's token. What `GET /me/activity` reads. |
| `actor_name` | text | The user's or token's name at the time (a snapshot). |
| `via` | text | `session` (the web UI), `token`, `cli`, `engine`; none for rows made from `message_actions` when this table was added. |
| `ip` | inet | The address the connection came from (a proxy's address behind one). |
| `action` | text | `session.sign_in`, `session.failed`, `session.sign_out` (also ending one's other sessions: `detail.sessions`), `password.change`, `password.reset`, `second_factor.enrol` (someone set up a second factor, 1.0.2), `second_factor.remove` (removed their own), `second_factor.recovery_codes` (made new recovery codes), `license.install` (a license file installed, 1.2.1: `subject` its id, `detail.customer`, `detail.expires`, `detail.features`, `detail.production_nodes`), `user.reset_second_factor` (an admin, or `ductus user reset-second-factor`, removed someone's), `user.create` (also a directory account's first sign-in, by `directory`), `user.update`, `user.disable`, `user.unlock`, `user.sign_out` (an admin signed a person out everywhere: `detail.sessions` ended, 0.9), `user.directory_change` (the directory changed an account's role, permissions, name or email, or let it back in), `user.directory_refused` (the directory said no to an account: its sessions ended), `token.create`, `token.revoke`, `message.payload.read` (also an archived message's, 1.3.4), `message.search` (1.3.4: `detail.key`, `detail.control_id`, `detail.interface`, `detail.status`, `detail.from`, `detail.to`), `message.resend` (a resend that put back only quarantined deliveries, whether or not it named their destinations), `message.try` (a message tried through an interface's code from the console or the API, sending nothing, 1.1.5: `detail.source` `pasted` or `stored`, `message_id` for a stored one, `detail.destination`), `message.replay` (one that sent again a delivery that had finished as sent or filtered), `message.edit`, `archive.replay` (archived messages queued again as new messages, the official build, 1.3.7: `interface` the one they went to, `detail.from`, `detail.to`, `detail.key`, `detail.control_id`, `detail.type`, `detail.status`, `detail.source` the archived messages' interface, `detail.destinations`, `detail.messages`, `detail.skipped` by why; each copy in `archive_replays` with this row's id), `message.dismiss`, `destination.pause` (by a person, or by the engine for a destination's `hold_after`, 1.2.8: `detail.reason`, `detail.hold_after` in seconds), `destination.resume`, `destination.pause_key` (one ordering key of a destination paused, 1.1: `detail.key`, `detail.reason`, `detail.until`, `detail.quarantine`), `destination.resume_key` (resumed, by someone or by the engine at its `until`: `detail.key`), `destination.resend` (a period sent again to one destination, 1.1: `detail.which`, `detail.since`, `detail.until`, `detail.key`, `detail.messages`, `detail.done` by what each delivery was, `detail.stopped`), `interface.link_pause` (a `source: link` interface's sending engines asked to hold their messages, 0.8.10: `detail.reason`, `detail.until`), `interface.link_resume`, `interface.console` (an interface's own `console` level for a while, 0.9.5: `detail.level`, `detail.until`, `detail.reason`), `interface.console_end` (ended early), `engine.drain`, `engine.resume`, `lookups.clear` (the shared lookup cache emptied, 1.4.11: `detail.answers`), `engine.export` (the database without its messages written to a file, `ductus export`, 1.1.8: `detail.file`, `detail.sealed`, `detail.schema`, `detail.tables`, `detail.left_unsent`), `engine.import` (an export written into this database, `ductus import`: `detail.from`, `detail.rows`, `detail.schema`), `retention.purge`, `archive.move`, `archive.lock` and `archive.object_delete` (by the engine, 1.3.9: what it deleted, moved to the cold tier and locked; a dropped partition's `detail.interfaces` names everyone with messages in it), `retention.change` (by the engine: `detail.from`, `detail.to`, `detail.waiting` for a retention; `detail.archive` with `from`, `to` and `waiting` for an archive's windows, 1.3.3), `retention.confirm` (a shorter retention or shorter archive windows), `database.maintenance` (by the engine, 1.3.2: `detail.action`, `detail.target`, `detail.why`, `detail.took_ms`, `detail.bytes_before`, `detail.bytes_after`, or `detail.error`), `doctor.run`, `audit.export`, `alert.ack`, `alert.silence`, `alert.unsilence`, `alert.test` (a test notification to a channel), `engine.start`, `engine.stop`, `engine.handover` (this engine took over from another: `systemctl reload`, an upgrade or a deploy; `detail.from` and `detail.to` with version, pid and instance, `detail.sending_paused_ms`), `engine.reload` (this engine applied its project folder as it is now, `ductus reload` or `systemctl reload`, 0.7.5.3: `detail.applied` `in_place`, `nothing` or `refused`, `detail.ok`, `detail.by`, `detail.reason`, `detail.interfaces` it changed, `detail.deployment`, `detail.outcome`, `detail.took_ms`; one that needed the handover is the new engine's `engine.handover`), `engine.refused` (a start refused: another live engine runs some of its interfaces, `detail.reason` `owned`; a cluster member whose `ordering` differs from the running members', `cluster_lanes` with `detail.why`, 1.2.3; before 0.7.4.4.4 also `lanes`, its lanes would strand waiting messages, and `handover_lanes`, a handover would lower lanes), `interface.stopped`, `interface.partitions_raised` (before 0.7.4.4.4: an interface started with more lanes while messages waited, so a key's new messages could pass its older ones), `interface.lanes_changed` (an interface's `ordering` changed: a lane generation added; `detail.before`, `detail.now`, `detail.key_changed`, `detail.adopted` when an older version ran it since, `detail.waiting`, `detail.first_lane`), `interface.lanes_settled` (nothing waits in its old lanes: they were deleted; `detail.lanes`, `detail.first_lane`, `detail.seconds` since the engine started), `release.store` (a release stored with `POST /releases`; `subject` its short id, `detail` its project, commit, maker and reason), `release.check` (a stored release checked against this engine's environment; `detail.environment`, `detail.ok`, `detail.problems`), `release.deploy` (a release deployed to this engine, or a deploy refused or failed: `detail.ok`, `detail.outcome`, `detail.reason`, `detail.check`, `detail.reused_check`), `release.force` (a release deployed over someone else's work the "replaces" check named: `detail.replaces`, `detail.reason`), `release.rollback` (this engine rolled back to a release it ran before, or a rollback refused or failed: `detail.ok`, `detail.outcome`, `detail.reason`, `detail.from`, `detail.undoes`), `release.schedule` (a deploy scheduled for a time, 1.1.4: `detail.at`, `detail.release`, `detail.rollback`, `detail.interfaces`, `detail.reason`, `detail.check`), `release.unschedule` (a scheduled deploy cancelled: `detail.scheduled`), `release.schedule_missed` (by the engine: a scheduled deploy more than 15 minutes past its time, not deployed: `detail.at`, `detail.by`, `detail.outcome`), `release.download` (a stored release's file downloaded with `GET /releases/{id}/file`), `release.pull` (a release brought here from the engine this one pulls from, `DUCTUS_PROMOTE_FROM`, stored new: `detail.from`, `detail.environment`, besides `release.store`'s). |
| `subject` | text | What it was done to: a username, a token name, `interface/destination`. |
| `interface` | text | The interface it concerns. |
| `message_id` | bigint | The message, when the request was about exactly one. |
| `outcome` | text | `ok`, `denied` or `failed`. |
| `detail` | jsonb | More, by action: the reason, the messages and destinations of a bulk request, the version and previous run for `engine.start` (`previous`: `first`, `stopped`, `unclean`, or `hung` with `hung_at`, `hung_recently` and `stall_report`, 1.2.10). Never a password, token or payload. |

Indexes: primary key `id`; `audit_log_at (at)`; `audit_log_actor (actor_kind, actor_id, at)`; `audit_log_user (user_id, at)`; `audit_log_action (action, at)`; `audit_log_interface (interface, at)`; `audit_log_interface_changes (interface, at)` where the row names an interface, isn't a payload read and was allowed (migration 0028: what `ductus history` reads, without reading through an interface's payload reads); `audit_log_message (message_id)`.

## `retention`

Each interface's retention as the engine applied it, and the change in progress. Changes run one at a time per interface: a different value configured meanwhile waits in `waiting`, and so does a shorter one (it deletes messages) until someone confirms it (`ductus retention confirm`).

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `days` | smallint | The tier its new messages go to (the target of a running change). |
| `changing_from` | smallint | Set while a change runs: the tier it's changing from. The interface's rows in other tiers are being moved into `days`, or deleted when they're past its window, in small batches. |
| `rows_left` | bigint | Rows still to move or delete (counted when the change started, then counted down). |
| `waiting` | smallint | A configured value not applied yet. |
| `confirmed` | smallint | A shorter `waiting` value someone confirmed. |
| `changed_at` | timestamptz | When the current value, or the running change, started. |
| `updated_at` | timestamptz | Last change. |
| `purge_quarantined` | boolean | `quarantined: purge`: its quarantined messages go with their expired partition instead of moving to the held area (`false`, the default: kept until resolved). |

Index: primary key `interface`.

## `engines`

Every run of an engine on this database (migration 0023). While it runs, an engine holds a session advisory lock with `lock_key` on a connection of its own; that is what "alive" means here (`pg_locks`), so a crash or power loss needs no timeout to wait out (the server frees the lock with the session; the lock connection asks it to notice a vanished client within ~25 s). A refused start leaves no row. Rows of engines that started more than `audit.keep` ago, own nothing and aren't alive are deleted by the hourly audit job.

| column | type | |
|---|---|---|
| `instance` | text | The run's name, as `audit_log` `engine.start`/`engine.stop` carry it in `detail.instance`. |
| `lock_key` | bigint | Its advisory lock (positive, below 2^62: `pg_locks` shows it as `classid` × 2^32 + `objid`). |
| `host` | text | The server it runs on. |
| `pid` | integer | Its process id there. |
| `version` | text | The engine's version. |
| `environment` | text | `--env`. |
| `started_at` | timestamptz | When it started. |
| `stopped_at` | timestamptz | Set by a clean stop (and by a handover, which passes its `interface_owners` rows to the new engine). NULL and not alive: it crashed. |
| `standby` | boolean | A standby waiting to take over (`ductus run --standby`, the official build, migration 0048): alive, owning nothing. Its row goes when it starts (a new row) or stops. |
| `cluster` | text | The cluster it's a member of (`ductus run --cluster`, the official build, migration 0049); NULL: an engine on its own. |
| `pools` | text[] | The pools a cluster member runs (`ductus run --pool`, migration 0050): it claimed only the interfaces whose `pool:` is one of them. NULL: started without `--pool` (the pool `default`), or not in a cluster. |
| `role` | text | What a cluster member does (`ductus run --role`, migration 0050): `intake` (listens and stores, reads no lane) or `deliver` (reads lanes, listens for nothing). NULL: both. The coordinator leases lanes only to members that deliver, and an interface's owner row (its file pickup and schedules) only to members that take input. |
| `cold_tier` | boolean | An engine of 1.3.6 or later (migration 0059): its purge queues a cold segment's object for deletion. Older engines' rows keep `false`, and the archive's cold tier moves nothing while one of them runs (its purge would delete a cold segment's row and leave the object behind). |
| `cold_lock` | boolean | An engine of 1.3.8 or later (migration 0061): its purge leaves locked segments until their dates. Nothing is locked while an engine with `false` runs. |

Indexes: primary key `instance`; unique `lock_key`.

## `interface_owners`

Which engine runs each interface's workers, file pickup and schedule: one engine per interface across every engine on the database. An engine claims all of its (queued) interfaces at start, before changing anything for them, all or none; a row whose engine isn't alive any more is taken over. A deploy in place claims an interface it adds the same way (refused when a live engine has its row) and deletes the row of one it removes. Respond-mode HTTP interfaces aren't claimed (no queue). A clean stop deletes its rows.

In a cluster (1.2.3, migration 0049) the row is the cluster's: another member's claim of the interface succeeds (it joins, in `interface_members`), and the member named here runs its file pickup and schedule while every member reads its share of the lanes (`lane_leases`). A row whose engine ended while another member of its cluster that runs the interface lives isn't taken over by a claim: the coordinator passes it to a live member, and a member's clean stop passes it to the oldest other live one. With roles (1.2.5) the coordinator keeps it on a member that takes input (not `--role deliver`), moving it to one when a member that only delivers holds it.

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `instance` | text | `engines.instance` (deleted with it). |
| `since` | timestamptz | When it was claimed. |

Indexes: primary key `interface`; `interface_owners_instance (instance)`.

## `interface_members`

Which members of a cluster run each interface (1.2.3, migration 0049): whom the cluster's coordinator may lease its lanes to (since 1.2.5 only those that deliver: not `engines.role` `intake`). A member lists only its pools' interfaces (`engines.pools`). Written with a cluster member's claim; deleted by its clean stop, by the coordinator once the member ended, and by any later claim of the interface once it isn't alive. An engine on its own has none.

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `instance` | text | `engines.instance`. |
| `since` | timestamptz | When it joined. |

Index: primary key `(interface, instance)`.

## `lane_leases`

Which member of a cluster reads each lane of a clustered interface (1.2.3, migration 0049): the only one that reads it, so a patient's messages stay in order whichever member stored them. Written by the cluster's coordinator (the official build): a lane nobody reads, or whose member ended, gets its row at once; a lane read by a live member moves by `moving_to`, and the holder hands it over (`instance` becomes `moving_to`) once its workers have saved what they had in hand. A member's clean stop deletes its rows (the coordinator leases them again); an engine on its own that claims the interface deletes the interface's rows. No row: nobody reads that lane yet.

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `lane` | integer | The lane (`messages.partition_key`), of any of its generations (`lane_generations`). |
| `instance` | text | The member that reads it (`engines.instance`). |
| `moving_to` | text | The member it's moving to; NULL: not moving. |
| `since` | timestamptz | When `instance` got it (assigned, or handed over). The coordinator moves a lane by load at most once a minute by it (1.2.4). |

Indexes: primary key `(interface, lane)`; `lane_leases_instance (instance)`.

## `interface_applied`

Where each interface's lanes end (migration 0023). Before 0.7.4.4.4 the lanes it last ran with (`ordering.partitions`, or 1 without `ordering.key`), checked at start for messages in lanes it no longer had; since, one past its newest lane generation's last lane (`lane_generations`), kept for older binaries: one started on this database sees a lowering and refuses if messages wait above its own lanes. A start that finds a value other than that end knows an older binary ran the interface since, and takes its lanes in (adopted).

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `lanes` | integer | One past its last lane (before 0.7.4.4.4: its lane count). |
| `updated_at` | timestamptz | When it last changed. |

Index: primary key `interface`.

## `lane_generations`

The lanes each interface's messages are stored in (migration 0033). A message's lane is worked out once, at intake: `first_lane + hash(key) % lanes` of the newest generation. A change of `ordering` (the lane count or the key) adds a generation numbered after the last one's lanes; workers read every generation listed, holding a newer lane for a destination while older lanes that may hold the same keys still have messages for it, and older generations are deleted once nothing waits in them (`interface.lanes_settled`), so the steady state is one row per interface. A start that finds none recorded, or finds `interface_applied` not at the newest generation's end, adopts the lanes anything waits in as one `mixed` generation. A handover that fails takes back the generations it added unless messages were stored in them. Read at each start and on a resend (a resent delivery goes to its key's lane in the newest generation).

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `first_lane` | integer | Its lanes are `first_lane` to `first_lane + lanes - 1`; generations never overlap, and a newer one starts where the last ended. |
| `lanes` | integer | How many (`ordering.partitions`, or 1 without `ordering.key`). |
| `key` | text | `ordering.key` (`''` without one); NULL: not known (made from `interface_applied` by the migration; the next start records it without a new generation). |
| `mixed` | boolean | Adopted: its messages' lanes don't follow a key, so every newer lane waits for all of it. |
| `since` | timestamptz | When it was added. |

Index: primary key `(interface, first_lane)`.

## `interface_activity`

What monitoring must remember across a restart or a failover: when each interface last received something, and a `source: link` interface's pause. The times are written every few seconds by one task (only the times that changed; a time never moves back); a pause at once.

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `watched_since` | timestamptz | When an engine first ran the interface: `active_by` deadlines before it don't count. |
| `last_received` | timestamptz | When a message (or a duplicate) last arrived. |
| `updated_at` | timestamptz | Last change. |
| `link_paused_at` | timestamptz | Set while a `source: link` interface's links are paused (`ductus pause <interface> --link`; migration 0039, 0.8.10): its sending engines hold their messages. Written at once. |
| `link_paused_by` | text | The API token that paused them. |
| `link_pause_reason` | text | Why: what the sending engines show on their destination's page. Optional. |
| `link_paused_until` | timestamptz | When the pause ends by itself (none: when someone resumes it). A pause past it counts as none; the row keeps it until the next pause or resume. |

Index: primary key `interface`.

## `destination_activity`

Each destination's last send and failure (written like `interface_activity`), and its pause (written at once).

| column | type | |
|---|---|---|
| `destination_id` | integer | `destinations.id`. |
| `last_sent` | timestamptz | When a message was last delivered (or routed). |
| `last_error` | text | The last failure. Since 0.9.5 the same text as `last_error_plain`; a row not written since may still hold an earlier version's, which can quote a message. |
| `last_error_at` | timestamptz | When. |
| `last_error_plain` | text | The last failure (a retry or a quarantine) in words that can't quote a message: what health summaries and alerts say. The full text is the message's own (`deliveries.last_error`). Migration 0040. |
| `paused_at` | timestamptz | Set while the destination is paused on purpose (`ductus pause`): nothing is sent or retried. |
| `paused_by` | text | The API token that paused it. |
| `pause_reason` | text | Why, once someone says (often added after the pause). |
| `reason_by` | text | The token that gave the reason. |
| `reason_at` | timestamptz | When. |
| `baseline_inflow` | real[] | What's normal, per hour of the week (168 values, Monday 00:00 local first; NULL for hours not watched yet): messages arriving per minute. Learned at the end of each hour the engine watched for 15 minutes or more (migration 0013). |
| `baseline_send_ms` | real[] | The same for a successful send's mean time, in ms. |
| `updated_at` | timestamptz | Last change. |

Index: primary key `destination_id`.

## `key_pauses`

One ordering key paused for one destination (migration 0044, 1.1: `ductus pause --key`): its workers hold that key's messages (status `5`) or quarantine them, and send every other key's. Written at once; read at start, and when taking over.

| column | type | |
|---|---|---|
| `destination_id` | integer | `destinations.id` (deleted with it, and when the destination is removed from interface.yaml). |
| `key` | text | The ordering key's value, as stored on each message (`messages.ordering_key`). |
| `quarantine` | boolean | Quarantine the key's messages instead of holding them. |
| `reason` | text | Why (optional). |
| `paused_by` | text | Who paused it (a user's or an API token's name). |
| `paused_at` | timestamptz | When. |
| `until` | timestamptz | When it ends by itself (within 30 s: the engine's queue check); NULL: when someone resumes it. |

Index: primary key `(destination_id, key)`.

## `paused_deliveries`

The deliveries a key pause holds (migration 0044), so resuming the key finds them without an index on `deliveries`, whose partitions would each have to be read to build one. A row is written when a worker holds the delivery, and deleted when the key is resumed (the delivery goes back to pending) or the destination is removed (it's filtered). A row whose message retention has removed finds nothing to resume.

| column | type | |
|---|---|---|
| `destination_id` | integer | `destinations.id` (deleted with it). |
| `key` | text | The key paused. |
| `message_id` | bigint | `deliveries.message_id`. |
| `received_at` | timestamptz | `deliveries.received_at`. |

Index: primary key `(destination_id, key, message_id)`.

## `docs_snapshot`

The project's documentation as the company wrote it, for SQL reports and BI tools ("which interfaces have no signed BAA": `SELECT name FROM docs_snapshot WHERE kind = 'interface' AND docs->'custom'->>'baa_signed' = 'no'`). One row per interface and per resources.yaml entry. The YAML in Git is the source of truth: every engine start makes the table match the project (changed rows are rewritten, entries the project no longer has are removed), so it is as current as the last start. With several projects on one database, a start removes only its own project's interfaces: one a live engine runs stays, and so does one whose last deployment (`deployments.interface_set`) shared no interface with the project starting (0.9.1: before, a start in the gap of another project's handover removed that project's interfaces and its new engine added them back, a false pair in the history). Since 0.7.3.3 it's saved with the start's deployment, beside the start (in the same transaction, one engine at a time), and each change is a row of `docs_history`.

| column | type | |
|---|---|---|
| `kind` | text | `interface` or `resource`. |
| `name` | text | The interface's name, or the resource as `api empi`, `database patient_db`, `sftp server lab`. |
| `docs` | jsonb | An interface: `{"description", "owner", "custom": {...}, "destinations": {"<name>": {"custom": {...}}}}`; a resource: `{"custom": {...}}`. `custom` uses the company's field names from `docs-schema.yaml`; absent values are absent. |
| `updated_at` | timestamptz | When the row last changed. |

Indexes: primary key `(kind, name)`; `docs_snapshot_docs` (GIN on `docs`).

## `docs_history`

Every change of `docs_snapshot` (migration 0028, 0.7.3.3): a row each time an entry's documentation changed, appeared or left the project, with the deployment that did it. What `ductus history` and the History tab show as "documentation changed: custom.baa_signed: no → yes". The upgrade copied the snapshot as it was then (rows without a deployment), so each entry's history starts there. Kept.

| column | type | |
|---|---|---|
| `id` | bigint | From a sequence: an entry's rows in order. |
| `deployment_id` | integer | `deployments.id` that saved it; null for the copy made at the upgrade, or a start whose deployment couldn't be recorded (set null if that deployment row is deleted). |
| `at` | timestamptz | When it was saved. |
| `kind` | text | `interface` or `resource`, as in `docs_snapshot`. |
| `name` | text | As in `docs_snapshot`. |
| `docs` | jsonb | The documentation from then on, as in `docs_snapshot`; null: the entry left the project. What it was before is the entry's previous row. |

Indexes: primary key `id`; `docs_history_entry (kind, name, id)`.

## `deployments`

One row per engine start and handover (migration 0026, 0.7.3), whether or not anything changed: what it runs, by whom, why, from which git commit. A few hundred bytes each; kept. The guide: [what runs, recorded](operate/deployments.md).

| column | type | |
|---|---|---|
| `id` | integer | From a sequence. |
| `at` | timestamptz | When it was recorded (once the engine held its interfaces). |
| `environment` | text | `DUCTUS_ENV`. |
| `instance` | text | The engine run, as in the audit log's `engine.start` and `engine.handover`. |
| `host` | text | The machine's name. |
| `version` | text | The binary's version. |
| `how` | text | `start` (someone ran it), `service` (systemd or the Windows service started it), `handover`, `deploy` (0.7.5: a deploy applied in place; the engine kept running and only the changed interfaces took their new code; it names every interface the engine runs, the others with the version they already ran), or `reload` (0.7.5.3: the project folder applied in place by `ductus reload` or `systemctl reload`, the same way). |
| `by_name` | text | Who: the account that started it, the person who asked for the handover (`sudo ductus handover`: the person behind `sudo`) or the deploy, or `systemd (systemctl reload)`. |
| `reason` | text | Why (`ductus handover -m`); null when nobody said. |
| `git_commit` | text | The project's git commit (HEAD, in hex); null when the project isn't in a git repository, or the repository has no commit yet. |
| `uncommitted` | text[] | Files the interfaces run that aren't the commit's (changed since, or never committed), as `code_versions.files` names them; null without git, empty when everything is committed. |
| `interfaces` | integer | How many interfaces it runs. |
| `changed` | integer | How many of them run a code version they didn't run before it. |
| `interface_set` | integer | `interface_sets.id`: which interfaces it ran, changed or not (migration 0028); null for deployments recorded before 0.7.3.3 or by an older engine. |
| `release_id` | bytea | Release mode (`ductus run --releases`, migration 0031): the release it ran (`releases.id`; no foreign key, releases are kept). The release last deployed to an environment for a project is what its engines run. Null in folder mode and before 0.7.4.4; `git_commit` and `uncommitted` are then the release's. |
| `project_version` | bytea | Release mode: the release's project version (SHA-256 over the files outside every interface), which a deploy holds against the next one's. Null in folder mode. |
| `rollback` | boolean | The deployment was a rollback (`ductus deploy --rollback`, migration 0032, 0.7.4.4.3): the next rollback's default skips the release it went back from. Null otherwise. |

Indexes: primary key `id`; `deployments_at (at)`; `deployments_interface_set (interface_set, id)`; `deployments_releases (environment, id) WHERE release_id IS NOT NULL`.

## `interface_sets`

Which interfaces a deployment ran (migration 0028, 0.7.3.3), once per distinct set: a start that runs what the last one ran adds nothing. It's how `ductus history --all` shows the starts that ran an interface without changing it (`deployment_changes` names only those that changed it), and keeps engines with different projects on one database apart. Kept.

| column | type | |
|---|---|---|
| `id` | integer | From a sequence. |
| `hash` | bytea | SHA-256 of the names, sorted, each followed by a line feed. Unique. |
| `interfaces` | text[] | The interfaces' names, sorted. |

Indexes: primary key `id`; unique `hash`; `interface_sets_interfaces` (GIN on `interfaces`).

## `deployment_changes`

The interfaces a deployment changed (migration 0026): one row each, none for interfaces that run what they ran before.

| column | type | |
|---|---|---|
| `deployment_id` | integer | `deployments.id` (deleted with it). |
| `interface` | text | The interface's name. |
| `from_version` | integer | `code_versions.id` it ran before; null when it's new on this database. |
| `to_version` | integer | `code_versions.id` it runs from this deployment. |
| `warning` | text | Why this change may undo someone else's (migration 0028, 0.7.3.3; folder mode, two people deploying from their own checkouts): the version it replaced was deployed by someone else and came from a commit not in this deployment's commit's history, or ran files never committed. Null when there's nothing to say. The same text is in the log and in `ductus handover`'s answer. |

Indexes: primary key `(deployment_id, interface)`; `deployment_changes_interface (interface, deployment_id)`.

## `deployment_variables`

The interfaces a deployment reached by changing an environment variable's value (migration 0034, 0.7.5.2.3): one row each. An interface's code version is the hash of its files as written (`port: ${MLLP_PORT}`), the same in every environment, so a new value in `environments/<env>.yaml` doesn't change it; this is how its history (`ductus history`, the History tab) says what moved. Written with the deployment, by a deploy in place or by the handover it asked for (`ductus deploy`); a restart in folder mode compares with nothing and writes none. Kept.

| column | type | |
|---|---|---|
| `deployment_id` | integer | `deployments.id` (deleted with it). |
| `interface` | text | The interface's name. |
| `variables` | jsonb | Each variable that reached it, by name: `[{"name": "MLLP_PORT", "before": "6661", "after": "6666"}]`, values as text as code reads them (`env()`); `before` null: new in the file, `after` null: gone from it. Variables aren't secrets (those are `${secret:NAME}`, never written here). |
| `what` | text[] | What they changed, in words, as the deploy's answer said: `source (MLLP_PORT)`, `destinations.lab (LAB_HOST)`, `code reads EMPI_URL`. |
| `touches` | jsonb | The parts they reach, as history narrows by part (`--source`, `--destination NAME`): `{"everything": false, "source": true, "destinations": [], "unsure": false}`. |

Indexes: primary key `(deployment_id, interface)`; `deployment_variables_interface (interface, deployment_id)`.

## `interface_versions`

What each interface runs now (migration 0026): its last deployment's version, read at every start to tell what changed. One row per interface ever run on this database.

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `version_id` | integer | `code_versions.id`. |
| `deployment_id` | integer | `deployments.id` that version came with. |

Index: primary key `interface`.

## `code_versions`

Each distinct version of an interface's code (migration 0026): a start that changes nothing adds none. The version is a SHA-256 over the interface's name and its files' paths and hashes (its interface.yaml and every project file its code imports, shared ones too; not the SDK), so the same files give the same version on any machine: how it's computed is in [what runs, recorded](operate/deployments.md#the-code-version).

| column | type | |
|---|---|---|
| `id` | integer | From a sequence. |
| `hash` | bytea | The version (32 bytes); shown as its first 12 hex characters. Unique. |
| `interface` | text | The interface's name. |
| `files` | jsonb | `[{"path": "interfaces/adt/interface.yaml", "hash": "<hex>"}, ...]` in path order: paths relative to the project with `/`, each file's SHA-256 (its text in `code_files`). |
| `first_seen` | timestamptz | When a start first ran it. |
| `parts` | jsonb | Which of `files` each part runs (migration 0029, 0.7.4.2): `{"source": [...], "destinations": {"lab": ["interfaces/adt/lab.ts", "lib/codes.ts"], "archive": []}}`: `source` an HTTP `respond` interface's code (empty otherwise), each destination the file its function is in and everything that imports (empty: no code). What history by destination tells a code change by. Null: saved before 0.7.4.2 and not run since (the first engine that runs it again fills it in, once). |

Indexes: primary key `id`; unique `hash`; `code_versions_interface (interface)` (migration 0028: `history` reads every version an interface ran, for the files they named).

## `code_files`

Every file any code version has had, once by its content (migration 0026), so the code that ran can be read (and run again) without git: `SELECT content FROM code_files WHERE hash = decode('<hex>', 'hex')`. A start writes only files not there yet: a project's first start stores it whole (about a megabyte of text for a thousand interfaces), later ones only what changed. Postgres compresses long values itself. Kept.

| column | type | |
|---|---|---|
| `hash` | bytea | SHA-256 of `content`. |
| `content` | text | The text as hashed: without a byte order mark, lines ending in `\n`. |

Index: primary key `hash`.

Since 0.7.4.3.3 the text files of stored releases are kept here too (the same text, the same hash: a release and a start share them).

## `releases`

Each release stored on this database with `POST /releases` (migration 0030, 0.7.4.3.3): made by `ductus release`, its id recomputed from its files when it was stored, or composed by an engine for a deploy of some interfaces (`ductus deploy R --interface A`, migration 0035, 0.7.5.3.2: what ran there with A's files from R). Kept (a release is what a deploy and a rollback choose from); a release's files are kept by folder, each folder's list once (`release_folders`), so a release that changed ten interfaces adds about ten folders and their changed files.

| column | type | |
|---|---|---|
| `id` | bytea | The release id (32 bytes): SHA-256 over its files' hashes and paths ([how](operate/releases.md#the-release-id)). Shown as its first 12 hex characters. |
| `project` | text | The project's folder name. |
| `manifest` | jsonb | Its `release.json` as received: every interface's code version and files, the project version, the tests' result, who made it and why. Hundreds of KB at a thousand interfaces: lists read the columns below instead. |
| `made_at` | timestamptz | When `ductus release` made it (null when the manifest's time doesn't read as one). |
| `made_by` | text | Who made it (the account that ran `ductus release`). |
| `reason` | text | Why (`ductus release -m`); null when nobody said. |
| `git_commit` | text | The commit it was made from (hex); null when made without git. A composed release's: the commit of the release its interfaces came from (`composed_from`), not every file's. |
| `interfaces` | integer | How many interfaces it carries. |
| `files` | integer | How many files it carries. |
| `bytes` | bigint | Their bytes, unpacked. |
| `ancestry` | bytea | The commit's history: 20-byte commit ids, sorted (empty without git). What the "replaces" check of a deploy (0.7.4.4) reads. 20 KB per 1,000 commits. |
| `folders` | bytea[] | Its folders (`release_folders.hash`), in path order. |
| `stored_at` | timestamptz | When it was stored here. |
| `stored_by` | text | Who stored it (a person's or a token's name, as the audit log names them). |
| `branches` | text[] | Every branch it was made on, as its files said (`git.branch`), added at each upload (migration 0032, 0.7.4.4.3): the same files made on a feature branch and again on `main` after a fast-forward merge are one release, made on both. What `DUCTUS_DEPLOY_BRANCHES` reads (any may match). Null: none said (a detached HEAD without `ductus release --branch`, made without git, or stored before 0.7.4.4.3). Labels, unsigned. |
| `composed_from` | bytea | A composed release (migration 0035, 0.7.5.3.2): the release its named interfaces came from. Its deployments count as places of that release for those interfaces (`DUCTUS_DEPLOY_REQUIRES`), and the "replaces" check reads their commit as vouching only for those interfaces. Null: made by `ductus release` (also once the same files arrive made by `ductus release`: that manifest replaces the composition's). |
| `composed_interfaces` | text[] | The interfaces it took from `composed_from`, sorted; null when not composed. |

Indexes: primary key `id`; `releases_stored_at (stored_at)`.

## `release_folders`

A folder's files in a release, once by the list's content (migration 0030): an interface's folder (`interfaces/<name>`, its subfolders included), a folder at the project's top (`lib`, `environments`, `secrets`), or the top's own files (`ductus.yaml`, `resources.yaml`). Kept.

| column | type | |
|---|---|---|
| `hash` | bytea | SHA-256 of the list as stored. |
| `files` | jsonb | `[{"path": "interfaces/adt/interface.yaml", "hash": "<hex>"}, {"path": "...", "hash": "...", "binary": true}]` in path order, paths relative to the project: a text's content is in `code_files`, a file marked `binary` in `release_blobs`. |

Index: primary key `hash`.

## `release_blobs`

Files releases carry that aren't text (a NUL byte, or not UTF-8: an image, a spreadsheet), once by their content, byte for byte (migration 0030). Kept.

| column | type | |
|---|---|---|
| `hash` | bytea | SHA-256 of `content`. |
| `content` | bytea | The file's bytes. |

Index: primary key `hash`.

## `release_checks`

Each check of a stored release against an environment (`POST /releases/{id}/check`, migration 0030): the gate's report, kept with the release.

| column | type | |
|---|---|---|
| `id` | integer | Identity. |
| `release_id` | bytea | `releases.id`. |
| `at` | timestamptz | When it ended. |
| `environment` | text | The environment checked against (the engine's). |
| `instance` | text | The engine run that checked it (as `engines` and the audit log name it). |
| `host` | text | Its server. |
| `by_name` | text | Who asked. |
| `ok` | boolean | It passed: no problem found. |
| `problems` | integer | How many problems. |
| `seconds` | real | How long it took. |
| `report` | jsonb | `ductus release check --json`'s document, without the manifest (the release's own). Since 1.1.4 also `test_results`: each interface whose tests ran, with `passed`, `failed`, `not_run` and each test (`name`, `ok`, `ms`, a failure's `error`, `file`, `line`): what `GET /interfaces/{name}/tests` and an interface's Tests card read. |
| `ductus_version` | text | The Ductus version that ran it (migration 0031): a deploy reuses only a check its own version ran. Null for checks before 0.7.4.4. |

Indexes: primary key `id`; `release_checks_release (release_id, at)`.

## `scheduled_deployments`

Deploys scheduled for a time (`ductus deploy --at`, migration 0045, 1.1.4): the request as asked, who asked, and what came of it. The engine running releases in the environment keeps the next one's time and claims it when due. Kept (a few rows a week: nothing removes them).

| column | type | |
|---|---|---|
| `id` | integer | Identity: what `ductus deploy --cancel` takes. |
| `environment` | text | The environment it deploys to. |
| `project` | text | The project whose engine runs it. |
| `at` | timestamptz | When it deploys. |
| `request` | jsonb | `POST /deployments`'s body, its release chosen when it was scheduled (`release` in hex). |
| `by_name` | text | Who scheduled it: it runs as them. |
| `user_id` | integer | Their account (`users.id`), read again when it runs. |
| `token_id` | integer | The token they used (`api_tokens.id`), when it was one: read again when it runs. |
| `reason` | text | Why. |
| `made_at` | timestamptz | When it was scheduled. |
| `state` | text | `waiting`, `running`, `done`, `failed`, `missed` (no engine ran then; never run late) or `cancelled`. |
| `ended_at` | timestamptz | When it ended. |
| `outcome` | text | What came of it, in a sentence. |
| `deployment` | integer | The deployment it made (`deployments.id`). |
| `ended_by` | text | Who cancelled it. |

Indexes: primary key `id`; `scheduled_deployments_waiting (environment, project, at) WHERE state = 'waiting'`.

## `release_places`

Where a release was deployed on **other** databases, as the file carrying it said when it was stored here (migration 0032, 0.7.4.4.3): what an environment that requires others first (`DUCTUS_DEPLOY_REQUIRES`) reads, beside this database's own `deployments`. Each upload of the file adds the records it carries that aren't here yet (a release stored before keeps its first manifest, so the record can't live only there). **Unsigned**: anyone holding the file can edit its manifest ([why, and what to rely on instead](nuances/releases.md)). Kept.

| column | type | |
|---|---|---|
| `release_id` | bytea | `releases.id`. |
| `environment` | text | The environment it was deployed to. |
| `host` | text | That engine's server. |
| `deployment` | integer | The deployment's id on that database. |
| `at` | timestamptz | When it was deployed there. |
| `by_name` | text | Who deployed it there. |
| `ductus_version` | text | The Ductus version that ran it there. |
| `received_at` | timestamptz | When the file carrying the record was stored here. |
| `received_by` | text | Who stored it. |
| `interfaces` | text[] | Only these interfaces of it went there: a release composed from it took them (migration 0035, 0.7.5.3.2). Null: the whole release. |

Index: primary key `(release_id, environment, host, deployment)`.

## `alert_state`

One row per thing that can alert: each interface (`iface:<interface>`), each destination (`dest:<interface>/<destination>`) and each certificate the engine connects to (`cert:<resource>:<host>:<port>`) or presents (`cert:<name>:<engine's host>:0`), made when an engine with `alerts:` in ductus.yaml first runs it (so it can be silenced before anything fires). Changed by compare-and-set on `rev`: two engines on one database judge the same state and only one records each change.

| column | type | |
|---|---|---|
| `id` | integer | Identity; the API's `/alerts/{id}`. |
| `key` | text | `iface:<interface>`, `dest:<interface>/<destination>` or `cert:<resource>:<host>:<port>` (unique). |
| `interface` | text | The interface; for a certificate, its resource (as in `certificate_status`). |
| `destination` | text | The destination; none for the interface's own alert; `host:port` for a certificate. |
| `state` | text | `ok`, or what is wrong: `error`, `stalled`, `behind` (a destination), `stopped`, `silent`, `missed`, `keyless` (an interface; since migration 0036), `hotspot` (an interface: one lane carries most of its messages; since migration 0051), `fallback` (a destination on its `fallback:`; since migration 0052), `certificate` (expires within `alerts.certificates.warn_before`, or has expired). |
| `severity` | text | `warning` or `critical` (from the first rule naming the state), while open. |
| `since` | timestamptz | Bad since (when it fired). |
| `ok_since` | timestamptz | Fine again since then, not yet for `alerts.settle`: bad again before that reopens the same alert. |
| `last_notified_at` | timestamptz | When people were last told, or will be once quiet hours end; reminders count from it. |
| `notify_count` | integer | Notifications sent since it fired. |
| `summary` | text | The health view's words, as of the last check. |
| `ack_by` | text | Who acknowledged it (no reminders until it escalates or recovers). |
| `ack_at` | timestamptz | When. |
| `silenced_until` | timestamptz | Nothing is sent about it until then. |
| `silenced_by` | text | Who silenced it. |
| `silence_reason` | text | Why. |
| `rev` | bigint | Each change adds one (compare-and-set). |
| `updated_at` | timestamptz | Last change. |
| `stage` | integer | A certificate alert's step: the warn day (30, 14, 7 by default) people were last told about, `0` once expired (migration 0021). None for other alerts. |

Indexes: primary key `id`; unique `key`.

## `alert_events`

What happened to each alert: `fired`, `escalated`, `reminded`, `recovered` (the engine) and `acknowledged`, `silenced`, `unsilenced` (people, also in `audit_log`). Rows older than `alerts.keep` (default a year) are deleted hourly with their notifications.

| column | type | |
|---|---|---|
| `id` | bigint | Identity. |
| `at` | timestamptz | When. |
| `alert_id` | integer | `alert_state.id` (no foreign key). |
| `key` | text | The alert's key. |
| `kind` | text | See above. |
| `state` | text | The state then; for `recovered`, what it recovered from. |
| `severity` | text | The severity then. |
| `since` | timestamptz | When the alert turned bad, for the words of a notification sent later. |
| `summary` | text | The health view's words then. |
| `by_name` | text | Who acknowledged or silenced it. |
| `detail` | jsonb | For a silence: `until` and `reason`. |

Indexes: primary key `id`; `alert_events_alert (alert_id, id)`; `alert_events_at (at)`.

## `alert_deliveries`

The outbox: one row per notification (an event to a channel), stored with the event before anything is sent. Senders claim due rows with `FOR UPDATE SKIP LOCKED` and a two-minute lease, so two engines send each once; a crash between sending and marking it sent sends it again after the lease (at least once).

| column | type | |
|---|---|---|
| `id` | bigint | Identity. |
| `event_id` | bigint | `alert_events.id` (deleted with it). |
| `channel` | text | A channel's name; `<name>/email` and `<name>/webhook` for a channel with both; `email:<address>` for an owner. |
| `status` | text | `pending`, `sent`, `failed` (given up after 10 tries, about six hours), `cancelled` (it recovered before quiet hours ended). |
| `attempts` | integer | Tries so far. |
| `last_error` | text | Why the last try failed. |
| `next_try_at` | timestamptz | Due then (after quiet hours, or a back-off of 30 s doubling to an hour); while claimed, the end of the lease. |
| `sent_at` | timestamptz | When it went out. |

Indexes: primary key `id`; `alert_deliveries_due (next_try_at) WHERE status = 'pending'`; `alert_deliveries_event (event_id)`.

## `certificate_status`

The certificate each TLS server the engine connects to presented at its last check (migration 0021): HTTPS APIs and destinations, the alerts' mail server, webhooks and heartbeat. Written by the engine's scheduled checks (`doctor.schedule`, every 6 hours by default) and by checks someone asks for (`POST /api/v1/doctor`). Read even when this server doesn't trust it (a private CA). A check that couldn't read a certificate sets `error` and `checked_at` and keeps the dates from the check before.

Our own certificates are rows too (migration 0024, `side = 'ours'`): each `certificates:` pair the engine presents, to senders on a TLS listener or as a client certificate. They are read from what the engine loaded (no network), written at its start and again only when a renewal is picked up or a renewed pair can't be used.

| column | type | |
|---|---|---|
| `side` | text | `remote` (a server the engine connects to) or `ours` (a pair it presents; migration 0024). Older engines' rows are `remote`. |
| `resource` | text | `empi` (resources.yaml), `alerts.smtp`, `alerts.<channel>` (a webhook), `alerts.heartbeat`, or `<interface>/<destination>` for a destination with a URL of its own; ours: the `certificates:` entry's name. |
| `host` | text | The server's name as configured; ours: the engine's server (its host name). |
| `port` | integer | Its port; ours: 0 (one pair may be served on several ports). |
| `subject` | text | The server certificate's common name (or organisation). |
| `issuer` | text | Who issued it. |
| `fingerprint` | text | SHA-256 of the server certificate, hex: changes when it's renewed or replaced. |
| `not_before` | timestamptz | Valid from. |
| `not_after` | timestamptz | The server certificate's expiry. |
| `chain_min_not_after` | timestamptz | The earliest expiry in the chain the server presents: what alerts count (an intermediate that ends breaks clients as surely). |
| `chain_min_subject` | text | Whose that is, when it isn't the server certificate's. |
| `trusted` | boolean | Whether this server trusts it (the system's trusted certificates); none for ours (whether senders do isn't known here). |
| `error` | text | Why the last check failed (couldn't connect, not trusted, expired); none when it passed. Ours: why renewed files can't be used (the pair loaded before is still presented). |
| `checked_at` | timestamptz | The last check; ours: when the engine last read the pair (its start, or a renewal). |
| `read_at` | timestamptz | When the certificate in the row was read: the last check, unless that one couldn't read it (then `error` says why and the dates are older). |

Index: primary key `(resource, host, port)`.

## `doctor_runs`

Each connection check the engine ran on its schedule or was asked for, with its whole report (migration 0021). The last 30 are kept.

| column | type | |
|---|---|---|
| `id` | bigint | Identity. |
| `at` | timestamptz | When it ran. |
| `mode` | text | `certificates` (DNS, TCP, TLS handshake: nothing logs in) or `full` (`ductus doctor`'s checks, logins included). |
| `started_by` | text | `schedule`, or who asked (a user or token name). |
| `seconds` | double precision | How long it took. |
| `checks` | integer | Connections checked. |
| `failed` | integer | Of those, failed. |
| `report` | jsonb | The report, as `POST /api/v1/doctor` returns it. |

Index: primary key `id`.

## `licenses`

License files installed with `ductus license install` or the console's License page (migration 0047, 1.2.1): the newest is the one in force, earlier ones stay for the record. Only the file is kept: what it grants is read from it again by the build that runs (the community edition takes none), so nothing here can say more than the file's signature does.

| column | type | |
|---|---|---|
| `seq` | bigint | Identity: the order they were installed in. |
| `id` | text | The license's id, as its file says (`lic_…`). |
| `file` | bytea | The file as installed. |
| `installed_at` | timestamptz | When. |
| `installed_by` | text | Who (a user or token name, or the operating-system user for the CLI). |

Index: primary key `seq`.

## `archive_progress`

Where each interface's archive stands (migration 0053, 1.3.1; [the archive](reference/archive.md)). A row from the first time an interface says `archive: true`; turned off, it stays, `enabled` false, so the archive carries on from the same place if it's turned on again.

| column | type | |
|---|---|---|
| `interface` | text | The interface's name. |
| `enabled` | boolean | `archive: true` in its configuration as last applied. Off: nothing waits for the archive (its partitions drop on time). |
| `after_id` | bigint | The walk's place: every message of the interface with an `id` up to this is archived, or noted in `archive_skipped`. The hot store keeps a partition holding any of its messages after it. |
| `through` | timestamptz | Every message received before this is archived (or noted in `archive_skipped`): what `behind` is measured from. Moved at most hourly while there's nothing to archive. NULL until the walk first reaches the cutoff. |
| `messages` | bigint | Messages in the archive now: archived, less those its windows deleted (since 1.3.3; written before, nothing was deleted). |
| `raw_bytes` | bigint | What they took as received. |
| `stored_bytes` | bigint | What they take in the archive, compressed. |
| `segments` | bigint | Segments in the archive now. |
| `cold_segments` | bigint | Of those, in the cold tier (migration 0059, 1.3.6). |
| `cold_bytes` | bigint | What they take there (counted in `stored_bytes` too: what's in Postgres is `stored_bytes - cold_bytes`). |
| `enabled_at` | timestamptz | When the archive was last turned on. |
| `updated_at` | timestamptz | Last change. |
| `policy` | jsonb | The windows applied (migration 0055, 1.3.3): `{"payloads": 90, "index": null, "rules": [{"type": "ADT^A08", "status": null, "payloads": 14, "index": 2557}]}`, in days, `null` meaning forever; the first rule a message matches decides, else the interface's own. NULL: everything kept forever (`archive: true`, and every archive written before 1.3.3). Turning the archive off leaves it: what's archived keeps being purged by it. |
| `policy_waiting` | jsonb | Windows configured since that would delete sooner than `policy`, waiting for `ductus retention confirm`; NULL when none. Nothing is deleted from the interface's archive while it's set. |
| `cold_policy` | jsonb | `archive.cold` as last applied (`store`, `after`, `lock`; migration 0062, 1.3.9): how a change is noticed and written to the audit log. NULL: none. |
| `policy_changed_at` | timestamptz | When `policy` or `policy_waiting` last changed. |
| `purged_at` | timestamptz | The last daily purge of its archive. NULL (new windows applied or confirmed): the next purge looks at the whole archive once, and runs within the hour. |

Index: primary key `interface`.

## `archive_months`

Each interface's part of each archive month (migration 0055, 1.3.3), counted as the archive writes and as its windows delete, so neither the purge nor `ductus retention` ever counts by scanning the archive. Backfilled from `archive_segments` by the migration. When every interface with a row for a month is past its longest index window there (the month's end plus that window), the month's two tables are dropped whole (`archive_index_202611`, `archive_segments_202611`) and its rows deleted, their counts taken off `archive_progress`.

| column | type | |
|---|---|---|
| `month` | date | The month's first day. |
| `interface` | text | Whose. |
| `messages` | bigint | Its messages of that month in the archive (index rows). |
| `segments` | bigint | Its segments of that month. |
| `raw_bytes` | bigint | What those segments' messages took as received. |
| `stored_bytes` | bigint | What the segments take. |
| `cold_segments` | bigint | Of its segments, those in the cold tier (migration 0059, 1.3.6). |
| `cold_bytes` | bigint | What they take there. |

Index: primary key `(month, interface)`.

## `archive_skipped`

Messages the archive's walk reached while they were still pending (migration 0053): each is archived once it's finished, wherever it is then (its partition or the held area), and its row deleted. As many rows as there are pending messages behind the walk: few, unless a destination is down.

| column | type | |
|---|---|---|
| `interface` | text | The message's interface. |
| `received_at` | timestamptz | The message's `received_at` (with `message_id`, how it's found in `messages`). |
| `message_id` | bigint | The message's `id`. |

Index: primary key `(interface, received_at, message_id)`.

## `archive_segments`

The archive's messages, compressed (migration 0053): one interface's messages of one month, about 1 MB of them as received, in one zstd frame. Partitioned by month of `received_from` (`archive_segments_202612`, made when the archive first writes into it). The format is [the archive's reference](reference/archive.md): with this table and the plain `zstd` tool, a segment can be read without Ductus.

| column | type | |
|---|---|---|
| `id` | bigint | From `archive_segments_id_seq`. |
| `interface` | text | Whose messages. |
| `received_from` | timestamptz | The `received_at` of its first message (the partition key). |
| `received_to` | timestamptz | Of its last. |
| `messages` | integer | How many it holds. |
| `raw_bytes` | integer | Their size uncompressed, with each one's 4-byte length. |
| `format` | smallint | `1`: one zstd frame (with its content checksum) of each message as a `u32` little-endian length then its bytes, in `id` order. `2` (1.3.6): the same bytes, in the cold tier (`cold_store`, `cold_key`); `data` is empty. |
| `data` | bytea | The frame. Stored as it is (`STORAGE EXTERNAL`): Postgres compressing it again would only cost CPU. |
| `written_at` | timestamptz | When the archive wrote it. |
| `cold_store` | text | In the cold tier (format 2, migration 0059, 1.3.6): the store's name in ductus.yaml's `cold_stores`. NULL: in Postgres. |
| `cold_key` | text | The object's key in it: `<interface>/<yyyy-mm>/<id>.dseg`, under the store's `prefix`. The object holds exactly what `data` held. |
| `cold_bytes` | integer | The object's size. |
| `cold_version` | text | The object's version, where its store keeps versions (migration 0061, 1.3.8): read and deleted by it. NULL: the store keeps none, or it moved before 1.3.8. |
| `lock_until` | timestamptz | Its store holds the object until then (`archive.cold.lock`, WORM, migration 0061, 1.3.8), as read back from it. Nothing deletes the row before: the purge passes over it, and the trigger `archive_segments_locked` refuses a DELETE. NULL: not locked. |
| `kinds` | text[] | Each message type and status in it once, as `ADT^A08\|1` (`\|1` alone for a message that isn't HL7: no type): how the purge reads the segment's payload window, the longest of its messages', without its index rows (migration 0055, 1.3.3). Each payload window gets its own segments, so one rarely mixes windows. Empty on a segment written before 1.3.3: kept as long as its interface's longest payload window. |

Indexes: primary key `(id, received_from)`; `archive_segments_by_time` (BRIN on `received_to`, migration 0055: the daily purge finds a day's segments by it); `archive_segments_locked` on `(interface, lock_until)` where it isn't NULL (migration 0061: only locked segments are in it).

## `archive_cold_deletes`

Objects of cold segments the archive's purge deleted (or whose month it dropped), waiting to be deleted from their store (migration 0059, 1.3.6). Written in the purge's own transaction, so an object is never forgotten; the cold tier's task deletes each within ten minutes, and keeps a failure's reason here and tries again an hour later. `ductus retention` says how many wait.

| column | type | |
|---|---|---|
| `cold_store` | text | The store's name in `cold_stores`. |
| `cold_key` | text | The object's key. |
| `cold_version` | text | Its version, where the store keeps versions (migration 0061, 1.3.8): deleted by it, or the store would only hide the object. |
| `queued_at` | timestamptz | When the purge queued it. |
| `attempts` | integer | Deletes tried and failed. |
| `tried_at` | timestamptz | The last failed try. NULL: not tried yet. |
| `last_error` | text | Why it failed (a store that can't be reached, one this engine's ductus.yaml doesn't name). |

Index: primary key `(cold_store, cold_key)`.

## `lifecycle_tallies`

What the engine deleted, moved to the cold tier or locked since the audit log last said so (migration 0062, 1.3.9), a row per interface, kind and cold store. Each batch adds to it in the transaction that does the work; writing the audit row clears it in the same transaction, so an engine killed halfway loses no count. The rows stay, at zero.

| column | type | |
|---|---|---|
| `interface` | text | The interface. |
| `kind` | text | `retention` (messages a shorter retention deleted), `windows` (the archive's daily purge), `move`, `lock`, `objects` (the cold tier's moves, locks and deleted objects). |
| `store` | text | The cold store; empty where there is none. |
| `messages` | bigint | Messages deleted; for `windows`, the archive's index rows. |
| `segments` | bigint | Archive segments. |
| `bytes` | bigint | What the segments took, as stored. |
| `objects` | bigint | Objects deleted from the store. |
| `locked` | bigint | Of the segments moved, those locked. |
| `lock_until` | timestamptz | The last date any of them is locked until. |
| `oldest` | timestamptz | The oldest message's `received_at`. |
| `newest` | timestamptz | The newest one's. |
| `since` | timestamptz | When the first of it was counted. NULL: nothing to say. |
| `logged_at` | timestamptz | When the audit log last said it (moves: at most once a day). |

Index: primary key `(interface, kind, store)`.

## `archive_replays`

A row per message a replay from the archive queued (migration 0060, 1.3.7, the official build's `POST /archive/replay`): the archived message it came from and the new message. The message's page reads it by the copy ("replayed from archived message N"); a replay's dry run counts what was replayed before by the original. Written only by replays; kept as long as the audit log (`audit.keep`, trimmed with it).

| column | type | |
|---|---|---|
| `id` | bigint | Identity. |
| `at` | timestamptz | When it was queued. |
| `interface` | text | The archived message's interface. |
| `message_id` | bigint | Its id (as `archive_index.message_id`). |
| `received_at` | timestamptz | Its `received_at`. |
| `to_interface` | text | The interface the copy went to: the original's, or another one named. |
| `copy_id` | bigint | The new message's `messages.id`. |
| `copy_received_at` | timestamptz | Its `received_at`. |
| `audit_id` | bigint | The request's `audit_log` row (`archive.replay`). |

Indexes: `archive_replays_by_original (interface, message_id, received_at)`, `archive_replays_by_copy (copy_id)`, `archive_replays_by_at (at)` (the trim).

## `archive_index`

A row per archived message: what it's found by, and where its bytes are (migration 0053). Partitioned by month of `received_at` (`archive_index_202612`). About 200 bytes a row with its indexes (measured over 51 million; 164 over 40,000 freshly written): more than half of what a typical ADT message takes compressed (330 bytes), an eighth of a long note (1.7 KB).

| column | type | |
|---|---|---|
| `received_at` | timestamptz | The message's `received_at` (the partition key). |
| `interface` | text | Its interface. |
| `message_id` | bigint | Its `id` in `messages` (gone from there once its partition drops). |
| `ordering_key` | text | As in `messages` (the MRN, for HL7 by default). |
| `control_id` | text | As in `messages` (MSH-10). |
| `status` | smallint | Its status when it was archived (see the statuses above). A message archived while quarantined keeps `3` if it's resolved later. |
| `message_type` | text | MSH-9's message code and trigger event (`ADT^A08` for `ADT^A08^ADT_A01`; at most 40 characters); NULL when it isn't HL7. |
| `segment_id` | bigint | The `archive_segments.id` holding it. NULL (since migration 0055, 1.3.3): archived without its payload, because its payload window is `0` or had already passed when it was archived; `seg_offset` is 0 and `length` the size it was received at. |
| `seg_offset` | integer | Where its bytes start in the uncompressed segment (past its length). |
| `length` | integer | How many bytes. |

Indexes: `archive_index_by_key (ordering_key, received_at)`, `archive_index_by_control_id (control_id)`, `archive_index_by_time` (BRIN on `received_at`, migration 0055: the daily purge deletes a day of rows at a time by it).

## `message_days`

Storage analytics (migration 0058, 1.3.5): what each interface stored, by day (UTC) and MSH-9 type, counted by the engine as it stores and added every 5 seconds by the activity saver (one statement, adding to the day's row: a cluster's members each add their own). Read by `GET /storage` and `GET /retention/upcoming`; days over 400 days old go at the retention run's first round of a day.

| column | type | |
|---|---|---|
| `day` | date | The day (UTC) the messages were stored. |
| `interface` | text | The interface's name. |
| `message_type` | text | MSH-9's code and event (`ADT^A01`); `''` for a message that isn't HL7 v2. |
| `messages` | bigint | Messages stored that day (duplicates not stored aren't counted). |
| `bytes` | bigint | Their size as received. |

Index: primary key `(day, interface, message_type)`.

## `database_maintenance`

Maintenance the engine found its own tables need and hasn't finished (migration 0054, 1.3.2): a row per task, deleted once it's done or no longer needed. The engine checks hourly ([database health](operate/database.md)); a task waiting a day opens the `database` alert.

| column | type | |
|---|---|---|
| `task` | text | `action` and `target` together: `vacuum messages_t7_20261225`. The key. |
| `action` | text | `vacuum` (autovacuum is behind), `analyze` (statistics are stale), `compact` (a `VACUUM FULL` of a partition that's mostly empty space, in the window), `reindex` (an invalid index of ours, in the window) or `drop-leftover` (the copy an interrupted reindex left). |
| `target` | text | The table or index. |
| `why` | text | What was measured, in words. |
| `first_needed` | timestamptz | When it was first found needed. |
| `tries` | integer | Tries that failed. |
| `last_tried` | timestamptz | The last failed try. |
| `last_error` | text | Why it failed. |

## Functions

- `ductus_fence(destination, engine)`: true, or the error SQLSTATE `DU001` when an engine other than `engine` owns the destination's interface in `interface_owners` (migration 0048; since 0049 a member of the owner's cluster passes too). Every delivery status an engine saves passes it, in the same statement: an engine another took over from while it was cut off stops sending. NULL `engine` (tools) and an unowned interface pass.
- `ductus_lane_fence(destination, lane, engine)`: true, or the error SQLSTATE `DU001` when `lane_leases` gives that lane of the destination's interface to another engine (migration 0049). A cluster member's status saves pass it for each row (an engine on its own doesn't call it): a member whose lane moved while it was cut off stops sending it. An unleased lane passes.
- `ductus_tiers()`: the tiers in days, `{7,21,49}`. `ductus_tier_unit(tier)`: the period one partition of a tier covers (`day` for 7, else `week`).
- `ductus_message_type(payload)` (migration 0057): MSH-9's code and event (`ADT^A08`) of an HL7 v2 message's first 512 bytes, NULL for anything else, as the archive's `message_type` column has it; search uses it on the hot store, which doesn't keep the type.
- `ductus_create_tier_partition(table, tier, day)`: the partition of `messages` or `deliveries` holding that tier's rows of that day, created if missing. Since migration 0054 it's made with `ductus_partition_autovacuum()`'s storage parameters (`autovacuum_vacuum_scale_factor = 0.05, autovacuum_analyze_scale_factor = 0.02`), as `ductus_ensure_delivery_partitions` makes a delivery partition: see [database health](operate/database.md).
- `ductus_create_held_partition(table, day)`: the held area's partition of `messages` or `deliveries` for that day's month (and the held table itself), created if missing.
- `ductus_create_archive_partition(table, day)`: the month's partition of `archive_segments` or `archive_index` holding that day, created if missing (migration 0053). The archive makes one, one table per transaction, before writing its first segment of a month.
- `ductus_ensure_tier_partitions(table, tier, days_ahead)`, `ductus_ensure_delivery_partitions(tier)`: one tier's missing partitions; the engine runs them hourly, one table and tier per transaction, with a short lock timeout (see architecture.md, Storage).
