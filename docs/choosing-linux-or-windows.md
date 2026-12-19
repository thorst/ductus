# Choosing Linux or Windows

Ductus runs on both, from one code base and one project format: the same interfaces, the same
YAML, the same TypeScript, the same database. A project moves from one to the other with only
its file paths changed. Where they differ is in how each operating system starts, stops and
upgrades a service, how it logs in to other Windows systems, and how much the build has been
exercised. This page lists every difference we know of, each with the measurement or nuance
behind it.

**Our recommendation: Linux**, unless the engine must log in to SQL Server with Windows
accounts, or your team runs only Windows servers and would rather not keep one Linux server.
Both are supported, and both behave the same in everything not in this table.

## The differences

| | Linux (recommended) | Windows | What it means for you |
|---|---|---|---|
| **Install** | [`.deb` or `.rpm`](install/linux.md) (Ubuntu 22.04+, Debian 12+, RHEL/Rocky/Alma 9), or the [`.tar.gz`](install/archive.md) | The [MSI](install/windows.md), or the [`.zip`](install/archive.md) | Same engine and project files on both; a project moves between them, paths aside. |
| **Runs as** | A systemd service, user `ductus`, sandboxed by the unit: it can write only `/var/lib/ductus` ([the unit](install/linux.md#what-the-package-installs)) | A Windows service, `NT SERVICE\Ductus` by default; a gMSA, or an account with a password ([nuance](nuances/windows.md#the-services-account-the-default-a-gmsa-or-a-named-account-level-2)) | On Windows the account is what SQL Server and file shares see; on both, the engine can touch only what you give it ([Windows](nuances/windows.md#the-windows-service-can-only-touch-what-you-give-it-level-2)). |
| **Restart, crash** | systemd keeps the listening sockets: **0 connections refused**; senders wait 0.2–0.3 s for a restart, ~5 s after a crash ([measured](nuances/upgrades.md#on-linux-a-restart-refuses-no-connection-senders-wait-for-it-level-2)) | A crash: the service keeps the listening sockets, **0 refused**, senders wait ~1.4 s ([measured](nuances/windows.md#an-engine-that-crashes-is-started-again-by-the-service-level-2)). `Restart-Service` closes them: 0 refused, a few connections dropped, longest wait for an ACK ~0.7 s ([measured](nuances/upgrades.md#windows-and-containers-a-restart-is-a-short-gap-level-2)) | Senders resend on their own in every case. On Windows, reload or hand over rather than restart. |
| **Upgrade** | **The handover**: 0 refused, sending paused ~35 ms (1 interface) to ~0.6 s (1,001 interfaces), receiving never stops; a broken new version leaves the old one running ([measured](nuances/upgrades.md#systemctl-reload-hands-over-receiving-never-stops-sending-pauses-briefly-level-2), [broken version](nuances/upgrades.md#a-new-version-or-project-that-cant-start-leaves-the-running-one-serving-level-2)) | **The handover** too, since 1.0: the MSI starts the new engine beside the running one; 0 refused, and one that can't take over is undone ([measured](nuances/upgrades.md#on-windows-an-upgrade-hands-over-too-the-services-launcher-stays-level-2)). The upgrade from 0.9 is the last that stops the service (12 connection attempts refused, longest wait 4.6 s) | Neither needs a quiet moment, except Windows's first upgrade to 1.0. |
| **Deploy project changes** | `systemctl reload ductus` (or `sudo ductus reload -m "why"`): in place, only the changed interfaces pause; the handover for what only a start reads ([nuance](nuances/upgrades.md#deploying-project-changes-systemctl-reload-level-1)) | `ductus reload -m "why"` from an elevated shell (or through the API with a token): the same | The same on both since 0.7.5.3. |
| **SQL Server Windows logins** | A named account with its password: Kerberos, with NTLM as the fallback or turned off ([nuance](nuances/sqlserver-windows-logins.md#from-linux-kerberos-needs-to-find-a-domain-controller-level-3)) | Integrated: Kerberos, with NTLM as Windows falls back; as a gMSA or a named account ([nuance](nuances/sqlserver-windows-logins.md#auth-windows-the-engines-own-account-or-a-named-one-level-1)) | A DBA who allows only Windows logins works from both. Only Windows can log in without a password in the configuration (a gMSA). |
| **An outgoing connection refused** | Known at once | Takes ~1 s (Windows tries again before it says so); `localhost` may be `::1` first ([measured](nuances/windows.md#a-refused-connection-takes-about-a-second-on-windows-and-localhost-may-be-1-first-level-3)) | Write `127.0.0.1`, not `localhost`; keep an MLLP destination's `timeout` above ~2 s on Windows. |
| **Logs** | The journal: `journalctl -u ductus` | Files in `C:\ProgramData\Ductus\logs` (14 days), and the Event Log for what operations watch: [IDs 1000–1100](reference/event-log.md), each kind at most once a minute ([nuance](nuances/windows.md#what-goes-to-the-event-log-and-what-only-to-the-files-level-2)) | SCOM, Splunk and Event Viewer read the Event Log on Windows; the journal feeds the same tools on Linux. |
| **Certificates** | The system's store; a private CA (for LDAP, Postgres, a partner) usually needs `ca:` ([nuance](nuances/tls-connecting.md#a-private-ca-is-trusted-only-where-you-name-it-level-2)) | The machine's store; the domain's CA is usually there already ([nuance](nuances/tls-postgres.md#a-ca-installed-on-this-server-counts-level-2)) | Name a private CA per connection on both; it always works. |
| **Paths** | `/etc/ductus`, `/var/lib/ductus` | `C:\ProgramData\Ductus`; a path without a drive is read from the project's drive; single-quote backslashes in YAML ([nuance](nuances/windows.md#certificate-files-write-the-drive-level-1)) | `ductus validate` warns about Linux paths on Windows. |
| **Containers** | The [Docker image](install/docker.md), `ghcr.io/thorst/ductus`, for x64 and ARM; on Kubernetes, the [Helm chart](install/kubernetes.md) | None | A cluster on Kubernetes rolls a new image with nothing lost (1.2.6). |
| **Tested on every push** | Every test, all the end-to-end demos, the packages under real systemd (255 and 252), the web UI in a browser | Every Rust test except those needing Linux helpers (a TLS Postgres, OpenLDAP, sending from 127.0.0.2), SQL Server Express with Windows logins, the MSI (install, service, Event Log, upgrades, uninstall) ([the workflow](https://github.com/thorst/ductus/blob/main/.github/workflows/ci.yml)) | Linux has more mileage. Kerberos from Linux is tested in a Samba domain; neither has been tested against Microsoft's own Active Directory yet: the first pilot with a domain does that. |

## Plan for these on either

- **Reboots** (patch nights): a reboot is a stop and a start. The engine stops cleanly (Windows
  gives the service its preshutdown time, 90 s; systemd sends SIGTERM and waits 45 s), and it
  starts with the server. While the server is down, senders are refused and retry, as with any
  engine; systemd's socket store doesn't survive a reboot. Reboot in a quiet moment, or move the
  interfaces to another engine first ([several engines](nuances/engines.md#an-interface-runs-on-one-engine-at-a-time-a-second-one-is-refused-level-2)).
- **Antivirus and endpoint protection** that scans every file write slows the database far more
  than the engine: the engine writes only its logs; Postgres writes every message. Ask for the
  usual exclusions for Postgres's data and WAL folders on its server (your DBA will know them),
  and for the engine's project folder if a scan on read slows its start.
- **Postgres** is the same on both: the DBA's server, on Linux or Windows, whatever the engine
  runs on ([PostgreSQL](install/postgres.md)).
- **Time zone:** cron schedules, quiet hours and `monitor:` times are on the server's clock on
  both, unless ductus.yaml sets [`timezone`](configure/ductus-yaml.md#the-sites-time-zone)
  (`America/Chicago`). A named zone reads the same on both: its rules are built into the binary.

## How the two are kept the same

One code base and one project format; the whole Rust test suite runs on both on every push;
Windows-only behaviour is written down as a [nuance](nuances/windows.md) the day it's found (the
Windows section, and the Windows rows in other sections). When a difference is fixed (Windows upgrades without a gap
came with 1.0), its row here changes in the same commit.
