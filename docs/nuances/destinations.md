# Nuances: several destinations

What could surprise you here, why it is so, and what to do. Each entry has a level, 1 (day one) to 5 (expert): the [index](index.md) lists them all by level.

## Each destination runs its own function on the original message (level 2)
- **What:** every destination calls its function (its own file's `transform`, or the function `transform:` names) on the message as received, not on another destination's result. Three destinations sharing a helper run it three times, and each run makes its own `db()` and `fetch()` calls.
- **Why:** each destination works through its own queue at its own pace (one can be hours behind), and outputs aren't stored, so nothing can be handed from one to the other.
- **What to do:** put shared preparation in a helper the destinations' files import. Keep lookups in the code that needs them.

## `when` reads the message as received, and filters with a reason (level 2)
- **What:** a destination's `when:` is checked on the message as it arrived (for a routed message: as this interface received it, in its `format`), before the destination's code runs. A message it refuses is filtered for that destination only, with the reason on the message's page and in `ductus try`: `when: MSH-9.2 is "A08", not A01 or A03`. A missing field reads empty, so a condition on it fails unless it lists `""` (or says `{ not: … }` without it). A message that isn't of the interface's format at all reads empty everywhere.
- **Why:** checked in the engine, before the code, a filtered message costs no call into V8, and what a destination gets can be read in interface.yaml without opening its code. Reading the original message keeps destinations independent, as their code is.
- **What to do:** keep `when` to what a reader should see at a glance (event types, facilities, a patient class). Anything with "or" between conditions, comparisons or lookups goes in the destination's code: `when` has none, on purpose. Put a fixture of each kind of message in `fixtures/`: `ductus validate` warns (DUC217) when a destination's `when` lets none of them through.

## A destination's own file has its own module-level values (level 3)
- **What:** each file is loaded once per engine thread, and its top-level `let`/`const` belong to it. A cache declared in `lab.ts` is the lab's alone; one declared in a file `lab.ts` and `billing.ts` both import (`shared.ts`) is shared by both, and by any other interface on the thread that imports that file. Destinations that share one file (the interface's `script` with `transform:` names) share its values, as before 0.7.4.
- **Why:** a module's values live in the module, and the engine loads each file once per thread ([shared library files](shared-pool.md#a-shared-library-file-is-one-copy-per-thread-not-one-per-project-level-4)).
- **What to do:** put a cache where the destinations that should share it can import it; keep per-destination state in that destination's file.

## One destination down holds up only itself (level 2)
- **What:** each destination has its own queue, order and retries. While the lab is down, billing and the archive keep receiving; the lab's messages wait, in order, and go once it's back. A message's overall status stays `pending` until every destination is done with it. Then it's `quarantined` if any destination quarantined it, `sent` if any destination got it, and `filtered` if all of them filtered it. The status per destination says which (`ductus status` lists them).
- **What to do:** watch each destination's queue, not just the interface's.

## Pausing a destination: at once, no questions, and it holds (level 2)
- **What:** `ductus pause <interface> [destination]` (or the API) stops sending to that destination at once: no new sends and no retries. A send already under way finishes. Messages keep arriving and wait, in order. No reason is needed to pause. Add one when there's time by running it again with `--reason "..."` (until then it shows "no reason yet"). The pause is stored, so a restart or a failover keeps it; in a cluster every member holds it within a moment (1.2.8: measured 0.05 s), and a resume reaches them the same way. A paused destination doesn't hold up a drain. `ductus resume <interface> [destination]` sends the backlog in order. Without arguments, `ductus resume` ends a drain.
- **Why:** in an emergency (a receiver breached, a vendor sending garbage back) you stop the damage first and explain after. A destination that's merely down already waits and retries by itself, so it needs no pause.
- **What to do:**
  - Down for minutes to hours: do nothing; it retries.
  - Cut off on purpose, or down for days to weeks: pause it, so it stops retrying and shows as *paused*, not *stalled*. Add the reason.
  - Longer than the interface's retention window: the waiting messages move to the held area as their partitions expire, and the rest of the history goes on schedule, so the disk holds the normal window plus the backlog (not the whole period it spans). Watch the held area's size (`ductus retention`). Agree a release plan with the vendor before they're back: the backlog goes in order, at the destination's rate limit (90M at 200/s is about 5 days).

