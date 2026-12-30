# Nuances: retention

What could surprise you here, why it is so, and what to do. Each entry has a level, 1 (day one) to 5 (expert): the [index](index.md) lists them all by level.

## Retention is 1, 3 or 7 weeks, not any number of days (level 1)
- **What:** `retention:` in interface.yaml is `1w`, `3w` or `7w` (or the same in days: `7d`, `21d`, `49d`; default: `retention` in ductus.yaml, else 7w). Anything else is refused by `ductus validate`.
- **Why:** performance. Each window is a tier of partitions, and old messages go by dropping whole partitions, which costs nothing however many messages there are. Deleting rows one by one (the usual pruner) slows the busiest tables and needs vacuuming after. Each tier adds partitions that some queries have to plan for, so there are few, short tiers, keeping the count around 24.
- **What to do:** pick the window that covers how far back you need to look into problems. Older history: the source system, or an archive on cheaper disk (an export is planned). The engine isn't a data warehouse.

## Messages are kept at least their window, and gone within a period after (level 2)
- **What:** a partition covers a day (1w) or a week (3w, 7w), and it's dropped once all of it is older than the window. So a 1w message lives 7 to 8 days, a 7w one 49 to 56. Partitions are checked hourly.
- **What to do:** treat the window as "at least". If something must be gone sooner, use a shorter tier.

## Pending messages are never purged; past the window they're held (level 2)
- **What:** when a partition expires, the messages in it that someone still needs (pending for a destination, and quarantined ones) move to the **held area** with all their deliveries, and the partition drops as usual. Held messages stay in their destination's queue, in order, and in the message browser; they're delivered or resolved like any other. A month of the held area is dropped whole once it's over and nothing in it is pending or quarantined (its finished messages go with it). `ductus retention` shows the held area by month and interface, and `/metrics` has `ductus_held_messages` and `ductus_held_bytes` (both counted at the hourly retention run). A shorter retention never deletes pending or quarantined messages either.
- **Why:** a destination that was down for a month must not lose its backlog, and quarantined messages wait for a person. Before the held area, one waiting message kept its whole week for every interface in the tier.
- **What to do:** watch `ductus_held_messages` (alert on quarantined ones growing: each is a question nobody has answered). Moving a backlog writes each message once more, once, in the background: about 5,000 messages a second with two destinations each (300,000 in 58 s on a dev machine, busy half the time), so a day of a 1M-message feed held for one receiver takes 3 to 4 minutes to move, and 90M about 5 hours. Nothing to do unless the database is already at its limit at the top of the hour.

## Quarantined messages are kept until resolved, unless you say `purge` (level 2)
- **What:** `quarantined: keep` (the default) holds quarantined messages past the retention window until someone resolves them. `quarantined: purge` (in interface.yaml, or ductus.yaml for every interface) lets them go with their partition, like the finished ones. There's no second time limit.
- **Why:** in most engines unresolved quarantines pile up for years; keeping them is the safe default, and purging is a decision someone makes on purpose for a feed where a missed message is resent anyway.
- **What to do:** keep the default unless the feed's quarantines are routinely ignored and resent by the sender; then `purge`, and say why in `about:`.

## Shortening retention deletes messages, so it needs a confirmation (level 2)
- **What:** deploying a shorter `retention:` doesn't apply it. The engine logs a warning and keeps the old one, and `ductus retention` shows how many messages the new value would delete. `ductus retention confirm <interface>` (an operator token) applies it: its finished messages past the new window are deleted in the background, the others move into the new tier. Lengthening needs no confirmation and keeps everything not yet dropped.
- **Why:** a typo (7d for 70d, say) shouldn't delete a quarter of the history.
- **What to do:** confirm after deploying, on each engine (it's per database).

## One retention change at a time per interface (level 3)
- **What:** a change moves (or deletes) the interface's older messages in batches, at most half the time busy (the demo's 8,000 messages took 1 to 1.5 s on a dev machine: a day of a 1M-message feed would take a few minutes). A different value deployed meanwhile waits until it's done; values in between are skipped. A change also waits for the interface's pending messages to be delivered before it finishes (they move once delivered).
- **What to do:** watch progress with `ductus retention` (messages left). Don't flip retention back and forth.

