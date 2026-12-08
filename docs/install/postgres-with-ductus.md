# Postgres with Ductus, without a DBA

Ductus keeps everything in PostgreSQL ([why, and what to ask a DBA for](postgres.md)). Where
there is no DBA to set one up, Ductus comes with a way to install and set up a Postgres for the
engine yourself, on the same server or on one of its own: **a setup script on Linux**, which
installs your distribution's own Postgres packages, and **an installer of its own on Windows**
(`ductus-postgres`, below).

**Use it** when nobody at your site runs Postgres already, for a pilot, a small site, or a team
that would otherwise stall on "who sets up the database". **Don't** when your organization has
DBAs or a managed Postgres (Azure, RDS, Cloud SQL): give them [the PostgreSQL page](postgres.md)
instead, and they'll set it up the way they run their others. Neither the script nor the
installer is part of the engine's package, and the engine never needs them: they make an
ordinary Postgres, which you can hand to a DBA later.

What either one gives you, and what stays yours:

| | Set up for you | Still yours |
|---|---|---|
| Postgres | installed, started with the server | patches: the system's updates on Linux, a new `ductus-postgres` installer on Windows |
| Settings | sized from the server's memory, for SSD | anything your workload shows it needs ([tuning](postgres.md#tuning)) |
| The login | `ductus`, owning the `ductus` database | its password, if engines on other servers connect |
| Backups (Linux) | the write-ahead log archived continuously, a base backup weekly, two kept | the place they go: **another machine's disk**; and trying a restore now and then |
| Major upgrades | | every few years ([support ends](postgres.md#version)): `pg_upgrade`, planned |

## Linux: the setup script

`ductus-postgres-setup.sh` is in each [release](download.md) (it's the same file whatever the
machine). On Ubuntu 22.04 or later, Debian 12 or later, or RHEL 9 or later and its rebuilds
(Rocky, Alma), as root:

```sh
sudo bash ductus-postgres-setup.sh --backup-to /mnt/backup
```

It says what it does, step by step, and what it changed. Run it again whenever you like, with
the same options: it changes only what differs from what it sets up, and says
`nothing changed` when that's all (`--check` says what a run would change, changing nothing).
Run it again with other options to change them: the settings file is rewritten, Postgres
restarted if a setting needs it.

A first run on Ubuntu 24.04, from `scripts/demo-postgres-setup.sh` (which backs up to a local
folder, so it says `--allow-local-backup`; yours is another machine's share):

```text
$ sudo bash ductus-postgres-setup.sh --backup-to /backup --allow-local-backup
== Postgres on Ubuntu 24.04.5 LTS
  changed  install postgresql (apt)
  ok       Postgres 16 (data in /var/lib/postgresql/16/main)
  changed  start the postgresql@16-main service
  changed  settings in /etc/postgresql/16/main/conf.d/ductus.conf
  changed  archive command /usr/local/sbin/ductus-postgres-archive (to /backup/wal)
           (Postgres restarted to apply them)
  changed  role ductus (login; no superuser, CREATEDB or CREATEROLE)
  changed  database ductus, owned by ductus
  changed  pg_hba.conf: the engine on this server by its socket (peer)
  changed  base backup command /usr/local/sbin/ductus-postgres-backup
  changed  ductus-postgres-backup.service
  changed  ductus-postgres-backup.timer (Sundays 02:30)
  changed  enable the backup timer
  changed  the first base backup, now (the next on Sunday)
           base backup 20261130T170752Z: 4.2M

12 changed: Postgres 16 is set up for Ductus

The engine on this server, in /etc/ductus/ductus.env:
  DUCTUS_DATABASE_URL=postgres:///ductus?host=/var/run/postgresql&user=ductus
Backups: WAL archived to /backup/wal continuously, base backups in /backup/base (Sundays 02:30, two kept).
Check it from the engine's server: ductus doctor
```

It took 34 seconds, most of it apt. The same command again prints `ok` on every line and
`nothing changed: Postgres 16 is set up for Ductus`. Once the engine runs, `ductus doctor` on the
same server says:

```text
    settings Postgres 16.15 (supported until 2028-11-09), synchronous_commit on, fsync on, wal_sync_method fdatasync, shared_buffers 3.9 GB, effective_cache_size 7.8 GB, max_connections 100 (12 open now), random_page_cost 1.1, effective_io_concurrency 200, autovacuum on
```

### What it does

1. **Installs Postgres from your distribution**: `postgresql` with apt (Ubuntu 24.04 gives 16,
   Debian 13 gives 17), or the `postgresql:16` module stream with dnf on RHEL 9 (its default,
   13, is too old for the engine, which needs 14). Your distribution's packages, so the system's
   own updates patch it, as they patch everything else on the server. It's started and enabled
   (it starts with the server).
2. **Writes one settings file**, `conf.d/ductus.conf` (in `/etc/postgresql/<version>/main/` on
   Ubuntu and Debian, in `/var/lib/pgsql/data/` on RHEL), with only what the
   [tuning](postgres.md#tuning) page found worth setting:
   - `shared_buffers` a quarter of the server's memory (`--memory-share`, 5 to 60 percent: less
     when the engine's interfaces hold a lot in memory on the same server), and
     `effective_cache_size` half of it;
   - `random_page_cost = 1.1` and `effective_io_concurrency = 200` for SSD, NVMe or a cloud disk
     (`--disk hdd` leaves Postgres's defaults, for spinning disks);
   - `synchronous_commit = on`, Postgres's default, written down: every strict ACK means the
     message is on the disk.

   The file is rewritten by each run. **Your own changes go in a file of your own** in the same
   folder, named to come after it (`zz-local.conf`): files there are read by name, the last one
   wins, and the script never touches yours
   ([nuance](../nuances/store.md#the-postgres-setup-rewrites-its-own-settings-file-your-changes-go-in-one-of-your-own-level-2)).
3. **Makes the login**: the role `ductus` (no superuser, no `CREATEDB`, no `CREATEROLE`) and the
   database `ductus` it owns, and two lines at the top of `pg_hba.conf`, between
   `# BEGIN ductus-postgres-setup` and `# END` markers (rewritten by each run; your lines go
   outside them): the engine on this server logs in over Postgres's Unix socket as the `ductus`
   system user the engine's package runs as (`peer`), with **no password anywhere**.
4. **`--remote CIDR`** (optional): engines on other servers too, from those addresses only,
   over TLS with a password (`--password-file`, its first line; scram-sha-256). It makes a small
   CA of the server's own (`ductus-ca.crt`, 10 years) and a certificate for the name engines
   connect by (`--tls-name`, by default the server's `hostname -f`; 2 years, made again from the
   same CA when 30 days are left, at the next run), and listens on every address. The engines
   check the certificate against that CA:
   `?sslmode=verify-full&sslrootcert=/etc/ductus/tls/db-ca.pem` with a copy of `ductus-ca.crt`.
   Connections without TLS, or from other addresses, are refused.
5. **`--backup-to DIR`** (optional, and needed for anything that matters): Postgres copies each
   finished part of its write-ahead log to `DIR/wal` as it's written (and at least once a
   minute), gzipped (a 16 MB part closed by the clock on a quiet database is about 80 KB), a base backup of the whole database goes to `DIR/base` now and every Sunday at 02:30
   (`ductus-postgres-backup.timer`), and the two latest are kept, with the log since the older
   one. That's enough to restore to the last minute before a failure, or to any moment in the
   last week or two ([restoring](#restoring-a-backup)).

   **`DIR` must be another machine's disk**, mounted on this server (an NFS export, an SMB
   share): a backup on the server's own disk is lost with the server. The script refuses a
   folder on a local disk; `--allow-local-backup` says you know (a second disk that's itself
   copied away, or a test).
6. **Fills in the engine's database**: if the engine's package is installed and
   `/etc/ductus/ductus.env` still has the template's `DUCTUS_DATABASE_URL`, it becomes
   `postgres:///ductus?host=/var/run/postgresql&user=ductus` (the socket, no password). Install the
   engine first, or run the script again after: either order works. (Give the file to the tools
   with `--env-file`, never a shell's `source`: the `&` breaks it there
   ([nuance](../nuances/store.md#a-url-with--in-the-settings-file-cant-be-read-by-a-shells-source-level-3)).)

Then check it from the engine's server: `ductus doctor` logs in, times commits and prints the
Postgres version with the day its support ends
([doctor](../reference/doctor.md)).

### Restoring a backup

When the database's disk fails, or something wrote what it shouldn't: stop the engine, put the
latest base backup back, and let Postgres replay the archived log on top of it. On Ubuntu 24.04
(Postgres 16; on RHEL the data folder is `/var/lib/pgsql/data` and the programs are in
`/usr/bin`):

```sh
sudo systemctl stop ductus postgresql
sudo mv /var/lib/postgresql/16/main /var/lib/postgresql/16/main.before-restore
sudo install -d -o postgres -g postgres -m 700 /var/lib/postgresql/16/main
base=$(ls -d /mnt/backup/base/*Z | sort | tail -1)
sudo -u postgres tar -xzf "$base/base.tar.gz" -C /var/lib/postgresql/16/main
echo "restore_command = 'test -d /mnt/backup/wal || exit 255; gunzip -c /mnt/backup/wal/%f.gz > %p'" | sudo -u postgres tee -a /var/lib/postgresql/16/main/postgresql.auto.conf
sudo -u postgres touch /var/lib/postgresql/16/main/recovery.signal
sudo systemctl start postgresql
```

Postgres replays every archived part of the log, then opens the database; its log
(`journalctl -u postgresql@16-main`) says `archive recovery complete`. Remove the
`restore_command` line from `postgresql.auto.conf`, then `sudo systemctl start ductus`.
The `test -d … || exit 255` matters: a part that can't be found is how Postgres knows the log has
ended, so without it a share that isn't mounted looks like the end, and the database opens with
messages missing. Parts archived by 0.8's script aren't gzipped: to restore from those, use
`cp /mnt/backup/wal/%f %p` instead of the `gunzip`.
Everything acknowledged up to the last archived minute is there; what came after is not, so ask
the senders to send the gap again ([what a restore means for messages](postgres.md#backups-are-the-dbas)).
To stop at an earlier moment (before a bad change), add
`recovery_target_time = '2026-11-30 14:05:00'` beside `restore_command`.

**Try a restore before you need one**, on another server or a scratch folder: a backup nobody
has restored is a hope. `scripts/demo-postgres-setup.sh` restores into a scratch folder this way
and checks every message is there; CI runs it on every push.

### Options

| Option | What | Default |
|---|---|---|
| `--backup-to DIR` | Archive the log and keep base backups in `DIR`, another machine's disk | no backups |
| `--allow-local-backup` | Accept a `DIR` on this server's own disks | refused |
| `--remote CIDR` | Also accept engines from these addresses (`10.20.0.0/24`), TLS and password only | this server only |
| `--password-file FILE` | The `ductus` login's password, for `--remote` | |
| `--tls-name NAME` | The name engines connect by, on the certificate | `hostname -f` |
| `--memory-share N` | Percent of the server's memory for Postgres's cache | 25 |
| `--disk ssd\|hdd` | What the database's disk is | `ssd` |
| `--check` | Say what a run would change; change nothing (exit 1 if something would) | |

Exit 0 when set up, 1 on a failure (it says what), 2 for a wrong option.

## Windows: the `ductus-postgres` installer

`ductus-postgres-18.7.2-x64.msi` is in each [release](download.md), beside the engine's
installer. Its version is its own: Postgres's (18.7), then its build (1). On the server, as an
administrator:

```powershell
msiexec /i ductus-postgres-18.7.2-x64.msi /qn
```

(or double-click it). Install it before or after the engine's installer; either order works.

### What it does

1. **Installs PostgreSQL 18** in `C:\Program Files\Ductus Postgres`: the server and its tools
   (`psql`, `pg_dump`, `pg_basebackup`, `pg_upgrade` and the rest, on the PATH), from EDB's
   Windows build, the one postgresql.org points to for Windows. pgAdmin and StackBuilder are left
   out.
2. **Makes the database cluster** in `C:\ProgramData\Ductus Postgres\data` on the first install (UTF-8, Postgres's own `C.UTF-8`
   locale), readable by administrators, SYSTEM and the service only. **Nothing removes it**: not
   an uninstall, not an upgrade. Installing again picks it up as it was.
3. **Runs it as the service `ductus-postgres`** ("Ductus Postgres"), started with Windows, as its
   own virtual account `NT SERVICE\ductus-postgres` (no password; no rights but its data folder),
   restarted twice after a failure, then left for a person.
4. **Writes one settings file**, `data\conf.d\ductus.conf`, rewritten by each install, upgrade or
   repair: this machine only (`localhost`), port 5432 (or the first free one after it, if
   something holds 5432 at the first install; kept since), memory from this machine's, and
   `wal_sync_method = fsync`. Postgres's Windows default doesn't make the drive flush its own
   cache, so a strict ACK could go out before its message is on the disk
   ([nuance](../nuances/doctor.md#a-postgres-on-windows-can-acknowledge-commits-its-drive-hasnt-stored-level-4)).
   Your own changes go in a file of your own beside it, `zz-local.conf`.
5. **Makes the login**: the role `ductus` with a generated password and the database `ductus` it
   owns. The engine's URL goes into `C:\ProgramData\Ductus\ductus.env` when that file has no
   `DUCTUS_DATABASE_URL` yet, and always into `C:\ProgramData\Ductus Postgres\ductus-database-url.txt`
   (administrators only). The superuser `postgres`'s password is in `postgres-password.txt` beside
   it.

Everything it did is in `C:\ProgramData\Ductus Postgres\setup.log`; Postgres's own log is
`data\log\postgresql-<day>.log` (a week kept). Check the result from the engine's server with
`ductus doctor`: its `settings` line names the version and `wal_sync_method fsync`.

**Patches**: a new Postgres minor release (18.7 to 18.8) comes as a new `ductus-postgres`
installer, released on its own, about every three months. Install it over the old one: the
service stops, the program is replaced, the service starts on the same data. The engine waits
the few seconds out (it reconnects by itself). **A major version** (18 to 19) isn't an upgrade
this installer makes: it refuses data made by another major and says so. That's `pg_upgrade`,
planned ([support ends](postgres.md#version)).

### Backups

**Not on until you say where**, and needed for anything that matters. Give a share on another
machine, as an administrator:

```powershell
& "C:\Program Files\Ductus Postgres\backup.ps1" -To \\nas1\ductus-backup
```

It turns on continuous archiving (a restart of Postgres: the engine waits a few seconds and goes
on), checks that the first piece of the log arrives, schedules a base backup every Sunday at 02:30
(the task "Ductus Postgres backup") and runs the first one through it. If anything doesn't work, it
says what. The two latest base backups are kept, with the log since the older one: enough to restore
to the last minute before a failure, or to any moment in the last week or two, as on Linux.

- **Who may write to the share.** In a domain, the server's own account: give `HOSPITAL\DB1$` (the
  server's name with a `$`) Modify on the share and on its folder. Without a domain (a NAS with its
  own accounts), add `-Credential (Get-Credential)` and type an account of the NAS; it's kept
  encrypted for this machine, where only administrators, SYSTEM and the database's service can read it.
- **Not a mapped drive** (`Z:`): services don't see those. A folder on this machine is refused, since
  it's lost with the machine; `-AllowLocal` says you know.
- **Look now and then**: `backup.ps1 -Status` says the last piece archived and the base backups, and
  exits 1 when archiving fails or the last base backup is over 8 days old (for your monitoring).
  `ductus doctor` warns when archiving fails ([`DOC014`](../reference/doctor.md)). Postgres keeps what
  it couldn't copy on its own disk, so a share that's gone for days can fill it.
- `-Now` makes a base backup at once; `-Off` stops it all and leaves what's on the share.

**Have a DBA or a backup product with a PostgreSQL agent?** Use that instead; don't run both
(Postgres has one `archive_command`).

### Restoring a backup on Windows

In an administrator's PowerShell. On a replacement server, install ductus-postgres first and set up
access to the share (`backup.ps1 -To` with an *empty* folder beside the old one, so the new server
never writes into the backups you're about to read), and add `-From \\nas1\ductus-backup` after
`-Restore "%p"` below. Where the share has an account of its own (`-Credential`), connect as it
first, so that `Get-ChildItem` can see the backups; it asks for the password:
`net use \\nas1\ductus-backup * /user:nas1\backup`.

```powershell
$share = "\\nas1\ductus-backup"
$data = "C:\ProgramData\Ductus Postgres\data"
Stop-Service Ductus, ductus-postgres
Rename-Item $data data.before-restore
New-Item -ItemType Directory $data
icacls $data /grant "NT SERVICE\ductus-postgres:(OI)(CI)F"
$base = Get-ChildItem "$share\base" -Directory | Sort-Object Name | Select-Object -Last 1
& "$env:SystemRoot\System32\tar.exe" -xzf "$($base.FullName)\base.tar.gz" -C $data
$restore = 'move /y "restore-ahead\%f" "%p" >nul 2>&1 || powershell.exe -NoProfile -ExecutionPolicy Bypass -File "C:\Program Files\Ductus Postgres\backup.ps1" -Restore "%p" -Name "%f"'
Add-Content -Encoding ascii "$data\postgresql.auto.conf" "restore_command = '$($restore.Replace('\', '\\'))'"
New-Item "$data\recovery.signal"
Start-Service ductus-postgres
```

Postgres replays the log (`data\log` says `archive recovery complete`), then opens the database. Remove
the `restore_command` line from `postgresql.auto.conf` and start the engine (`Start-Service Ductus`).
If it can't read the share halfway, Postgres stops rather than open with messages missing: fix the
share and start the service again. What a restore means for messages, and stopping at an earlier
moment, are [as on Linux](#restoring-a-backup). **Try it before you need it.** CI does these
steps on every push.

### Uninstalling

**Uninstall** (Apps, or `msiexec /x`): the service and the program go; the data folder and its
passwords stay. Delete `C:\ProgramData\Ductus Postgres` yourself once nothing needs it.

## Doing it by hand

**Doing it by hand instead**: every step above is an ordinary Postgres task, and the script is a
plain bash file you can read first; a DBA can do the same with their own tools and conventions.
The engine needs only what [the PostgreSQL page](postgres.md) lists.
