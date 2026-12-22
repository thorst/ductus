# Nuances: messages and delivery

What could surprise you here, why it is so, and what to do. Each entry has a level, 1 (day one) to 5 (expert): the [index](index.md) lists them all by level.

## A message can be delivered twice (level 3)
- **What:** delivery is *at least once*. If the engine crashes (or is killed) after the destination accepted a message but before recording it as sent, the message is sent again on restart. Sent statuses are saved in batches of up to 50, so a crash can re-send up to that many per worker and destination. A clean stop saves them first (see [Stopping the engine](#stopping-the-engine-what-finishes-and-what-waits-level-2) below), so it re-sends nothing.
- **Why:** the alternative (at most once) loses messages. Nothing that was ACKed is ever lost.
- **What to do:** make receivers tolerate repeats (most HL7 receivers dedupe on MSH-10), or use `dedupe` on the receiving interface.

## Your transform can run more than once for the same message (level 3)
- **What:** after a crash, a temporary failure (database down, `fetch()` getting a 503) or an interruption (see [Runaway scripts](runaway.md)), the whole transform runs again from the start. Any `db().execute()` or `fetch()` POST it made the first time happens again.
- **What to do:** make writes idempotent: `INSERT ... ON CONFLICT DO NOTHING`, upserts keyed on the message's control ID, or an idempotency key header on API calls.

## Only the original is stored; outputs are recomputed (level 3)
- **What:** the engine stores each message exactly as received and never changes it. What was sent isn't stored by default; it's reproduced by running the same code on the original. That's exact only if the transform depends on nothing but the message and the code. Lookups (`db()`, `fetch()`), the current time and environment values can give a different result when re-run later.
- **Why:** transforms are fast, and storing every output would cost a database write per message.
- **What to do:** if you must be able to prove exactly what was sent, set `save_output: true` on that destination: what it was sent is kept with its delivery. Keep transforms that don't need lookups free of them. `ductus replay` recomputes a period's outputs on demand and compares them (see Upgrades).

## Stopping the engine: what finishes and what waits (level 2)
- **What:** Ctrl-C, SIGTERM (`systemctl stop`, `docker stop`, Kubernetes) and `ductus drain --stop` all stop cleanly: listeners close, messages being stored get their ACK, each worker finishes the message in hand (a transform or a send under way completes) and saves what it finished, then the engine exits with code 0. A message waiting in a retry back-off or a rate-limit wait isn't sent: it stays first in its lane for the next start. A stop that takes longer than `--stop-timeout` (`DUCTUS_STOP_TIMEOUT`, 30 s) exits anyway, and so does a second Ctrl-C or SIGTERM; then the messages in hand are processed again at the next start, like after a crash. Measured (`scripts/demo-stop.sh`, 6,000 messages over 8 connections, stopped 1 s in; WSL): SIGTERM re-sent nothing in 6 runs and exited with code 0 within 27–42 ms (the stop itself ~15–21 ms); `kill -9` at the same point re-sent 5 messages in one run of 3 (the window is small: workers save after every read). With the receiver down, SIGTERM exited in ~40 ms instead of waiting out the back-off, leaving the 20 messages pending.
- **Why:** an upgrade or a server reboot shouldn't count as a crash.
- **What to do:** prefer `ductus drain --stop` before planned work (it also lets the queues empty first); a plain service stop is just as safe for messages. Keep a transform's `timeout` well under the stop limit, and give the service manager longer than the stop limit (the packages set 45 s; Docker's default is 10 s, so use `docker stop --time 45` or `stop_grace_period`).

## An HTTP repeat is answered `200`, not `202` (level 3)
- **What:** with `dedupe`, a message sent again within the window is answered as received, so the sender stops: MLLP `AA` as for any message, HTTP `200` with `{"duplicate": true}` where a new one gets `202 Accepted`.
- **Why:** the repeat isn't queued (it's stored with the status `duplicate`), and the sender should know it was seen before; `202` would say it was taken in as new.
- **What to do:** have HTTP senders treat any `2xx` as done. One that accepts only `202` resends the repeat until the window ends, then the engine takes it in as new and it's delivered twice: our own soak's sender did, for 24 hours (a timed-out post that had been stored, resent).

## A "done" marker can't prevent duplicates (level 5)
- **What:** recording "this insert happened" in the engine's database doesn't make an insert in *another* database happen exactly once: the two writes can't share a transaction, so a crash between them still repeats the insert on re-run.
- **What to do:** put the guarantee where the data lands: a unique key or upsert in the target table, or an idempotency key the receiving API checks. Use the message's stable key `meta.id` (the second argument of `transform`: `transform(msg, meta)`) for it. It's unique within one engine database; add something per environment if several engines write to the same place.

## A slow receiver is answered one message at a time per worker (level 3)
- **What:** a destination's worker sends a message and waits for the receiver's answer (an MLLP ACK, an HTTP response) before it sends the next, so one worker delivers at most one message per round trip: a receiver taking 40 ms gets 25 a second from it, whatever the engine's server. Measured (0.8.6, `scripts/bench-workers.sh`, a receiver answering after 40 ms): 23 a second with the shared pool or one dedicated worker, 47 with 2, 188 with 8, 377 with 16 and 1,466 with 64, on an 8-core machine; with a receiver answering at once, 547 shared and 3,973 with 8. Each worker added about 6 MB to the engine's memory (87 MB with one, 480 MB with 64) and a thread, which mostly waits.
- **Why:** MLLP has one message in flight per connection by design, and order per patient means a lane's next message can't go before its previous one is answered. A worker owns its lanes and one connection to the receiver; more workers are more connections, each with its own lanes.
- **What to do:** for a destination that must keep up with a rate above 1 ÷ the receiver's time, give the interface an ordering key and `isolation: dedicated` with `workers` ≈ the peak × that time (200 a second at 40 ms: 8), up to its lane count (`ordering.partitions`, 64 by default; for more workers than that, raise it too, or the extra ones have no lanes). Past the number of cores is fine here: the workers are waiting, not computing. Check that the receiver accepts that many connections from one sender (many MLLP receivers take only one or a few); when it doesn't, its own speed is the limit and the backlog shows it ([monitoring](../operate/monitoring.md)). Across a WAN, the round trip is the time: one connection 40 ms away can't pass 25 a second.