## Shortening frees disk when partitions go, not at once (level 4)
- **What:** deleted messages leave space that Postgres reuses only within the same partition, and old partitions get no new messages. The disk space comes back when their partitions are dropped, at most the old window later.
- **What to do:** nothing, usually: with `database: { maintenance: auto }` (1.3.2) the engine compacts a partition whose period is over and that's half or more empty space (at least 64 MB) in `database.window`, unless it expires within two days (DOC017, [database health](../operate/database.md)); with `report`, it says which and the statement to run off-hours (`VACUUM FULL`, which holds the partition while it runs).

## The archive keeps what its windows say, forever by default (level 1)
- **What:** an interface with `archive: true` (1.3.1) keeps every message in the archive, compressed, past its `retention`, for as long as `ductus.yaml`'s `archive` windows say, and with none, forever. Windows of its own (`archive: { payloads: 90d, index: 7y }`, 1.3.3) say how long its payloads and its index rows are kept, by message type and status. Each archived message takes its compressed size plus about 164 bytes for its index row (measured): about 500 bytes for a typical ADT message (330 compressed), 400 for a lab result, 1.9 KB for a long clinical note; past its payload window, only the index row.
- **Why:** an archive that deleted on a default nobody chose would lose what someone may be obliged to keep; the windows have to be said on purpose.
- **What to do:** before turning it on, multiply by the windows: 1M ADT messages a day kept a year is about 180 GB; kept 90 days with the index for 7 years, about 45 GB plus 60 GB a year of index rows. Watch `ductus_archive_bytes{as="stored"}` and the database's disk. Archive the feeds someone has to look back on for years (results, orders, billing), not ADT the source systems keep anyway, or keep ADT's payloads for weeks with a rule.

## Window lengths round up: a month is 31 days, a year 365.25 (level 2)
- **What:** archive windows are kept in whole days: `Nd` and `Nw` as written, `Nmo` as 31 days each (`6mo` is 186 days), `Ny` as 365.25 days each, rounded up (`1y` is 366 days, `7y` 2,557). `ductus retention` and the audit log write them back in the largest unit that's exact (`186d` shows as `6mo`, `2557d` as `7y`), else in days.
- **Why:** a window is a promise to keep at least that long; calendar months and leap years vary, so each is counted at its longest.
- **What to do:** nothing; for an exact number of days, write days (`2555d`).

## Shorter archive windows need a confirmation (level 2)
- **What:** windows that would delete any archived message sooner than the applied ones (a shorter payload or index window, a rule that shortens a kind, a rule removed from in front of a longer one) aren't applied when deployed: the engine log and `ductus retention` say they wait, the console's Retention page shows Confirm, and nothing is deleted from that interface's archive until someone runs `ductus retention confirm <interface>`. Longer windows apply at once, and so does anything on an archive that holds nothing yet. Each is audited as `retention.change` with `detail.archive`.
- **Why:** deleting archived messages can't be undone; a typo in a window shouldn't do it.
- **What to do:** confirm on purpose, after checking the windows with `ductus retention`. Deploying the old windows again withdraws the waiting ones.

## Archived messages go within a day of their window, a month whole later (level 3)
- **What:** the purge runs once a day per interface (within the hour after a confirmation), so a message stays up to a day past its window. A payload goes with its segment, when the segment's newest message is past the longest payload window among the segment's messages: each payload window gets its own segments, so that's its own window plus at most the hour a segment fills; a segment written before 1.3.3 is kept as long as its interface's longest payload window. An index row goes on its own day. A whole month's tables are dropped, freeing their disk at once, when every interface in that month is past its longest index window there; until then deleted rows leave space Postgres reuses for new ones in that month only, and a month mostly emptied is compacted by [database maintenance](../operate/database.md) (DOC017) in `database.window`.
- **Why:** deleting a day at a time, with pauses as long as each statement took, keeps the purge from competing with the engine's work; dropping a month is how the disk comes back without a rewrite.
- **What to do:** count a window as "at least, plus a day". For disk to come back sooner, use `maintenance: auto`.

