# Moving an engine

An engine is its project folder (from Git), its environment (`ductus.env`: the database URL and
`DUCTUS_SECRET_KEY`) and its database. How it moves depends on whether its database moves too.

| You're moving | Do | Messages |
|---|---|---|
| The engine to a new server, same database | Install on the new server, point it at the same database, `ductus drain --wait --stop` the old one, start the new one | Stay where they are; the new engine sends what waits |
| The database whole (a new Postgres server, a major upgrade) | The DBA's dump and restore, or `pg_upgrade` ([Postgres](../install/postgres.md#backups-are-the-dbas)); the engine needs nothing | Move with it |
| To a **new database, without the messages** | `ductus export` on the old, `ductus import` on the new (this page) | Stay in the old database |

**What:** `ductus export` writes everything in the engine's database except the messages to one
file, sealed with the engine's key; `ductus import` writes it into a new, empty database. People,
their passwords, second factors and settings; API tokens (they go on working); pauses of
destinations, keys and links; file pickup's progress and schedules' anchors; dedupe keys; alerts
with their acknowledgements and silences; the deploy history, releases and scheduled deploys; and
the audit log. Then the engine starts on the new database as if it had always run there.

**Why:** a new database that can't take the old one's dump (another cloud, a managed service, a
database split out of one several engines shared), or one that shouldn't carry weeks of messages,
still needs everything people did and decided: without it everyone's accounts and tokens are
made again by hand, a paused destination starts sending, file pickup reads its folders again from
the start, and the audit trail stops at the move.

**When not:** when the database stays, nothing needs exporting (the first row above). When the
messages must come along (a quarantine nobody has looked at, a feed whose senders can't resend),
move the database whole. And it isn't a backup: backups are the DBA's, of the whole database.

**Default:** nothing runs by itself; both are commands at the server's prompt, with the database
URL (`DUCTUS_DATABASE_URL`, or `--database-url`) and the engine's `DUCTUS_SECRET_KEY` in the
environment.

## Moving, start to finish

1. **Let the old engine finish**: `ductus drain --wait --stop` stops receiving, delivers what's
   stored and stops. Resume or resolve what can't be sent: an export refuses while messages wait,
   are held by a key pause or sit quarantined, and names them by interface and destination
   (`--leave-messages` leaves them behind, unsent;
   [nuance](../nuances/moving.md#an-export-refuses-while-messages-arent-finished-level-1)).
2. **Export**, on any machine that reaches the old database, with the engine's environment:

   <!-- scripts/demo-move.sh -->
   ```text
   $ ductus export --out move.dex
   Error: messages here aren't finished, and an export doesn't carry messages:
     move-adt → lab: 1 held by a key pause
   Deliver them first (`ductus drain --wait --stop`), resume what's paused, resolve or dismiss what's quarantined (the Messages page), or pass --leave-messages to leave them unsent in this database
   $ ductus export --out move.dex --leave-messages
   left in this database, unsent (--leave-messages):
     move-adt → lab: 1 held by a key pause
   exported 30 tables, 34 rows, to move.dex (3.3 KB; sealed with DUCTUS_SECRET_KEY)
     api_tokens               1
     audit_log                7
     …
     key_pauses               1
     users                    1
   next: on the new database, `ductus import move.dex`, then start the engine there
   ```

3. **Make the new database** (empty: `createdb`, or your service's console) and give the new
   server the same `DUCTUS_SECRET_KEY` (people's second factors are sealed with it; the import
   checks they open before it writes anything;
   [nuance](../nuances/moving.md#the-new-engine-needs-the-old-ones-key-level-2)).
4. **Import**, with `DUCTUS_DATABASE_URL` set to the new database, before any engine starts on it
   ([nuance](../nuances/moving.md#an-import-takes-a-new-database-only-level-2)):

   <!-- scripts/demo-move.sh -->
   ```text
   $ ductus import move.dex
   imported move.dex from localhost/ductus_move_a_3696 (Ductus 0.9.0, migration 0046, 2026-12-15 14:37 UTC): 30 tables, 34 rows
   next: start the engine on this database (its first start sets up retention, lanes and partitions)
   ```

5. **Start the engine** on the new database. Senders reconnect to it as to any restarted engine;
   people sign in again ([nuance](../nuances/moving.md#everyone-signs-in-again-and-a-links-sender-reconnects-level-1)).

`ductus import --check move.dex` reads and checks the whole file without a database: whether
it's whole, opens with this key, and what it holds.

## What moves and what doesn't

| Moves | Stays behind |
|---|---|
| People (`users`), their former names, their settings; API tokens | Messages and their deliveries (and the deliveries a key pause holds) |
| The audit log | What people did to messages (the audit log has it too) |
| Destinations, their pauses and learned baselines; link pauses | Signed-in sessions: everyone signs in again |
| Key pauses | The Ductus link's streams and received ids: a sending engine's stream starts again |
| File pickup's progress and schedules' anchors (`source_state`) | Engines' runs and claims |
| Dedupe keys | Lanes and retention: set from the configuration at the first start |
| Alerts: their state, acknowledgements, silences, history and the outbox | Certificate status: probed again |
| Doctor runs; the docs history | |
| Deployments, code versions, releases (their files and checks), scheduled deploys | |

Each table is in one column or the other by name (`ductus_store::export`): a table a later version
adds is decided there when it's added.

## The file

- **Sealed with `DUCTUS_SECRET_KEY`** (ChaCha20-Poly1305 in 64 KiB parts): it holds password
  hashes, token hashes and message keys (patient ids, for interfaces with `dedupe:`), like the
  database. A part changed, dropped or moved, a file cut short, or another key is refused by
  name. `--unsealed` writes it in the clear: keep it like a password file
  ([nuance](../nuances/moving.md#an-export-holds-what-the-database-does-level-2)).
- **Its first line is plain**: what it is, from which database server and engine version, when,
  at which migration. Never a value from the database.
- Written as `<file>.partial` and renamed when whole, so a failed export leaves nothing that looks
  finished. On Linux only its owner can read it.

## Older engines, newer engines

An export records the migration its database was at. The import makes the new database's tables
as that version had them, writes the rows, then applies this version's later migrations: an
export from 1.0 imported by 1.1 gets everything 1.1's migrations do to existing rows, as an
upgrade in place would. Export with the version you'll run on the new database (or newer than the
old one), and import with that version or newer; an import refuses an export from a newer engine.

## Audited

The export writes `engine.export` to the old database's audit log before it reads anything (so
the export carries its own entry), and the import writes `engine.import` to the new one, with the
file's first line. Both name who ran them at the server's prompt.
