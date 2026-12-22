# Nuances: files, SFTP and schedules

What could surprise you here, why it is so, and what to do. Each entry has a level, 1 (day one) to 5 (expert): the [index](index.md) lists them all by level.

## A file is picked up one poll after it stops changing (level 3)
- **What:** a file is ready when its size and modification time haven't changed since the previous poll (or its `marker` file exists). Expect a delay of up to two poll intervals. Dot-files are skipped.

## Only regular files are read: a symbolic link or a folder is left alone (level 3)
- **What:** a `file` or `sftp` source reads the regular files in its folder. A symbolic link is skipped even when it points at a file, and so is a subfolder: neither is read, moved nor deleted, and nothing is logged about them. Each is judged by the entry itself, never by what a link points at.
- **Why:** moving or deleting a link after reading it would leave the file it points at in place, to be read again through the next link a partner makes; and the target may be outside the folder the source was given. One rule for both kinds of source keeps a move from a local folder to SFTP from changing what is read.
- **What to do:** have the partner (or the job that fills the folder) put the files themselves there, or point the source at the folder the links lead to. If a file you expected is never read, check `ls -l` on the folder (`ls -l` in an `sftp` session): a line starting with `l` is a link.

## One file at a time, oldest first; a failure stops the rest (level 3)
- **What:** files keep their order: if one fails, later files wait. Unsplit files over 256 MB are left in place with an error. With `pgp:`, a file that won't decrypt or verify doesn't stop the rest: it's quarantined and the next is read (see [OpenPGP](pgp.md#a-file-that-wont-open-is-quarantined-and-the-next-file-is-read-level-2)).

## An SFTP server that asks for a code as well can't be used (level 2)
- **What:** the engine signs in to an SFTP server with a key, a password, or the password given as the answer to the server's own prompt (keyboard-interactive). If the server then asks for something else, such as a one-time code, the connection fails and the error shows what it asked: "it asks for more than the password (Verification code:)".
- **Why:** an interface runs unattended: there's nobody to read a code from a phone.
- **What to do:** ask the server's owner for a service account that signs in with a key, which is also safer than a password. A refused login lists what was tried and what the server takes ("tried: password; it takes: publickey").

## An SFTP server with only old algorithms is refused until you say otherwise (level 3)
- **What:** a server that offers only SHA-1 key exchange (`diffie-hellman-group14-sha1`), only `hmac-sha1` or only AES in CBC mode isn't connected to. The error names what it offers and the setting that accepts it: `legacy_algorithms: true` on that server in resources.yaml. The modern algorithms are still preferred with it on.
- **Why:** these date from before about 2014 and are weak enough that OpenSSH turned them off by default; accepting them silently would hide that a partner's server needs attention. Even older ones (`diffie-hellman-group1-sha1`, 3DES, DSA keys) aren't offered at all.
- **What to do:** ask the partner to upgrade, or to turn on one of the newer algorithms. If they can't yet, set it for that one server and note when they expect to.

## A file destination flushes each file to disk before it's delivered (level 3)
- **What:** with `durability: strict` (the default), a `file` destination flushes each file's data, renames it, then flushes the folder, all before the message counts as delivered; an `sftp` destination asks the server to flush it (`fsync@openssh.com`, which OpenSSH offers; a server that doesn't is trusted with its own disk). Measured: 3.7 ms a file in WSL and 7.2 ms on a SATA SSD under load, where 0.05-0.1 ms without. One lane of a destination therefore writes at most about 140-270 files a second.
- **Why:** a file the engine had written but the disk hadn't yet is lost if the machine loses power, while the database already says it was delivered. The soak's hard reset of its server showed it (1.0.0-rc.3): three files came back empty, their messages marked delivered, and the interface that read the folder had nothing to send.
- **What to do:** nothing, usually. If one destination must write more files a second than that, give the interface an `ordering` key and more `workers`, so its lanes are written side by side (their flushes overlap), or set `durability: relaxed` on the interface where a lost file can be sent again another way: it then skips the flush, with the same trade as its ACKs.

## An empty file is picked up, nothing is stored, and a warning says so (level 2)
- **What:** a `file` or `sftp` source that picks up a file with nothing in it (or only whitespace) stores no message, moves or deletes the file as `after` says, and logs a warning: "file is empty (or only whitespace): nothing stored from it".
- **Why:** an empty file is usually a writer that failed, or a server that lost power before the file's data reached its disk; keeping it would only have it read again. Before 1.0.0 it went with an ordinary "file stored ... records=0" line, easy to miss.
- **What to do:** when you see the warning, ask the system that wrote the file to send it again, and look at why it wrote nothing. Alert on the log line if the folder's writer is one you can't watch otherwise.

## On SFTP, a file is written as `.name.tmp` and renamed (level 3)
- **What:** an `sftp` destination writes each file under a temporary name starting with a dot, then renames it. The account therefore needs to be allowed to create, rename and (to replace a file sent before) delete in that folder. A folder where it may write but not look is fine. One where it may not rename isn't: the error says "the account must be allowed to rename there".
- **Why:** the partner's own pickup never sees half a file. Replacing happens when a message is sent again after a crash: in one step on servers that can (OpenSSH's `posix-rename`), otherwise the old file is deleted first.
- **What to do:** ask the partner for rename and delete rights in the folder. If their pickup takes every file in it, ask them to skip names starting with a dot.