## A message already past its window isn't archived (level 3)
- **What:** the archive writes each message to its windows: one already past its index window when the archive reaches it (the archive turned on for an interface with weeks of history, or behind for longer than a window) isn't archived at all, and one past its payload window is archived as an index row only. Its partition still drops on time.
- **Why:** writing what the next purge deletes would be work for nothing, and a segment with a long-gone message would keep a newer one's neighbours past their windows.
- **What to do:** nothing; to keep the history, give the windows first and turn the archive on after, or make them longer for a while.

## Turning the archive off keeps its windows (level 3)
- **What:** `archive: false` (or removing the interface) stops archiving new messages; what's archived stays, and the windows last applied keep being purged by, by any engine on the database. With none (`archive: true` before), it's kept forever.
- **What to do:** to delete an interface's archive sooner, deploy shorter windows (and confirm them) before turning it off.

## Expired partitions wait for the archive (level 2)
- **What:** a message is archived once it's at least 5 minutes old and isn't pending; until then it stays in the hot store even past its retention. An expired partition with a message the archive doesn't have yet is kept (the log says `expired partition kept`, and `ductus retention` says `not archived yet for <interface>`); it drops at the next hourly run after the archive has it. A pending message goes to the held area as usual and is archived once it's delivered, wherever it is then. Shortening retention deletes only messages already archived.
- **Why:** the archive is the copy that outlives the hot store; dropping a partition first would lose messages for good.
- **What to do:** nothing while it keeps up. `ductus_archive_behind_seconds` growing past an hour means it doesn't (no engine runs it, or writing fails: the engine log says why); the hot store grows with it, a day of messages a day.

## Turning the archive on archives the history too (level 2)
- **What:** `archive: true` on an interface with messages already in the hot store archives them all, oldest first, in the background, busy at most half the time, then keeps up with new ones. Turned off, nothing waits for it (expired partitions drop on time); turned on again, it carries on from where it stopped, with everything still in the hot store from meanwhile.
- **What to do:** turn it on when the database has room to spare for a while: archiving weeks of a busy feed reads all of it once.

## An archived message keeps the status it had then (level 3)
- **What:** the archive's index records each message's status when it was archived. Finished messages don't change, so it's their final status, except a quarantined message resolved later (resent or dismissed, which happen after it was archived): the archive still says quarantined. What was received is the same either way; the resend itself is a new message, archived with its own status.
- **Why:** an archived row is written once and never updated: no writes to the archive for every resolution, and nothing for an audit to wonder about.
- **What to do:** for what happened to a message after it was archived, read the audit log (`ductus audit`), kept six years by default. A rule by `status` (1.3.3) matches the status it was archived with: a message archived as quarantined keeps the quarantined rule's windows after it's resolved.

## An interface removed with the archive on is still archived (level 3)
- **What:** the archive runs in one task per engine for every interface the database archives, its own and any other engine's. An interface removed from the project with `archive: true` keeps being archived until what's left of it in the hot store is, and its archive stays.
- **Why:** its expired partitions can only go once it's archived; an archive that stopped with the interface would hold them forever.
- **What to do:** nothing; to stop archiving an interface, deploy it with `archive: false` (or no `archive`) first.

