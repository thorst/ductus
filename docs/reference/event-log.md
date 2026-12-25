# Event Log IDs

On Windows, the service writes what operations teams watch for to the Application log, source `Ductus`, with these IDs; Event Viewer shows the text below. Everything else goes only to the log files in `C:\ProgramData\Ductus\logs`. Errors not listed here are event 1100, written at most once a minute for each kind of message, so the log can't flood. On Linux, the same lines are in the journal (`journalctl -u ductus`).

## 1000 · Information

The engine started and is taking messages: its version, and the start's details (interfaces, where the API listens).

> Ductus … started.

## 1001 · Information

The service stopped cleanly (a stop, a shutdown, or a drain that ended with a stop): every message in hand was finished first.

> Ductus stopped cleanly: it finished the messages in hand.

## 1002 · Warning

The service stopped before finishing the messages in hand (the stop timeout passed, or a second stop came). Nothing is lost: they're pending and are processed again at the next start, so a destination may get one twice. If it recurs, look at what was slow (a receiver timing out) in the log files.

> Ductus stopped before it finished the messages in hand: they stay pending and are processed again at the next start (a destination may get one again).

## 1003 · Error

The engine couldn't start, and the service stays stopped: the text says why (the database can't be reached, the project has an error, a certificate can't be used, another engine runs some of these interfaces). Fix the cause and start the service.

> Ductus could not start. The service stays stopped until the cause is fixed and it is started again.

## 1004 · Warning

The previous run didn't stop cleanly (killed, crashed, or the machine lost power). The messages it had in hand are processed again; the previous run's last lines are in the log files.

> The last run of Ductus on this computer did not stop cleanly (it was killed, crashed or lost power). The messages it had in hand are processed again, as the delivery guarantee says.

## 1005 · Warning

The service runs as an account with a password, which the installer can't give it (after an install, or an upgrade that had to stop the service), so it was left stopped. Run `ductus service account <account> --start` as an administrator and type the password; a gMSA needs none of this.

> The Ductus service runs as …, an account with a password, which the installer can't give it: the service was left stopped. As an administrator, run

## 1006 · Error

The engine stopped on an error while running: the text says which.

> Ductus stopped on an error.

## 1007 · Information

The service's account was changed with `ductus service account`: from which, to which, and by whom.

> The Ductus service's account was changed.

## 1008 · Information

A standby (`--standby`, the official build's automatic failover) waits to take this environment's interfaces over: at the service's start, and again after a start that found another engine running them. The service is running meanwhile, with nothing listening. Expected on the server that isn't running the interfaces. When it's the latest Ductus event on every server of the pair, none runs them: the other server's log says why its engine couldn't start.

> Ductus stands by: it takes this environment's interfaces over when the engine running them (on another server) ends. Until then it runs nothing: no interface, no listener, no API.

## 1010 · Error

An interface's code was stopped: it ran past its `timeout` three times in a row, or out of memory. Its messages wait; fix the code, deploy it and restart the service.

> An interface was stopped: its code ran away. Its messages wait until the code is fixed and the engine is restarted.

## 1011 · Error

The stall detector found the engine's scheduler stopped for 10 s (a deadlock, a thread blocked on a share or disk that stopped answering): the text is what each destination's worker had in hand and the database pool. The service ends the engine 20 s later unless it runs again (1030 follows; a stall that ends says so in the log and counts in `ductus_stalls_total`). Run `ductus report hang` and send us its file.

> The Ductus engine's scheduler stopped running for 10 s: what it was doing follows. Unless it runs again, the service ends it 20 s later and starts it again.

## 1012 · Warning

Written by the start after a hang: the previous run hung and the service ended it (the time, how many hangs within 10 minutes, where its stall report and dump are). The `hung` alert fires too. A third hang within 10 minutes leaves the service stopped (1003, exit code 4). Run `ductus report hang` and send us its file.

> The last run of Ductus hung, and the service ended it and started it again. The messages it had in hand are processed again. A hang is a defect: run ductus report hang and send us the file it makes.

## 1020 · Error

A critical alert fired or escalated (the alert channels are told too), for tools that watch the Event Log.

> A critical alert fired.

## 1030 · Warning

The engine's process crashed, or hung (it said nothing for 30 s, and the service ended it), and the service started it again, on the ports it kept open, so senders waited instead of being refused. The text below says which (`ended: hung` for a hang). What it printed before it ended is in `service.log`; if it recurs, report it with that file.

> The Ductus engine crashed, or hung and was ended, and is started again. The service kept its listening ports open: senders wait, none is refused. The messages it had in hand are processed again.

## 1031 · Error

The engine crashed before it was running, or five times within 10 minutes, or its program couldn't be started: the service ended too. Windows starts it again after a minute, twice; then it stays stopped. `service.log` says what happened.

> The Ductus engine can't be kept running, so the service ended too (Windows starts it again as its recovery settings say).

## 1032 · Error

An upgrade by the installer was undone: the new version started beside the running one and couldn't take over (the text says why). The old version never stopped. Fix the cause and install again.

> The upgrade of Ductus was undone: the new version could not take over. The version that was running goes on, with nothing lost.

## 1100 · Error

Any other error the engine logged, at most once a minute for each kind of message and what it's about; the log files have every line.

> Ductus logged an error.

