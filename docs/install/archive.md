# The portable archive

The engine as one program, without an installer: `ductus-0.9.0-linux-x64.tar.gz`,
`ductus-0.9.0-linux-arm64.tar.gz` (64-bit ARM Linux: take the one `uname -m` names, `x86_64` or
`aarch64`) and `ductus-0.9.0-windows-x64.zip`, each unpacking into a folder `ductus-0.9.0`.
Unpack it anywhere
and run it; nothing is registered, and nothing is installed. Both are on each
[release](download.md), with `SHA256SUMS` to check them against.

**Use it** to check an upgrade before installing it (the main reason it exists), to try a new
version beside the installed one, to run the command line on a workstation (`doctor`, `replay`,
`user`), and on servers that can't take packages. **Don't** use it as the way to run production
when a package will do: the packages set up the service, its user, its sandbox and its folders,
and upgrade in place with no connection refused.

| File | What |
|---|---|
| `ductus` (`ductus.exe`) | The engine and its command line; the web UI is inside it. |
| `typescript/` | TypeScript 7's compiler (`tsc`, a native program, and the `lib.*.d.ts` files it reads), Apache-2.0: what `ductus validate`, and so `upgrade --check` and the deploy gate, type-check interface code with. `ductus` finds it beside itself: keep the two together ([nuance](../nuances/upgrades.md#the-typescript-folder-goes-wherever-the-program-goes-level-1)). About 27 MB. |
| `LICENSE` | Apache-2.0. The official build's archive also holds `LICENSE-OFFICIAL`, the license of its paid features. |
| `README.md` | What this page says, in short. |
| `ductus.service`, `ductus.env` (Linux only) | The systemd unit and settings file the packages install, as samples. |

## Before an upgrade

Run the **new** version's program against the database and project your engines use now,
before the change window:

```sh
tar xzf ductus-0.9.1-linux-x64.tar.gz && cd ductus-0.9.1
./ductus upgrade --check --env-file /etc/ductus/ductus.env --root /var/lib/ductus/project
```

```powershell
Expand-Archive ductus-0.9.1-windows-x64.zip -DestinationPath C:\Temp     # makes C:\Temp\ductus-0.9.1
C:\Temp\ductus-0.9.1\ductus.exe upgrade --check --env-file C:\ProgramData\Ductus\ductus.env --root C:\ProgramData\Ductus\project
```

It reads only, changing nothing in the database or the project, and says what the new version's
first start would do: the database changes it makes (and how big the tables they work through
are now), which engines run on the database and on which versions, whether the project
validates and passes its tests with the new version, and which settings it deprecates. It exits
1 on anything that would refuse the start or fail the project; `--json` gives one document to
attach to a change ticket ([nuance](../nuances/upgrades.md#run-ductus-upgrade---check-with-the-new-version-before-every-upgrade-level-1)).

A read-only database login is enough, and safer for a program you're trying out:

```sql
CREATE ROLE ductus_check LOGIN PASSWORD '…';
GRANT pg_read_all_data TO ductus_check;
```

Then `DUCTUS_DATABASE_URL=postgres://ductus_check:…@db1.hospital.org/ductus?sslmode=verify-full`
in place of `--env-file` (keep `--env prod` and the secrets key, which the check needs to read
the project as the engine does). The same login suits `ductus replay`, which runs a day's
traffic through the new version and compares
([nuance](../nuances/upgrades.md#ductus-replay-shows-what-a-change-would-do-to-real-traffic-before-you-make-it-level-1)).

## Installing from the archive

Prefer the packages. Without them, on Linux, the archive's samples give the same setup by hand:

```sh
sudo install -m 0755 ductus /usr/bin/ductus
sudo install -d /usr/lib/ductus && sudo cp -r typescript /usr/lib/ductus/   # ductus finds it there from /usr/bin
sudo useradd --system --home-dir /var/lib/ductus --create-home --shell /usr/sbin/nologin ductus
sudo install -d -m 0755 /etc/ductus
sudo install -m 0640 -g ductus ductus.env /etc/ductus/ductus.env   # then edit it
sudo install -m 0644 ductus.service /usr/lib/systemd/system/ductus.service
sudo systemctl daemon-reload && sudo systemctl enable --now ductus
```

Everything on [Linux packages](linux.md) from "What the package installs" on then applies,
except that upgrades are yours: replace `/usr/bin/ductus` and `/usr/lib/ductus/typescript` and run `sudo systemctl reload ductus`
(the handover, as the package does). On Windows, the `.zip` has no service setup: use the MSI
for a service; `ductus.exe` from the zip is for the command line and for trying a version.

The program needs glibc 2.34 or later on Linux (RHEL 9 and its rebuilds, Ubuntu 22.04, Debian 12
and later), and 64-bit Windows.