## Storage counts start at the upgrade to 1.3.5 and are about (level 2)
- **What:** `ductus storage`, the Storage page and the Retention page's Upcoming card read counts the engine keeps as it stores each message (by day in UTC, interface and MSH-9 type, in `message_days`), not the messages. So they start when 1.3.5 first stores a message, and nothing before it is counted. They're saved every 5 seconds: an engine that crashes loses up to 5 seconds of counts (the messages themselves are safe). Copies an operator makes (resend, replay into another interface) aren't counted; duplicates that weren't stored aren't either. Days are kept 400 days. Averages start at each interface's first counted day. What a message takes on disk (the hot store's size over what it holds as received) is given only once every interface's whole retention has been counted (`ratio_from`; up to 7 weeks after the upgrade): until then the hot store also holds messages stored before, and the forecast is as received, which is less than it will take.
- **Why:** reading counts is a few hundred rows a day, at any volume; counting the messages would be a scan of the hot store every time someone opens the page.
- **What to do:** read the averages once a week has been counted ("counted since" says when); for an exact count of a past day, search the messages ([Searching](../operate/messages.md#searching)).

## The archive's preview counts every message as sent, and sees 400 days back (level 3)
- **What:** the Upcoming card and `ductus retention` say what each archive purges by the day it goes, from the counts of what arrived and each interface's windows. The counts know a message's type but not its final status, so a window rule by status (`status: filtered`) is previewed as if every message were sent, and the preview says so. Counts go after 400 days, so an index window longer than that (`index: 7y`) previews nothing for its index rows. Messages the archive skipped are in the counts too.
- **What to do:** treat it as the order of magnitude: what actually went is in the engine's log (`archive: what passed its windows deleted`, with the index rows and segments), and `ductus retention`'s archive line shows the archive's size after.

## Segments move to the cold tier only while every engine on the database is 1.3.6 or later (level 3)
- **What:** with `archive: { cold: … }` (the official build), segments move only while no running engine older than 1.3.6 uses the database. While one runs (a handover from an older version, a forgotten test engine) they stay in Postgres, and the log says which engine (`segments stay in Postgres while an engine older than 1.3.6 runs on this database (host (version))`) once, until it stops. An engine started after segments moved that's older than 1.3.6 (a rollback) can't read them ("archive segment format 2 is newer than this engine reads"), and its daily purge deletes a cold segment's row without its object.
- **Why:** an older engine's purge doesn't know objects exist; a moved segment it purged would leave its object in the store for good.
- **What to do:** finish upgrades before turning `cold` on. After a rollback below 1.3.6, objects of segments it purged are left in the store under `<interface>/<yyyy-mm>/`: compare them with `archive_segments.cold_key` once you're back on 1.3.6, or list the store and delete keys no row names.

## A lock can't be undone, by anyone (level 2)
- **What:** `archive: { cold: { lock: 7y } }` (1.3.8, the official build) locks each segment's object in its store until its newest message is 7 years old. Until then nobody can delete or change it or shorten its date: not Ductus, not the bucket's administrator. A typing mistake (`70y` for `7y`) is kept, and paid for, for as long as it says. Removing or shortening `lock` changes only what moves from then on.
- **Why:** a lock an administrator can lift isn't what a regulation means by write once, read many. S3's governance mode and Azure's unlocked policies can be lifted, so Ductus doesn't use them, nor count them as locks.
- **What to do:** try it with a bucket of its own and `lock: 2d`. Use it for the interfaces that need it, in their interface.yaml, not for all of them in ductus.yaml. [Locked archives](../operate/retention.md#locked-archives-worm).

## Segments are locked only while every engine on the database is 1.3.8 or later (level 3)
- **What:** an interface with `archive.cold.lock` moves nothing while an engine older than 1.3.8 runs on the database; the log names it. After a rollback below 1.3.8 with segments locked already, the older engine's daily purge fails if a window would delete one ("archive segment … is locked until …"), and that interface's archive isn't purged until you're back. An older engine can still drop a whole archive month, locked segments' rows included: their objects stay in the store until their dates, with no row naming them.
- **Why:** older engines don't know about locks. The database refuses the delete of a locked row itself, but not the drop of its month's table.
- **What to do:** finish upgrades before turning `lock` on, and don't shorten an archive's windows while rolled back.

## A lock covers the messages, not their index (level 4)
- **What:** the locked object holds the messages as received, a segment each (up to about a megabyte compressed). When each arrived, its MRN, control id, type, status and place in the segment are index rows in Postgres, which its owner can change or delete. Messages younger than `cold.after` aren't locked yet either.
- **Why:** a Postgres table can always be changed by its owner, so calling it immutable would promise what nothing enforces.
- **What to do:** keep `after` short (a few days) where messages must be locked early. If the index were lost, the messages can still be read from the objects: the [format](../reference/archive.md) is public.

## Deleting a cold object by hand may only hide it (level 3)
- **What:** in a bucket or container that keeps versions (every one that can lock does), deleting an object with the store's own tools adds a marker and keeps its bytes. Ductus records each object's version (since 1.3.8) and reads and deletes by it, so a message whose object was deleted that way still reads, and a purge frees the bytes. Segments moved by 1.3.6 or 1.3.7 have no version recorded, so in such a bucket a purge only hides theirs.
- **Why:** versions exist so that a delete can be undone.
- **What to do:** in a bucket with versions used before 1.3.8, add a lifecycle rule that deletes noncurrent versions (S3: `NoncurrentVersionExpiration`). It never deletes a locked one.

## Every engine on the database needs the same `cold_stores` (level 3)
- **What:** a cold segment's row names its store by the name in `cold_stores`, and each engine reads it through the store its own ductus.yaml gives that name. An engine whose ductus.yaml names no such store can't read it ("no store `offsite` in this engine's ductus.yaml"), and a purge's object deletes it can't do wait in `ductus retention` ("objects of purged segments waiting to be deleted") until an engine that has the store deletes them. Renaming a store orphans every segment moved under the old name.
- **Why:** the credentials stay with each engine's configuration and secrets, never in the database.
- **What to do:** keep `cold_stores` in the one ductus.yaml every engine deploys (it's the project's); to move to another bucket, copy the objects and add the new store under the same name. Never rename a store that has segments.

## Moving to the cold tier frees Postgres's disk at the next compaction (level 4)
- **What:** a moved segment's bytes leave its row at once, but Postgres keeps the space they took in that month's table (`archive_segments_YYYYMM`) for new rows, and none come to a past month. With `database: { maintenance: auto }` (the default) the engine compacts the month in `database.window` once half of it, and at least 64 MB, is free (DOC017), as it does after a shorter window deletes; with `report`, the Database page lists it to run by hand.
- **Why:** returning disk to the operating system takes a rewrite of the table, which holds it while it runs: only in the window.
- **What to do:** nothing with `auto`. Expect the database to shrink a night or so after a month's segments move, not as they move; `ductus retention` shows how much of each archive is in the cold tier (`cold tier: 40 of 42 segments, 9.1 MB`).

## A cold segment is read from its store each time (level 3)
- **What:** a search into cold segments (by content, or a type with no key) fetches each segment's object, and reading a cold message fetches its segment's: a few milliseconds each on a LAN (measured: S3-compatible 1.7 ms, Azure's emulator 2.2 ms, a folder 0.1–3 ms for a 200 KB segment), tens of milliseconds over the internet. Nothing is cached. A store that can't be reached fails the read with its name and why ("reading archive segment … from cold store `offsite`"); lookups by MRN or control id still answer from the index, which stays in Postgres.
- **Why:** caching segments would keep the bytes the cold tier exists to move out of the database or the server's disk.
- **What to do:** pick `after` past the age people usually search; keep content searches into the cold tier to the dates you need.

## A dropped partition's message count is an estimate (level 3)
- **What:** when retention drops a partition of the hot store, the audit log's `retention.purge` row says how many messages it held as `detail.messages_estimate`: Postgres's own estimate (what the last autovacuum or ANALYZE counted): close, not exact, and missing for a small partition neither ever looked at. Everything else in the log's deletions is counted: the archive's rows and segments, objects, and the messages a shortened retention deletes.
- **Why:** an exact count reads the whole partition, tens of gigabytes on a busy database, right before throwing it away; dropping it reads nothing.
- **What to do:** for exact numbers per interface and day, use `ductus storage` (`message_days`, kept past the messages), or archive the interface: the archive counts every message.