## Missed runs collapse to one; a run waits for the one before (level 3)
- **What:** after downtime, a schedule runs once, not once per missed time. A run is skipped if the previous run's message is still pending.
- **Why:** a job that ran ten times in a row at start (a census, an export) would send ten copies of the same thing; a run's message is the run, so a second one while the first waits would do the work twice.
- **What to do:** write the code to cover the time since `previous` (in the run's message), not a fixed hour: then one run after downtime covers it all.

## Cron and monitor times are on the site's clock: the server's, unless you set `timezone` (level 2)
- **What:** `cron`, `monitor` hours and deadlines, and alerts' quiet hours are read on one clock: ductus.yaml's `timezone`, by default the server's own zone (on Windows, the service account's). Most containers and many cloud servers run on UTC, so there `cron: "0 6 * * *"` runs at 06:00 UTC (midnight in Chicago in winter) and `between: "06:00-22:00"` is the wrong sixteen hours. A schedule's own `timezone:` wins over the engine's for its `cron`; a run's `due` is told on its clock with the offset (`2026-11-22T06:00:00-06:00`). `every:` counts elapsed time and takes no zone.
- **Why:** nothing changes for a site that sets nothing; a site that sets it gets one answer on Windows, Linux and in a container, from the zone database built into the binary (a Ductus release brings new zone rules, not the server's updates).
- **What to do:** on a server or container that runs on UTC, set `timezone: America/Chicago` (your IANA zone) in ductus.yaml. Give a schedule its own (`timezone: America/New_York`) for a partner who works on another clock.

## Daylight saving: a skipped time runs at the next minute, a repeated time runs once (level 3)
- **What:** on the night clocks go forward, a fixed time inside the skipped hour (`30 2 * * *` where 02:00 jumps to 03:00) runs at the first minute after the gap (03:00). On the night they go back, a fixed time inside the repeated hour (`30 1 * * *`) runs once, the first time. A pattern that repeats within the hour (`*/15 * * * *`) skips nothing real: it runs through both halves of a repeated hour and has no runs in a skipped one. Monitor hours and quiet hours are wall-clock too: a night of `22:00-06:00` is 9 hours long once a year and 7 hours once a year.
- **Why:** a daily job skipped once a year is a missing file nobody notices until a partner asks; one run twice is a duplicate. Running once, as soon as the clock allows, is what people expect of "every day at 02:30".
- **What to do:** nothing for daily jobs. Avoid 01:00–03:00 for jobs that must run exactly 24 hours apart (an export covering "the last 24 hours" covers 23 or 25 on those nights): cover the time since `previous` instead, or schedule them on a UTC clock (`timezone: UTC`).

## A cron with a name in the wrong field is refused, and `SUN-SUN` is Sundays (level 2)
- **What:** day names (`MON`…`SUN`) are read only in the day-of-week field (the fifth) and month names (`JAN`…`DEC`) only in the month field (the fourth); a bare `L` in day-of-week (with no weekday before it) is refused too. `ductus validate` reports such a `cron` (``invalid cron `0 0 * * jan`: ...``), and an engine won't start the interface or monitor that has one. Before 0.9 these parsed and ran on days nobody meant: a name elsewhere counted as its number (`0 0 * * jan` ran on Mondays, `jan` being month 1), and `0 0 * * L` never ran. `SUN-SUN` was every day; it is now Sundays only, and `SAT-SUN` the weekend.
- **Why:** a schedule that quietly runs on the wrong days is worse than one that refuses to load: the missing or extra file turns up weeks later at a partner. The rules are croner's (the library Ductus reads `cron` with), from its 5.0.
- **What to do:** before moving a project from 0.8 to 0.9, run `ductus validate --env <name>` with the new binary; for each `invalid cron`, put the name in its own field (`0 0 * jan *` for "every day in January", `0 0 * * mon` for Mondays) or use `5L` ("the last Friday") for `L`. A schedule written `SUN-SUN` to mean Sundays now does what it says.

## On Linux the service can write only `/var/lib/ductus` until you add a folder (level 2)
- **What:** the package's systemd unit makes the whole file system read-only to the engine except `/var/lib/ductus` (`ProtectSystem=strict`, `ReadWritePaths=/var/lib/ductus`), and hides home folders (`ProtectHome=yes`). A file destination writing to `/data/outbound`, or a file source moving what it read to an archive outside that folder, fails with "Read-only file system" (the message waits and is tried again, as for any temporary failure). The same interface works under `ductus run` in a terminal, which has no sandbox.
- **Why:** one interface with a wrong path shouldn't be able to write anywhere on the server.
- **What to do:** add the folders interfaces use: `sudo systemctl edit ductus`, then `[Service]` and `ReadWritePaths=/data/outbound /data/inbound`, then `sudo systemctl restart ductus` (a unit change needs a restart, not a reload). Give the `ductus` user the folders' permissions too (`chown` or a group). Windows has the same idea with its own means: see "The Windows service can only touch what you give it".
