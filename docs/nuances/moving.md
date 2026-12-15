# Nuances: moving an engine

What could surprise you here, why it is so, and what to do. Each entry has a level, 1 (day one) to 5 (expert): the [index](index.md) lists them all by level.

## An export refuses while messages aren't finished (level 1)
- **What:** `ductus export` refuses while any message waits to be sent, is held by a key pause, or sits quarantined, and lists them by interface and destination. Quarantined messages count: a quarantine nobody resolved is still a message a receiver never got.
- **Why:** an export carries no messages. Moving without them silently would leave them unsent in a database no engine reads any more.
- **What to do:** `ductus drain --wait --stop` delivers what waits; resume key pauses that hold messages; resolve or dismiss what's quarantined on the Messages page. When leaving them is what you want (the old database stays readable, or they're tests), pass `--leave-messages`: the export says how many it left, and so does its audit entry.

## An export holds what the database does (level 2)
- **What:** the file has people's password hashes, the hashes of API tokens, the audit log (names, addresses, what was done to which message) and dedupe keys, which are values from messages: for an interface with `dedupe: { keys: [PID-3] }`, patient ids. It's sealed with `DUCTUS_SECRET_KEY`; with `--unsealed` anyone who has the file reads all of it.
- **Why:** moving people, tokens and the audit trail is the point, and those are what they are. The engine's key already guards the secrets and second factors, and the new engine needs that key anyway.
- **What to do:** keep it sealed, keep it where the database's backups are kept, and delete it once the new engine runs. `--unsealed` only for a database whose engine never had a key, and then treat the file as a password file.

## The new engine needs the old one's key (level 2)
- **What:** people's second factors are sealed with `DUCTUS_SECRET_KEY` and bound to their account, and so is the export. `ductus import` opens every second factor in the file with the key it's given before it writes anything, and refuses (naming whose) when one doesn't open.
- **Why:** an import under another key would succeed and leave everyone with a second factor unable to sign in, which nobody would find until they tried.
- **What to do:** copy `DUCTUS_SECRET_KEY` from the old engine's environment to the new one's (the project's `secrets/<env>.json` need it too). To change the key, move first, then set every secret again with the new one ([secrets](../configure/environments.md#secrets)).

## An import takes a new database only (level 2)
- **What:** `ductus import` refuses a database that has Ductus's tables with rows in them, or that's at a later migration than the export's, and says what it found. One whose tables an import made and left empty (it failed, and wrote nothing) is taken again.
- **Why:** merging two engines' users, ids and histories has no right answer (two `ana`s, two destination 7s), and an import keeps every id as it was, so links in alerts, foreign keys and sealed second factors hold.
- **What to do:** import before any engine starts on the new database. To start over, drop it and make it again.

## Everyone signs in again, and a link's sender reconnects (level 1)
- **What:** sessions don't move: people sign in again on the new engine (their passwords, second factors and tokens work). A sending engine on the Ductus link starts a new stream at its first connection, and a message it sends again after the move is stored again, not found as a duplicate.
- **Why:** a session is a cookie for one engine's address, and the link's record of received ids is per message, and the messages stayed behind.
- **What to do:** drain the old engine before the move, so the sender has its acknowledgement for everything and sends nothing twice.
