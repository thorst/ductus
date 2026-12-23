# Windows installer

The MSI installs the engine as a Windows service, `Ductus`, with a settings file, a folder for
the project and its logs, and an Event Log source. It installs silently for Group Policy, SCCM
or Intune, and upgrades in place, without a gap for senders.

**Use it** on a Windows server that runs Ductus for real. **Don't** where you can't run an
installer (then the [`.zip`](archive.md) has the program alone), or to try Ductus on your own
machine ([`ductus dev`](dev.md) needs no installer and no administrator).

> **The installer isn't code-signed**, so Windows SmartScreen says "Windows protected your PC" and
> "unknown publisher" when it's run from a download. Check the file before you run it: its SHA-256
> against the release's `SHA256SUMS` (`Get-FileHash ductus-0.9.0-x64.msi`), and that GitHub built it
> from the tagged source (`gh attestation verify ductus-0.9.0-x64.msi -R thorst/ductus`): both are on
> [Downloading and checking a release](download.md#check-the-checksum). Then "More info" → "Run
> anyway", or unblock it first (`Unblock-File`)
> ([nuance](../nuances/windows.md#the-windows-files-arent-signed-smartscreen-says-unknown-publisher-level-1)).


## Install

As an administrator:

```powershell
msiexec /i ductus-0.9.0-x64.msi /qn          # silent; without /qn, the usual wizard
```

To test changes not yet released, `packaging/windows/build.ps1` in a clone of the repository makes
a development MSI (it needs Rust, the Visual Studio Build Tools and WiX 5: see
`packaging/README.md`; [development builds](download.md#between-releases-development-builds)).

The install registers the service (it starts automatically at boot) but **doesn't start it**:
nothing is configured yet, and without a database it would stop at once.

## What the installer puts where

| Path | What |
|---|---|
| `C:\Program Files\Ductus\ductus.exe` | The command line (`ductus doctor`, `ductus reload`…). The folder is on the system `PATH`. |
| `C:\Program Files\Ductus\engines\<version>-<build>\ductus.exe` | The same program: the engine the service runs (the web UI is inside it), in a folder of its own for each version, so the next version can start beside it. |
| `C:\Program Files\Ductus\ductus-service.exe` | The service's own program: it starts the engine, keeps its listening ports open and, at an upgrade, starts the next one. Small, with a version of its own that rarely changes ([nuance](../nuances/upgrades.md#on-windows-an-upgrade-hands-over-too-the-services-launcher-stays-level-2)). |
| `C:\Program Files\Ductus\LICENSE`, `LICENSE-OFFICIAL` | The licenses: `LICENSE` (Apache-2.0) and, in the official build (every release's installer from 1.2), `LICENSE-OFFICIAL` for its paid features. |
| `C:\Program Files\Ductus\typescript\` | TypeScript 7's compiler (`tsc.exe` and the `lib.*.d.ts` files it reads, Apache-2.0): what `ductus validate` and the deploy gate type-check interface code with. |
| `C:\ProgramData\Ductus\ductus.env` | Settings (`NAME=value` lines): the database URL, the project, the environment, the secrets key. Written once as a template; never overwritten. |
| `C:\ProgramData\Ductus\project\` | The project (a Git clone, usually). |
| `C:\ProgramData\Ductus\logs\` | `ductus.<date>.log`, a file a day, the last 14 kept; `service.log`, the engines the service started and what they printed if they crashed (set aside as `service.1.log` at 5 MB). |
| `C:\ProgramData\Ductus\releases\` | Release mode only (`DUCTUS_RELEASES=C:\ProgramData\Ductus\releases`): each deployed release, unpacked from the database ([releases](../operate/releases.md#run-the-engine-in-release-mode)). Empty otherwise. |
| Service `Ductus` | "Ductus Integration Engine": `ductus-service.exe --env-file C:\ProgramData\Ductus\ductus.env`, which runs the engine (`ductus.exe run --service …`), both as `NT SERVICE\Ductus` unless you choose another account (below). |
| Event Log source `Ductus` | In the Application log: what operations teams watch for ([IDs](../reference/event-log.md)). |

`C:\ProgramData\Ductus` can be read by administrators, SYSTEM and the service only: `ductus.env`
holds the database password. Keep it that way. The service may write only in `logs\` and
`releases\`. Release mode elsewhere (another `DUCTUS_RELEASES` folder) needs that folder writable
by the service's account: `icacls <folder> /grant "NT SERVICE\Ductus:(OI)(CI)M"`.

## The service's account

The account is what SQL Server, file shares and anything else on the network see when the
engine logs in with Windows. Three choices
([nuance](../nuances/windows.md#the-services-account-the-default-a-gmsa-or-a-named-account-level-2)):

| Account | How | When |
|---|---|---|
| `NT SERVICE\Ductus` (the default) | Nothing to do. A virtual account: no password; on the network it is the computer (`HOSPITAL\SERVER01$`). | The engine logs in to nothing with Windows, or a DBA grants the computer's account. |
| A gMSA (group managed service account) | `msiexec /i ductus-0.9.0-x64.msi /qn SERVICEACCOUNT=HOSPITAL\svc-ductus$` | The engine needs its own identity on the network (a SQL Server Windows login, a share). Windows keeps the password; upgrades keep the account. **The best choice when you need one.** |
| An account with a password | Install, then `ductus service account HOSPITAL\svc-ductus --start` (it asks for the password; `--password-stdin` in scripts) | Only where a gMSA isn't possible: an upgrade that has to stop the service waits for the password again ([when, and why](../nuances/windows.md#an-account-with-a-password-an-upgrade-that-stops-the-service-waits-for-it-level-2)). |

The installer (and `ductus service account`) grants the account "Log on as a service". Where
Group Policy manages that right, ask for the account to be added to the policy, or the next
policy refresh takes it away ([nuance](../nuances/windows.md#log-on-as-a-service-the-installer-grants-it-group-policy-can-take-it-away-level-3)).
`ductus service account` with no name says who the service runs as now.

**Folders outside `C:\ProgramData\Ductus`.** The service can touch only what you give it: a file
interface's inbox, archive or output folder needs a grant
([nuance](../nuances/windows.md#the-windows-service-can-only-touch-what-you-give-it-level-2)):

```powershell
icacls "D:\Interfaces" /grant "NT SERVICE\Ductus:(OI)(CI)M"
```

That works whatever account runs the service (its own SID is in its token). For a network share,
grant the computer account (`HOSPITAL\SERVER01$`), or the gMSA.

## Configure

1. **Settings.** Edit `C:\ProgramData\Ductus\ductus.env` as an administrator (Notepad run as
   administrator works). At least the database:

   ```text
   DUCTUS_DATABASE_URL=postgres://ductus:PASSWORD@db1.hospital.org/ductus?sslmode=verify-full
   DUCTUS_PROJECT=C:\ProgramData\Ductus\project
   DUCTUS_ENV=prod
   DUCTUS_SECRET_KEY=…
   ```

   No quotes are needed, and backslashes are plain backslashes here. Every variable is in the
   [install overview](index.md#what-every-install-has-in-common); the database's login and TLS
   are on the [PostgreSQL](postgres.md) page. **Secrets are never installer properties** (they'd
   be written to the install log): the password lives in this file only.

2. **The project.** Clone it into `C:\ProgramData\Ductus\project` (or point `DUCTUS_PROJECT`
   elsewhere and grant the service read access there). In YAML, write Windows paths with their
   drive and in single quotes (`'D:\Interfaces\in'`): in double quotes a backslash starts an
   escape ([nuance](../nuances/windows.md#certificate-files-write-the-drive-level-1)).

3. **Check before starting**, with the service's own settings:

   ```powershell
   ductus validate --env-file C:\ProgramData\Ductus\ductus.env --root C:\ProgramData\Ductus\project
   ductus doctor --env-file C:\ProgramData\Ductus\ductus.env --root C:\ProgramData\Ductus\project
   ```

   These run as you, not as the service's account: a folder or a SQL Server Windows login can
   pass here and fail for the service. The service's log says "access denied" then.

4. **Automatic failover** (the official build, optional): add `DUCTUS_STANDBY=1` on each server
   of the pair, with the same project, database and `DUCTUS_ENV`. The service on the server that
   starts second stands by (Running, nothing listening, Event Log 1008) and takes the interfaces
   over when the other server's engine ends
   ([high availability](../operate/high-availability.md#a-standby-that-takes-over-by-itself-official-build)).

## Start, stop, look

```powershell
Start-Service Ductus           # after a change to ductus.env or the project: ductus reload
Get-Service Ductus
Get-ChildItem C:\ProgramData\Ductus\logs\ductus.*.log | Sort-Object LastWriteTime |
  Select-Object -Last 1 | Get-Content -Tail 50 -Wait      # the newest log, as it grows
```

The log files are named by the date in UTC (`ductus.2026-10-30.log`), so near midnight the
newest one may carry tomorrow's or yesterday's date.

- **Starting and stopping report progress** to the service manager, so a long migration or a
  stop finishing the messages in hand isn't taken for a hang.
- **A stop is clean**, whether from the service manager, a Windows shutdown (the service takes
  its preshutdown time, 90 s) or `ductus drain --stop`: the messages in hand are finished and
  saved ([what finishes](../nuances/delivery.md#stopping-the-engine-what-finishes-and-what-waits-level-2)).
- **A restart is a short gap**: measured 0 refused, a few connections dropped, longest wait for an ACK ~0.7 s
  ([measured](../nuances/upgrades.md#windows-and-containers-a-restart-is-a-short-gap-level-2)).
  Senders resend by themselves. A reload, a handover and an upgrade have none: prefer them.
- **A reload has no gap**: after changing the project or ductus.env, `ductus reload -m "why"`
  from an elevated shell (or, with a token that has the `deploy` permission in
  `DUCTUS_API_TOKEN`, from anywhere) asks the running engine and prints what it did. The
  service's own reload (`sc.exe control Ductus paramchange`) does the same, answered only in the
  log. The project is applied **in place** where it can be: only the interfaces that changed take
  the change, the others never pause
  ([applying the folder](../operate/deployments.md#applying-the-folder-ductus-reload)). A change
  only a start reads (ductus.yaml, resources.yaml, a setting in ductus.env) starts a new engine
  beside the running one, with ductus.env read again, which takes over once it's ready: nothing
  refused, and the service stays Running. `ductus handover` from an elevated shell hands over
  whatever changed, and waits for the answer:

  ```text
  PS> ductus handover
  started C:\Program Files\Ductus\engines\0.9.0-ci-0bc2f77c\ductus.exe (pid 6376): it reads the project, migrates the database and loads every interface's code while this one runs
  ductus 0.9.0 (pid 6376) is ready after 194 ms and receives beside this one: stopping this one
  this engine stopped in 3 ms and let go of its interfaces: the new one takes them
  handed over to ductus 0.9.0 (pid 6376): receiving never stopped, sending paused 28 ms
  ```

  One that can't start leaves the running engine as it was, and the command says why (exit 1).
  Deploys of releases apply the same way ([releases](../operate/releases.md#deploy-a-release)).
- **If the engine crashes** it's started again after a second, its ports kept open meanwhile: senders
  wait, none is refused ([nuance](../nuances/windows.md#an-engine-that-crashes-is-started-again-by-the-service-level-2)).
  A start that fails for a reason it can name (the database, the project, another engine running
  these interfaces) isn't retried: the service stops and event 1003 says why.
- **The Event Log** gets what operations watch for: started, stopped, couldn't start (with the
  reason), an interface stopped, a critical alert, and other errors at most once a minute per
  kind ([IDs](../reference/event-log.md), [nuance](../nuances/windows.md#what-goes-to-the-event-log-and-what-only-to-the-files-level-2)).
  The detail is in the log files.

## Upgrade

Run the new version's `ductus upgrade --check` from its [`.zip`](archive.md#before-an-upgrade)
first, then the new MSI the same way as the first (`msiexec /i … /qn`; no need to uninstall).
The new engine is installed beside the running one, which hands over to it, as on Linux: **the
service never stops, nothing is refused**, sending pauses for a moment, and settings, project and
logs are never touched. A sender sending through an upgrade over TLS, on CI's runner: no connection attempt
refused, the slowest message 0.26 s to its ACK, 12,000 of 12,000 received once each and in order
([the demo's output](../upgrade.md#on-windows-the-same)).

- **The upgrade from 0.9 is the last with a gap**: 0.9's service is the engine itself, so that
  one stops it, replaces it and starts the new one (12 connection attempts refused, longest wait 4.6 s; nothing lost). Pick a quiet
  moment for it. After it, only a release whose notes say it brings a new `ductus-service.exe`
  does the same ([nuance](../nuances/upgrades.md#on-windows-an-upgrade-hands-over-too-the-services-launcher-stays-level-2)).
- **A standby** (`DUCTUS_STANDBY=1`, waiting) is upgraded the same way: a new standby on the new
  version takes its place, and the service stays Running.
- **A new version that can't take over is undone**: `msiexec` exits 1603, the version that was
  running runs on, and event 1032 says why. Fix that and run the MSI again.
- **A large database change** that needs more than 10 minutes (`upgrade --check` says which do):
  add `HANDOVERTIMEOUT=60m` to the command. The running engine works on meanwhile.
- A service someone **stopped on purpose** stays stopped after the upgrade
  ([nuance](../nuances/windows.md#an-upgrade-starts-the-service-again-unless-it-was-stopped-on-purpose-level-2)).
- A **password account** runs on through an upgrade as any other. Only one that stops the service
  (above) leaves it stopped, waiting for `ductus service account NAME --start` (Event Log 1005
  says so).
- Where Group Policy turns **Restart Manager** off, msiexec may wait 100–160 s for a program that
  holds the installed `ductus.exe`: Event Viewer showing our events, and in the upgrade from 0.9 the
  service itself. The engine keeps running meanwhile. Close Event Viewer first ([why](../nuances/windows.md#what-goes-to-the-event-log-and-what-only-to-the-files-level-2)).
- **Rolling back** is uninstalling, then installing the previous MSI: the installer refuses to put
  an older version over a newer one ("A newer version of Ductus is already installed. Uninstall
  it first to go back."). `C:\ProgramData\Ductus` and the database stay; give `SERVICEACCOUNT=`
  again if the service ran as another account. The database changes a version makes only ever
  add, so the version before runs on them ([Going back](../upgrade.md#going-back-rollback)).
  `demo-windows.ps1` goes back this way on every push.

## Uninstall

"Apps" in Settings, or `msiexec /x ductus-0.9.0-x64.msi /qn`: stops and removes the service, the program
and the Event Log source. `C:\ProgramData\Ductus` (settings, project, logs) stays, and so does
everything in the database.
