# Audit actions

The audit log records who did what, to what, from where, and how it ended: on the Audit page of the web UI (with the `audit` permission), through `GET /api/v1/audit`, and with `ductus audit export` on the server. Each row has one of these actions. Rows are kept `audit.keep` (six years unless ductus.yaml says otherwise).

| Action | What happened |
|---|---|
| `session.sign_in` | Someone signed in to the web UI, with a password or a token. |
| `session.failed` | A sign-in was refused: a wrong password, a locked or disabled account, or a name nobody has (recorded as `anonymous`: what was typed isn't kept, it may be a password). |
| `session.sign_out` | Someone signed out, ended one of their other sessions, or all of them (`sessions`: how many, when not the one signing out). |
| `password.change` | Someone changed their own password. |
| `password.reset` | An admin set another person's password (they must change it at their next sign-in). |
| `second_factor.enrol` | Someone set up a second factor for their account (an authenticator app's codes, and ten recovery codes). |
| `second_factor.remove` | Someone removed their own second factor (allowed while `auth.second_factor` is `optional`). |
| `second_factor.recovery_codes` | Someone made new recovery codes: the ones they had stop working. |
| `license.install` | Someone installed a license file (`ductus license install`, the console's License page): its id is the subject, what it grants the detail. |
| `user.reset_second_factor` | An admin (on the Users page, or `ductus user reset-second-factor` on the server) removed someone's second factor: their next sign-in asks for the password only. |
| `user.create` | An account was made: by an admin, at the command line, at a directory person's first sign-in, or by the engine for a directory person who owns something (`"reason": "owner"`). |
| `user.update` | An admin changed an account's role, permissions, name or email. |
| `user.disable` | An admin disabled or enabled an account (a disabled account's sessions and tokens stop at once). |
| `user.unlock` | An admin unlocked an account locked by wrong passwords. |
| `user.sign_out` | An admin signed a person out everywhere: all their sessions ended (`sessions`: how many; their tokens are untouched). |
| `user.directory_change` | The directory changed an account: its role, permissions, name or email, a rename, a sign-in name moved aside for someone new, or let it back in. |
| `user.directory_refused` | The directory said no to an account (removed from the groups, disabled or deleted): its sessions and tokens stopped. |
| `token.create` | An API token was made (by an admin, at the command line, or by a person for themselves). |
| `token.revoke` | An API token was revoked. |
| `message.payload.read` | Someone read a message's payload (what it contains), written before it was shown; one row per person and message per `audit.payload_read_window`. |
| `message.search` | Someone searched messages by key or control id (1.3.4), across the hot store and the archive, written before the results were shown: the terms in `detail` (`key`, `control_id`, `interface`, `status`, `from`, `to`). |
| `message.resend` | Someone resent a message's quarantined deliveries. |
| `message.try` | Someone tried a message through an interface's code from the console or the API (`POST /interfaces/{name}/try`), sending nothing: `detail.source` `pasted` or `stored` (then `message_id` is the stored message, whose payload was read), `detail.destination` when only one destination's code ran. |
| `message.replay` | Someone sent a message again to a destination that had already had it (sent or filtered). |
| `message.edit` | Someone corrected a message and sent the corrected copy in its place. |
| `archive.replay` | Someone queued archived messages again as new messages (the official build, 1.3.7): what was asked, where they went and how many. |
| `message.dismiss` | Someone closed a quarantined delivery without sending it, with a reason. |
| `destination.pause` | Someone paused a destination (with a reason, or added one later), or the engine did for its `hold_after`. |
| `destination.resume` | Someone resumed a paused destination. |
| `destination.pause_key` | Someone paused one ordering key for a destination: its messages held (or quarantined), the rest sent (`detail.key`, `detail.reason`, `detail.until`, `detail.quarantine`). |
| `destination.resume_key` | Someone resumed a paused key, or the engine did at its `until` (`detail.key`): what it held is sent first, in order. |
| `destination.resend` | Someone sent a period's messages again to one destination (`ductus resend`): `detail.which` (`quarantined`, `missing` or `all`), `detail.since`, `detail.until`, `detail.key` (one ordering key, or none), `detail.messages` (chosen), `detail.done` (sent again, by what each delivery was: `none` had no delivery), `detail.stopped` (why it stopped early, if it did). |
| `interface.link_pause` | Someone paused a `source: link` interface's links: its sending engines hold their messages (with a reason and an end, or added later). |
| `interface.link_resume` | Someone resumed a `source: link` interface's links: its sending engines send again. |
| `interface.console` | Someone gave an interface a `console` level of its own for a while (`ductus console`): at `debug`, its code's lines and errors go to the engine's log in full, patient data included. |
| `interface.console_end` | Someone ended an interface's own `console` level before its time. |
| `engine.drain` | Someone started a drain: the engine stopped taking messages to deliver what it has. |
| `engine.resume` | Someone ended a drain: the engine takes messages again. |
| `lookups.clear` | Someone emptied the shared lookup cache: every answer is asked for again (`answers`: how many it held). |
| `retention.change` | The engine started applying a new retention to an interface's stored messages, or new windows to its archive (`detail.archive`: `from`, `to`, and `waiting` when they wait for a confirmation). Also (1.3.9) a setting that decides what is kept changed: `detail.archiving` (the archive turned on or off), `detail.cold` (`archive.cold`: the store, `after` and `lock`; null: none) or `detail.quarantined` (`keep` or `purge`), each with `from` and `to`. |
| `retention.purge` | The engine deleted messages past what they're kept for (1.3.9). A partition or an archive month dropped whole (`subject`: its table) names every interface with messages in it (`detail.interfaces`, which filtering by interface finds), its period (`detail.from`, `detail.to`), the interfaces of them that archive (`detail.archived`) and how many messages (`detail.messages_estimate`, Postgres's own estimate; a month's `detail.index_rows` is exact). An interface's archive purge or shortened retention says what was deleted from it, with the oldest and newest message. `detail.why`: which rule. |
| `archive.move` | The engine moved archived segments to the cold tier (`subject`: the store; the official build, 1.3.9): `detail.segments`, `detail.bytes`, how many are locked and until when (`detail.locked`, `detail.locked_until`). At most one row a day per interface and store, for everything since `detail.since`. |
| `archive.lock` | The engine locked segments that had moved before their interface asked for a lock (`archive.cold.lock`; `subject`: the store): `detail.segments`, and the last date, `detail.locked_until`. |
| `archive.object_delete` | The engine deleted purged segments' objects from their cold store (`subject`): `detail.objects`. What the purge deleted is in its own `retention.purge` row. |
| `retention.confirm` | Someone confirmed a shorter retention or shorter archive windows, which delete messages past the new window. |
| `database.maintenance` | The engine maintained its own tables (`database: { maintenance: auto }`): a vacuum, an analyze, a compaction or a reindex, with the table, how long it took and its size before and after, or why it failed. |
| `doctor.run` | Someone ran the connection checks from the web UI or the API. |
| `audit.export` | Someone exported the audit log. |
| `engine.export` | Someone exported the engine's database without its messages (`ductus export`), for a new database: the file's name, whether it's sealed, and how many messages it left unsent. |
| `engine.import` | A `ductus export` file was imported into this database (`ductus import`), with where it came from: written first in the new database. |
| `alert.ack` | Someone acknowledged an alert: they're on it, and reminders stop. |
| `alert.silence` | Someone silenced an alert (or a destination before planned work), with a reason and an end. |
| `alert.unsilence` | Someone ended an alert's silence early. |
| `alert.test` | Someone sent a test notification to a channel. |
| `engine.start` | The engine started, with its version and how the previous run on this host ended (a start without a stop before it is a crash). |
| `engine.stop` | The engine stopped cleanly (or handed over to a new engine). |
| `engine.handover` | A new engine took over from the running one (`ductus handover`, an upgrade, a deploy or reload that needed it), with both versions and how long sending paused. |
| `engine.reload` | The engine applied its project folder as it is now (`ductus reload`, `systemctl reload`): in place, nothing to apply, or refused, with who asked, the interfaces it changed and the deployment it recorded. |
| `engine.refused` | A start was refused: another live engine runs some of its interfaces, or (a cluster's member, 1.2.3) its `ordering` differs from the running members' (before 0.7.4.4.4 also: its lanes would strand waiting messages, or a handover would lower lanes). |
| `interface.stopped` | An interface's code was stopped (it ran away or ran out of memory): its messages wait. |
| `interface.partitions_raised` | Before 0.7.4.4.4: an interface started with more lanes while messages waited, so a key's new messages could pass its older ones until those were sent. |
| `interface.lanes_changed` | An interface's `ordering` changed (its lane count or key): new messages go to new lanes, the waiting ones (`detail.waiting`) are sent first and a key's new messages wait behind them. `detail.adopted`: an older version ran it since. |
| `interface.lanes_settled` | Nothing waits in an interface's old lanes any more: they were deleted, and how long that took since the engine started (`detail.seconds`). |
| `release.store` | Someone stored a release on this database (`POST /releases`), with its project, commit and why it was made. |
| `release.check` | Someone checked a stored release against this engine's environment (`POST /releases/{id}/check`): its code was validated and tested with that environment's settings and secrets. |
| `release.deploy` | Someone deployed a release to this engine (`POST /deployments`, `ductus deploy`), or tried: `detail.ok`, `detail.outcome` (why it was refused, or the handover's result), the reason, the check it ran or reused. |
| `release.force` | Someone deployed a release over someone else's work the "replaces" check named (`force`): `detail.replaces` names each interface and whose work it undid, `detail.reason` why. |
| `release.rollback` | Someone rolled this engine back to a release it ran before (`ductus deploy --rollback`), or tried: `detail.ok`, `detail.outcome`, `detail.reason`, `detail.from` (the release it left), `detail.undoes` (each interface whose newer work it undid, and whose). |
| `release.schedule` | Someone scheduled a deploy for a time (`ductus deploy --at`, `POST /deployments` with `at`): `detail.at`, `detail.release`, `detail.rollback`, `detail.interfaces`, `detail.reason`, `detail.check` (the gate run then). At the time, the deploy itself is recorded as `release.deploy` (or `release.rollback`) by them, via `schedule`. |
| `release.unschedule` | Someone cancelled a scheduled deploy that still waited (`ductus deploy --cancel`, `DELETE /deployments/scheduled/{id}`): `detail.scheduled` is its id. |
| `release.schedule_missed` | The engine found a scheduled deploy more than 15 minutes past its time (no engine ran in the environment then) and didn't deploy it: `detail.at`, `detail.by` (who scheduled it), `detail.outcome`. |
| `release.download` | Someone downloaded a stored release's file (`GET /releases/{id}/file`, `ductus deploy --from`): its code and every environment's encrypted secrets. |
| `release.pull` | Someone brought a release here from the engine this one pulls from (`DUCTUS_PROMOTE_FROM`, the Releases page's Bring here): stored new, with `detail.from` (that engine) and `detail.environment` (its environment), besides what `release.store` says. |