## Pausing one key: that patient waits, in order, and everyone else goes on (level 3)
- **What:** `ductus pause <interface> [destination] --key 102001` (or the API) holds one ordering key's messages for one destination: the value the interface's `ordering.key` reads, such as an MRN. Every other key's messages are sent as usual. Nothing changes at the moment of the pause. The destination's worker holds each of the key's messages when it reaches it: a send already under way finishes. A held delivery's status is *paused* while its message stays *pending*. The pause is stored, so a restart or a failover keeps it. `ductus resume <interface> [destination] --key 102001` sends what it held first, in arrival order, then the key's newer messages. `--until 2h` (or a time) ends it by itself, within 30 seconds of then (the engine's queue check, which costs no statement unless a pause is due). `--quarantine` quarantines the key's messages instead of holding them, for a person to look at one by one.
- **Why:** one patient's record is being merged, or one order is wrong at the receiver: holding the whole destination would delay everyone. Ordering means a key's messages can wait without blocking other keys. A key pause lets you hold that one key on purpose, and resuming it keeps the key's order.
- **Watch for:**
  - Held messages don't count as *waiting*, and they don't make the destination look stalled or alert: they are on purpose. The destination's page lists its paused keys with how many messages each holds (`GET /interfaces/{name}/destinations/{destination}/keys`).
  - It needs `ordering.key`. Without one, the whole interface is one key, so pause the destination instead (the API says so).
  - A key is usually a patient identifier, so pausing, resuming and listing keys take the `payloads` permission besides the operator role. Without it the destination's page shows how many messages each paused key holds, not which key or why. The engine's log and the interface's history say only that *a* key was paused; the audit log has which and why.
  - The key is matched exactly as stored. A key of several parts (`key: [MSH-4, PID-3.1]`) is stored as one value, and the message page shows it.
  - Held messages are kept past the interface's retention window, as pending ones are (the held area, `ductus retention`). A key paused for weeks keeps its messages that long.
  - An engine older than 1.1 started over the same database leaves held messages where they are until a 1.1 engine resumes the key.
- **What to do:**
  - One patient or order to sort out at the receiver: pause the key, fix it, resume it, and the receiver gets the key's messages in order.
  - Messages that must be looked at one by one (say, to edit and send a corrected copy): pause with `--quarantine`, then resend or dismiss them from the quarantine.
  - Many keys at once, or every key: pause the destination instead.

