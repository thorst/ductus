# Nuances: checking connections (`ductus doctor`)

What could surprise you here, why it is so, and what to do. Each entry has a level, 1 (day one) to 5 (expert): the [index](index.md) lists them all by level.

## Doctor checks from where it runs (level 2)
- **What:** every result (DNS, routes, firewalls, the source address in a firewall request) is about the machine running `ductus doctor`. A laptop on the VPN and the engine's server can get opposite answers.
- **What to do:** run it on the engine's server, as the account the engine runs as (folder rights and trusted certificates are per account), with the environment it uses (`--env prod`).

## A pass means "can connect and log in", not "will accept your messages" (level 2)
- **What:** doctor never sends anything to a destination: MLLP and HTTP destinations are only connected to (and TLS checked). For an API it sends one `GET` to the API's base URL with its headers and reports the status: a 404 there is normal, a 401/403 means the token was refused. Databases get a login and a version query; SFTP a host key check, login and SFTP start. Code that writes to a table it has no rights to still fails at run time.
- **What to do:** use doctor for "can we reach it"; use the interface's tests and a test message for "does it accept what we send". The engine runs the certificate part of these checks by itself every few hours (see Certificates).

## One working address is enough to pass, with a warning (level 3)
- **What:** a name can resolve to several addresses (IPv4 and IPv6, or a cluster). Doctor tries each. If some fail and one works, the check warns: the engine (like any client) may try a failing address first and be slow, or fail now and then.
- **What to do:** ask for the DNS entry to list only working addresses, or for the others to be opened.

## The commit time is the store's disk, and the ceiling per strict sender (level 4)
- **What:** doctor times 20 durable commits against the engine's database. With `durability: strict`, each ACK waits for one, so one sender connection can't go faster than about 1 / commit time (2.4 ms ≈ 410 msg/s); more connections share commits. Doctor warns above 10 ms.
- **What to do:** if that's near your peak per connection, use a faster disk (SSD/NVMe, write cache with battery), more sender connections, or `durability: relaxed` where losing the last fraction of a second on a database crash is acceptable. [`ductus bench`](../operate/bench.md) measures what that disk gives on 1 and 16 connections.

## A Postgres on Windows can acknowledge commits its drive hasn't stored (level 4)
- **What:** on Windows, Postgres's default `wal_sync_method` is `open_datasync`, which writes through the operating system but doesn't make the drive flush its own write cache. A commit then returns once the drive has it in its memory, so a strict ACK can go out for a message that a power cut loses. Measured on one workstation's SSD (0.8.5): commits took 0.20 ms with `open_datasync` and 0.67 ms with `fsync`, which flushes; one strict connection got 1,416 messages a second against 746, faster only because the flush wasn't happening. `ductus doctor` warns about it (DOC011) when the database's server runs Windows. A Postgres on Linux with the same setting flushes (O_DSYNC) and isn't warned about.
- **Why:** it's Postgres's choice for Windows, documented in its "WAL reliability" chapter: most server drives and RAID controllers protect their cache against power loss (a battery or capacitors), where the flush isn't needed; a workstation's or a cheap cloud VM's disk may not.
- **What to do:** ask whether the database server's drives protect their write cache. If not, or if nobody knows, set `wal_sync_method = fsync` (a restart applies it; `fsync_writethrough` where the build offers it) or turn off write caching in the drive's Policies (Device Manager). Then run `ductus bench` again: the commit time it reports is the real flush, and what strict senders get is sized on that.

## Postgres's own defaults are notes; only risks are warnings (level 3)
- **What:** doctor reads the database's settings (`pg_settings`) and says what it finds on a `settings` line, then a `DOC` code for each one worth knowing ([the list](../reference/doctor.md)). A setting that can lose or corrupt messages, or stop a start (`fsync` or `synchronous_commit` off, `autovacuum` off, a Windows server left at `wal_sync_method = open_datasync`, too few connections), is a **warning** and makes the check a warning. A setting left at Postgres's default where a database server of its own is usually tuned (`shared_buffers` 128 MB, `effective_cache_size` 4 GB, `random_page_cost` 4) is a **note**, marked `(tuning)`, and the check still passes: a stock Postgres on a laptop gets three notes and a ✓.
- **Why:** Postgres's defaults are sized to start on any machine, and the engine runs correctly on them; a warning on every stock install would teach everyone to ignore doctor's warnings. And doctor sees the database's settings, not its server: it can't know that server's RAM or disks, so it says what a setting is usually set to, not a number.
- **What to do:** read the notes with the DBA when the database gets a server of its own; to see what a change does there, run `ductus bench` before and after and `ductus bench compare` the two. Act on every warning before going live.

## The connections check counts two engines, for a handover (level 3)
- **What:** `DOC006` warns when `max_connections` (less the superusers' reserved ones) is below twice what one engine opens: its `--database-connections` (32 by default) plus one for its lock, so 66. It warns although one engine alone fits.
- **Why:** an upgrade or a `systemctl reload` that changes the project's own files runs the old and the new engine at once for a moment ([handover](../operate/high-availability.md#deploying-and-upgrading-without-a-gap)), and a new engine that can't get its connections waits, then fails: the upgrade fails at the worst time, not the install. `DOC007` is the same count against what's free right now (other applications' connections count too).
- **What to do:** raise `max_connections` (a restart of Postgres applies it), or lower `--database-connections` (`DUCTUS_DATABASE_CONNECTIONS`) when the database is shared with others and can't grow.

## Doctor knows when your Postgres stops getting fixes, from dates it carries (level 2)
- **What:** the `settings` line starts with the database's version and the day the PostgreSQL project stops supporting that major version (`Postgres 18.6 (supported until 2030-11-14)`). Within a year of that day doctor adds a note (`DOC013`); after it, a warning (`DOC012`): no more fixes, security fixes included. A distribution or a cloud provider may support a major version for longer (Red Hat, for example, follows its own life cycle for the Postgres in RHEL); doctor knows only the PostgreSQL project's dates.
- **Why:** each major version is supported for five years and the dates are published in advance (postgresql.org/support/versioning), so the program carries them rather than asking the internet: doctor runs on servers that can't reach it. A major version newer than the program knows gets no date and no finding; the next Ductus release adds it.
- **What to do:** on `DOC013`, plan the major upgrade (toward 18, what Ductus is tested on): `pg_upgrade` on the database's server, or a new server and a dump and restore, tested on a copy first, in a change window with the engine stopped; the engine needs nothing changed. A managed service's major-version upgrade does the same. Where your distribution's support runs longer and you rely on it, the note can be read and set aside. Minor releases (18.5 to 18.6) are only a restart: take them whenever they come.