## A message sent to the fallback never reaches the receiver (level 2)
- **What:** with [`fallback:`](../configure/destinations.md#when-the-receiver-is-down-fallback-and-hold_after), a message the destination sends to its fallback while its receiver is down counts as sent for that destination. When the receiver is back it gets the messages after the switch back, not those that went to the fallback. The message's page says where each went ("to its fallback"; `fallback: true` in `GET /messages/{id}`), its last error says why (the receiver's failure), and `ductus_fallback_sent_total` counts them.
- **Why:** a fallback is for a receiver that can be stood in for (a standby server that shares the receiver's data, a folder someone loads by hand). Sending everything again to the receiver afterwards would deliver twice wherever the stand-in already passed it on.
- **What to do:**
  - A fallback the receiver can't see (a folder): someone loads what went there once it's back. The destination's state, *fallback*, says how many went and since when; add `fallback` to an alert rule so someone hears.
  - To send them to the receiver too: [resend](../operate/resend.md) them to the destination once it's back and has taken a message again (the destination's state is *ok*): until then a resent message can go to the fallback again.
  - A receiver that must get every message itself: no fallback; it waits and catches up in order.

## Each engine decides by itself when its receiver is down (level 3)
- **What:** whether a destination is on its fallback, and how long `hold_after` has run, is judged by each engine from its own sends, in memory. In a cluster each member switches on its own, by the lanes it reads: one member can be on the fallback while another, whose sends work (or which has sent nothing yet), isn't. A restart starts from "the receiver works", so the first message after it waits `after` again. Only a send can tell the receiver is back: with no messages, a destination stays *fallback* until the next one. While on the fallback, the receiver is tried with a real message at most every back-off (doubling from `retry.initial_backoff` to `max_backoff`), one worker at a time; a receiver that doesn't answer costs that message its `timeout` before it goes to the fallback.
- **Why:** a receiver can be down for one member and up for another (a firewall, a route), and a send is the only test that's sure. Keeping it in memory adds no database work to every send.
- **What to do:** keep `after` above a receiver's usual restart (a few minutes), so a restart doesn't send messages to the fallback. Keep the destination's `timeout` short where tries cost the fallback's messages time.

## `hold_after` holds until a person resumes it (level 2)
- **What:** a destination with [`hold_after`](../configure/destinations.md#when-the-receiver-is-down-fallback-and-hold_after) pauses itself once it has delivered nothing for that long while its sends fail (to the receiver, and to its fallback if it has one). It's an ordinary pause, by `engine`, with the reason ("held by the engine: nothing delivered for 30 min (`hold_after`); last error: …"): stored, in the audit log as the engine's `destination.pause`, held on every member of a cluster, ended by `ductus resume` or the console. Unlike a person's pause, it shows as *stalled*, so the `stalled` alert fires. Nothing is retried while it holds, and it doesn't end when the receiver comes back. A destination whose messages fail for a reason that isn't an outage (each message refused for good with an error that looks temporary) holds too, once nothing got through for that long.
- **Why:** for a receiver whose team must check it before it takes a backlog, or whose failed tries cost something: retrying until it works is the wrong default there, and a person decides when it resumes.
- **What to do:** resume it once the receiver's team says it's ready: the backlog goes in order (at the destination's rate limit, if it has one). For a receiver that should simply catch up when it's back, leave `hold_after` out.

## Filtering and quarantine are per destination (level 2)
- **What:** `return null`, `kill()` and `quarantine()` in a destination's function apply to that destination only. The message still goes to the others.

## Adding, removing or renaming a destination (level 3)
- **What:** at startup the engine matches stored deliveries to `interface.yaml`. A **new** destination also gets the messages still in flight (pending for any destination), not older ones. A **removed** destination's waiting messages are marked filtered ("destination `x` was removed from interface.yaml") and logged. A **rename** is both: the new name gets everything in flight, including what the old name had waiting, and may re-send some the old name had already sent.
- **What to do:** rename only when the destination is caught up. Removing a destination by mistake can't be undone by putting it back: its waiting messages were already filtered.
- **Before 0.7.4** an interface could have one unnamed `destination:`, stored as `default`. It's refused now (`ductus validate` says what to write); moving it under `destinations:` with a name is a rename, so do it when nothing waits for `default`.

## Many destinations on one interface: when to split (level 3)
- **What:** every destination adds a delivery row per message, written in the same statement as the message and updated when it's sent. So a message with 25 destinations costs the database about 25 small writes on the way in and 25 on the way out, and senders wait for the first part before their ACK.
- **Measured** (dev laptop under WSL, strict durability, 16 sender connections, file destinations in a folder held in memory, so no disk sync is in the numbers, steady-state partitions; `scripts/bench-fanout.sh`): 1 and 5 destinations ingest ~2,700–3,400 messages/s; 25 destinations ~1,150–1,300/s; 50 destinations ~500–700/s. Delivery tops out around 15,000–20,000 deliveries/s in total, whatever the fan-out: at 50 destinations, 6,000 messages took ~16 s to reach everyone (one run 27 s). For scale, 1M ADT messages a day averages ~12/s, with peaks of a few hundred.
- **What to do:**
  - Up to ~10 destinations per interface: nothing to plan, at any realistic volume.
  - More than that: multiply your peak messages/s by the number of destinations and compare with the deliveries/s your server measures (~15,000 on a laptop; `ductus bench` will measure it, v0.6). Under a third of it is comfortable: that leaves room for a burst of 3x and for catching up after a receiver's outage. Over that, a burst builds a backlog that clears only as fast as the spare capacity allows.
  - If it doesn't fit: split the feed. Route to a few internal interfaces (`destinations: { adt_out_a: { interface: adt_out_a } }`) that each fan out to a share of the receivers, or give low-priority receivers (archives, analytics) their own interface fed from a route. The sender's ACK then waits for a few delivery rows instead of dozens; in exchange, each hop stores one more copy of the message, so total writes grow a little.

## A runaway is blamed on the interface, not the destination (level 5)
- **What:** when code runs away after an `await`, the engine knows which interface's code it was, not which function. Every call of that interface in flight on the thread is quarantined, so another destination's message can be quarantined with it. Each one counts towards stopping the interface.
