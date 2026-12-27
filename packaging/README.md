# Packaging

How Ductus is installed: a container image, Linux packages with a systemd service, and a Windows
MSI with a Windows service. Every one is a development build until v1.0.

The engine is one binary (`ductus`, the web UI inside it), with TypeScript 7's compiler in a
`typescript` folder beside it (`tsc` and its `lib.*.d.ts`, ~27 MB, ~10 MB compressed: what
`ductus validate` and the deploy gate type-check with; `run` doesn't need it), plus PostgreSQL,
which is never bundled: it's the DBA's, on the same server or another, and so are its backups (pgBackRest or WAL
archiving). Everything the engine maintains (partitions, retention, cleanup) runs inside it: no
cron jobs.

Settings come from environment variables, the same everywhere:

| Variable | What |
|---|---|
| `DUCTUS_DATABASE_URL` | `postgres://user:password@host/database`; the engine creates its tables on first start. There is no default: without it `ductus run` says so |
| `DUCTUS_PROJECT` | the project folder (`interfaces/`, `ductus.yaml`, `environments/`), usually a Git clone |
| `DUCTUS_ENV` | which environment's variables and secrets to use (`dev`, `prod`, ...) |
| `DUCTUS_SECRET_KEY` | opens `secrets/<env>.json` |
| `DUCTUS_API_LISTEN` | the REST API and web UI (`127.0.0.1:7700` by default) |
| `DUCTUS_STOP_TIMEOUT` | how long a stop may take to finish the messages in hand (30 s) |

## Local development without a database

`ductus dev` runs a project with a Postgres of its own: nothing to install, nothing to configure.
The first run downloads Postgres 18.6 once per user (about 30 MB, Maven Central); the cluster
lives in `<project>/.ductus/postgres` (`ductus init` gitignores it), keeps its port between runs
and prints its URL, so any SQL tool can look inside. It stops with the engine. Without internet
access, point `DUCTUS_POSTGRES_DIR` at an unpacked copy of the binaries. `--reset` starts over.
It is for development: production uses the DBA's Postgres through `DUCTUS_DATABASE_URL`.

## Stopping and upgrading

A stop (SIGTERM from systemd or Docker, Ctrl-C, or `ductus drain --stop`) is clean: no new
messages, the ones in hand finished and saved, exit code 0 (`docs/nuances/delivery.md`, "Stopping the
engine"). Service managers are set to wait longer than the engine's own limit, so they never
cut a stop short.

An upgrade replaces the binary; on Linux the package then hands the running engine over to it
(`systemctl reload ductus`: the new version starts beside the old one on the same listening
sockets and takes over once it's ready, so receiving never stops and sending pauses for a moment;
a new version that can't start leaves the old one running). Windows restarts the service. The new
version updates the database at startup; updates only ever add (expand-only migrations), so the
previous version still runs on the updated database: rolling back is installing the previous
package (on Windows, uninstall first: the MSI refuses to install an older version over a newer one). On Linux a restart or a crash refuses no connection either: systemd keeps the listening
sockets for the next start (below). The same reload deploys project changes.

Before upgrading, run the new version's `ductus upgrade --check` from its portable archive (below):
it reads the database and the project, changes nothing, and says what the new version's first
start would do (migrations, and how big the tables they work through are), which engines run on
the database and on which versions, whether the project validates and passes its tests with the
new version, and which settings it deprecates. Exit 1 on anything that would refuse the start.

## Portable archive

`ductus-<version>-linux-x64.tar.gz` and `-linux-arm64.tar.gz` (the binary, `typescript/`, `LICENSE` (and the official build's `LICENSE-OFFICIAL`), the unit and
`ductus.env` as samples) and `ductus-<version>-windows-x64.zip` (`ductus.exe`, `typescript\`,
`LICENSE`): the program without an installer,
for `upgrade --check` before installing and for servers that can't use the packages. Its
`README.md` is `packaging/archive/README.md`. The `.tar.gz` comes out of the same Dockerfile build
as the packages (`--target packages`); the zip from `packaging/windows/archive.ps1 -Binary
ductus.exe -TypeScript <dir> -Version 0.6.0-dev.20261028` (`<dir>`: `bash scripts/dev/tsc.sh
win32-x64 <dir>`). CI builds both, runs each one's `upgrade --check`
(`demo-packages.sh`, the `windows` job) and keeps them as artifacts; releases attach them
(below).

## The official build

The official binary (decisions.md "Repository split") is this engine with the paid
implementations registered, built in the private `ductus-enterprise` repo. Its Linux files come
out of **this Dockerfile**, so they are made exactly as the community edition's: the workspace is
a second build context, which replaces the Dockerfile's empty `enterprise` stage, and the engine
stage then builds that workspace's `ductus` instead (the core beside it at `/work/ductus`,
`/work/ductus-1.2` and `/work/ductus-1.3`, the names its `Cargo.toml` may use):

```sh
docker build --target packages --build-arg VERSION=1.2.0 --output dist \
  --build-context enterprise=../ductus-enterprise --build-arg LICENSE=LicenseRef-Ductus-Enterprise .
```

- **`LICENSE` is checked against the edition built**: an official build left at the default
  `Apache-2.0` stops ("the official build isn't Apache-2.0"), and so does the community edition
  given another one. It goes in the image's `org.opencontainers.image.licenses` label and the
  .rpm's License; the files carry `LICENSE-OFFICIAL` beside `LICENSE` (`/usr/share/doc/ductus/`, the
  archive's top folder).
- **Without the context nothing changes**: the stage is `FROM scratch`, copied in as nothing, and
  the community edition is built as before.
- **Its CI** (the enterprise repo's `ci.yml` and `scripts/official-build.sh`) builds them on each
  push there, checks the license, files and `ductus license` (`edition: enterprise`), runs
  `scripts/demo-docker.sh` and `scripts/dev/scan-image.sh` on its image, and keeps the files 3 days.
  Linux x64 only for now (a private repo's minutes count; arm64 and Windows runners cost extra).

## Releases

A release is made by CI from a tag, never by hand: `.github/workflows/ci.yml`'s `release` job,
which runs only after every other job passed on the tagged commit.

1. Set `[workspace.package] version` in `Cargo.toml` to the release (`0.6.0`), build once so
   `Cargo.lock` follows, commit, push, wait for CI to be green.
2. Try the release job first: `gh workflow run ci.yml -f dry_run=true`. It builds everything with
   version `0.0.0-dryrun.<run>` (the run's checkout says that version, so the binary does too) and
   keeps what the release would hold as the run's `release` artifact, with the notes. Nothing is
   tagged, released or attested.
3. Tag the commit (`git tag -a v0.6.0 -m "..."`) and push the tag. **Pushing the tag is the public
   step**: the job attests every file through Sigstore's public transparency log as it runs. A tag
   that doesn't match `Cargo.toml` fails the run at its first step
   (`scripts/dev/release-version.sh`).
4. The job makes a **draft release** (a pre-release before 1.0 and for an `-rc`) with the files, what's
   new, `packaging/release-notes.md` (`@VERSION@` filled in) and the libraries changed since the
   release before (`scripts/dev/dependency-diff.py`). Read it on GitHub, then publish it
   (`gh release edit v0.6.0 --draft=false`). Publishing pushes the container image (below).
5. A minor's first release (`v1.0.0`) starts its patch branch and its docs branch, from the tag:
   `git push origin v1.0.0^{commit}:refs/heads/v1.0.x` and `...:refs/heads/docs-1.0`, then
   swaps the github-pages environment's branch rule to `docs-1.0` (docs.yml's `pages` job says
   how). The site keeps the minor before at `/X.Y/` (`docs-versions.sh`), and that minor gets
   security fixes for 90 days more (`SECURITY.md`): give the date in the release notes.
6. Set `main` to the next development version (`0.7.0-dev`).

What the release holds, and the checks each file passes before it's attached (each package opened
for its version, the docs zip's links, the SBOMs, `SHA256SUMS`): `scripts/dev/release-files.sh`.
The tools a rebuild must find again are pinned: Rust in `rust-toolchain.toml` (CI, the Dockerfile
and every developer's cargo), nfpm by version and digest in the Dockerfile, WiX by version in CI,
mdBook/lychee/Pagefind in `scripts/dev/docs-tools.sh`, cargo-cyclonedx in
`scripts/dev/release-tools.sh`; TypeScript's `tsc`, which every package ships, by version and
SHA-256 per platform in `scripts/dev/tsc.sh`. Each is bumped on purpose, in a commit of its own.

### A patch release

For a fix that can't wait for the next minor, on a supported version (`SECURITY.md`). Aim: published
within a day of an advisory.

1. Fix it on `main` first, with its test. Then on each supported minor's patch branch (the
   newest; the one before, during its 90 days: `supported-releases.sh` names them): `git switch v1.0.x`,
   `git cherry-pick -x <commit>`. For a library, redo `cargo update -p <crate> --precise <version>`
   there instead: a cherry-picked `Cargo.lock` brings `main`'s other versions with it.
2. Set the version (`1.0.1` in `Cargo.toml`, build once, `editors/vscode/package.json` the same),
   write `packaging/whats-new/1.0.1.md`, and run `bash scripts/dev/dependencies.sh`.
3. `bash scripts/dev/patch-branch.sh v1.0.x` says whether it's still a patch: no migration, no change
   to `surface/`. CI's `supply-chain` job refuses the push and the tag otherwise.
   `python3 scripts/dev/dependency-diff.py v1.0.0` shows what the notes will say.
4. Push the branch, wait for CI, then the dry run from it
   (`gh workflow run ci.yml --ref v1.0.x -f dry_run=true`), the tag and the draft, as above.
5. Publish the release, then the advisory, the same day.

### Signing the Windows files

**Optional, and off** (Todd, 2026-12-13): it costs $9.99 a month, and nobody needs it yet. Without the
account a release goes out unsigned and its notes say so; with it, the next release is signed, with
nothing else to change but the docs (grep `code-signed` and `code signature`). Files signed once stay
valid after the account is closed, because they're timestamped. **Turn it on** when a Windows site
can't run unsigned software.

`ductus.exe`, `ductus-service.exe` and both MSIs are signed in CI's `windows` job with Microsoft's
[Artifact Signing](https://learn.microsoft.com/azure/artifact-signing/): the programs before the
installer is built around them, the installers before the demos, so what's tested is what ships.
`packaging/windows/sign.ps1` checks each signature on Windows, and `release-files.sh` checks again what
reached the release. A dry run without the account signs
with a throwaway certificate, so the steps stay tested. A release is signed whole or not at all:
`release-files.sh` refuses a mix.

Setting it up, once (an individual must be in the US or Canada; Basic, $9.99 a month in December 2026,
signs 5,000 files a month):

1. An Azure subscription whose **billing account is of type Individual**, with the legal name and
   address exactly as on a government ID: the publisher's name comes from there.
2. In the portal: register the `Microsoft.CodeSigning` provider, create an Artifact Signing account,
   give yourself the role *Artifact Signing Identity Verifier*, then **Identity validations → Individual → New
   identity → Public**. It needs the ID and a phone with Microsoft Authenticator.
3. When it's *Completed*, create a certificate profile of type **Public Trust** for that identity.
4. An app registration for GitHub, with no secret: add a *federated credential* for GitHub Actions,
   repository `thorst/ductus`, entity **Environment**, name `signing`. Give the app the role *Artifact
   Signing Certificate Profile Signer* on the signing account.
5. In the repository's settings, the environment `signing`, limited to the tags `v*` and the branches
   `main` and `v*.x`, with these variables (none is a secret): `AZURE_CLIENT_ID`, `AZURE_TENANT_ID`,
   `AZURE_SUBSCRIPTION_ID`, `SIGNING_ENDPOINT` (the account's, `https://eus.codesigning.azure.net/`
   for East US), `SIGNING_ACCOUNT`, `SIGNING_PROFILE`.
6. A dry run from `main`: the `windows` job's "How this run signs" says `azure`, and its check names
   you as the signer.

## Container image

```sh
docker build -t ductus:dev .
PROJECT=$PWD/examples/adt-relay docker compose -f packaging/docker/compose.yaml up
```

- Debian 13 slim, the binary at `/usr/local/bin/ductus` (the same one as in the packages),
  TypeScript's compiler at `/usr/local/lib/ductus/typescript`, CA certificates; runs as user `ductus` (uid 10001), never root.
- The project is mounted read-only at `/project`, or built in (`FROM ghcr.io/thorst/ductus:1.0.0`,
  `COPY . /project`).
- The API listens on `0.0.0.0:7700` inside the container; publish it to `127.0.0.1` unless a TLS
  proxy is in front. Publish each interface's listener port.
- `stop_grace_period: 45s` in compose (`docker stop --time 45`): Docker's default 10 s can be
  shorter than a stop needs.
- **Published from 1.0** at `ghcr.io/thorst/ductus` (x64 and arm64) by `.github/workflows/image.yml`
  when a release is published: the two image files the release holds, so nothing is built again.
  Tags: `scripts/dev/image-tags.sh` (`1.0.0`, `1.0`, `1`, never `latest`). After the first push,
  make the package public once: its page → Package settings → Change visibility. If a push
  fails, `gh workflow run image.yml -f tag=v1.0.0` does it again.
- Test: `scripts/demo-docker.sh`.

## Helm chart (Kubernetes)

`packaging/helm/ductus` (1.2.6): the image on Kubernetes, one engine (Recreate) or a cluster of
the official build (a Deployment per entry of `members:`, RollingUpdate with `maxSurge: 1,
maxUnavailable: 0`). The guide is `docs/install/kubernetes.md`.

- **Its version is the engine's**: `Chart.yaml`'s `version` and `appVersion` equal Cargo.toml's
  `[workspace.package] version` (check-helm.sh fails otherwise), so bump them together.
- **`values.schema.json` refuses unknown settings**: a new setting goes in values.yaml, the
  schema, the guide's table, and a check in check-helm.sh.
- **Test**: `scripts/dev/check-helm.sh` (lint, render each mode, refusals; check.sh when helm is
  installed, CI's supply-chain job always) and `scripts/demo-helm.sh` on kind (by hand; with
  `CLUSTER=east` and the official binary for a cluster). Tools: `scripts/dev/k8s-tools.sh`.
- **Published from 1.2** at `oci://ghcr.io/thorst/charts/ductus` by `.github/workflows/image.yml`
  when a release is published, after the image: the release's `ductus-<v>.tgz` (packaged by
  `release-files.sh` with the release's version, in `SHA256SUMS`, attested), checked, pushed and
  pulled back by its digest (`scripts/dev/publish-chart.sh`), then attested in the registry. A dry
  run pushes it to a throwaway registry. After the first push, make the package (`charts/ductus`)
  public once, as for the image. Releases before 1.2 hold no chart: image.yml skips it.

## Linux packages (.deb, .rpm)

```sh
docker build --target packages --build-arg VERSION=0.6.0-dev.20261028 --output dist .
```

Built with [nfpm](https://nfpm.goreleaser.com) from `packaging/linux/nfpm.yaml`. One Dockerfile
builds the binary once, on Rocky Linux 9, for both the packages and the image: it runs where
glibc is 2.34 or later (RHEL 9 and its rebuilds, Ubuntu 22.04, Debian 12 and later). Versions are semver; a development build `0.5.0-dev.20261009`
becomes `0.5.0~dev.20261009`, which sorts before `0.5.0`.

**x64 and arm64 (0.8.8):** the Dockerfile builds for the machine it runs on (Docker's
`TARGETARCH`: `ductus_<v>_amd64.deb`, `ductus-<v>-1.x86_64.rpm`, `…-linux-x64.tar.gz` on x64;
`_arm64.deb`, `.aarch64.rpm`, `-linux-arm64.tar.gz` on arm64). CI builds and tests each on a
runner of its kind (`packaging` and `packaging-arm64`, `test` and `test-arm64` on
`ubuntu-24.04-arm`), never with `--platform` under QEMU: V8 and the engine would build for hours.
V8 comes prebuilt for both (rusty_v8's `aarch64-unknown-linux-gnu` library), and `tsc.sh` pins
TypeScript's `linux-arm64` package as it does the others. The image is built on both too, and published under one multi-arch tag.

| Path | What |
|---|---|
| `/usr/bin/ductus` | the engine and CLI |
| `/usr/lib/ductus/typescript/` | TypeScript 7's `tsc` and its `lib.*.d.ts` (`validate`, the deploy gate) |
| `/usr/lib/systemd/system/ductus.service` | the service (runs as `ductus`, hardened: writes only `/var/lib/ductus`) |
| `/etc/ductus/ductus.env` | settings: root and the `ductus` group only; an upgrade never replaces it |
| `/var/lib/ductus` | the service's home; the project goes in `/var/lib/ductus/project` |
| `/usr/share/doc/ductus/` | the licenses: `LICENSE` (Apache-2.0), and `LICENSE-OFFICIAL` in the official build |

- **Install:** creates the `ductus` user; doesn't start or enable the service (nothing is
  configured yet) and prints the next steps: edit `ductus.env`, clone the project,
  `systemctl enable --now ductus`, `journalctl -u ductus -f`.
- **The service is `Type=notify`:** the engine tells systemd when every interface is up
  (`systemctl start` waits for it; `systemctl status` shows "running N interfaces") and hands it
  each listening socket (`FileDescriptorStoreMax=`). systemd keeps them through a restart or a
  crash and gives them to the next start, so senders wait in the kernel's queue instead of being
  refused (measured: 0 refused, 0.2–0.3 s longest ACK wait for a restart; 5.4 s after a `kill -9`,
  which waits `RestartSec`). A stop, a failed start and a drain close the ports for real. No start
  timeout (`TimeoutStartSec=infinity`): a start migrates first, which can take long.
- **Upgrade:** a running service is handed over to the new version (`systemctl reload`:
  `ExecReload=ductus reload --with-environment`, asking the engine over `/run/ductus/control`; a
  new program on disk is one of the changes it hands over for, a project change alone goes in
  place;
  no connection refused, longest ACK wait 0.06–0.07 s for a reload and 0.17–0.22 s for an upgrade under real systemd 255 and 252); one that can't take over leaves the old version
  running and the install says so. A running version without the handover (before 0.6.6.3) is
  restarted instead; a stopped one stays stopped.
- **Remove:** stops and disables the service; keeps the user, the project and the settings.
- Logs go to the journal (`journalctl -u ductus`).
- Test: `scripts/demo-packages.sh` (systemd in containers: install, configure, a restart with and
  without the socket store and a `kill -9` under traffic, a reload under traffic and one with a
  broken project, upgrade under traffic (a handover), stop, remove;
  Ubuntu 24.04 with systemd 255 and Rocky 9 with 252).

## Windows (MSI and service)

```powershell
msiexec /i ductus-0.5.0-dev.20261012-x64.msi /qn      # silent: GPO, SCCM, Intune
notepad C:\ProgramData\Ductus\ductus.env             # DUCTUS_DATABASE_URL at least
Start-Service Ductus                                   # then Restart-Service after edits
```

Built by `packaging/windows/build.ps1 -Binary ductus.exe -TypeScript <dir> -Version …` (WiX v5: `dotnet tool install --global wix --version 5.0.2`,
then `wix extension add --global WixToolset.Util.wixext/5.0.2`) from a release `ductus.exe`
and the `ductus-service.exe` beside it (`cargo build --release -p ductus -p ductus-service`, MSVC). Unsigned, as a
release's is until there's a signing account (above).

| Path | What |
|---|---|
| `C:\Program Files\Ductus\ductus.exe` | the CLI; the folder is on the system PATH |
| `C:\Program Files\Ductus\engines\<version>-<hash>\ductus.exe` | the same file: the engine the service runs, a folder for each build, named in `HKLM\SOFTWARE\Ductus`, `Engine` |
| `C:\Program Files\Ductus\ductus-service.exe` | the service's launcher (`crates/ductus-service`), with a version of its own: replaced only by a higher one |
| `C:\Program Files\Ductus\typescript\` | TypeScript 7's `tsc.exe` and its `lib.*.d.ts` (`validate`, the deploy gate) |
| `C:\ProgramData\Ductus\ductus.env` | settings (the variables above; `NAME=value` lines): the installer writes a template once and never overwrites it |
| `C:\ProgramData\Ductus\project\` | the project (a Git clone) |
| `C:\ProgramData\Ductus\logs\` | `ductus.<date>.log`, daily, the last 14 kept; `service.log`, the launcher's |
| service `Ductus` | "Ductus Integration Engine", `ductus-service.exe --env-file C:\ProgramData\Ductus\ductus.env`, runs as the virtual account `NT SERVICE\Ductus` (or `SERVICEACCOUNT`), its own SID unrestricted |
| Event Log source `Ductus` | Application log; the text comes from a message table inside `ductus.exe` |

- **Secrets are never installer properties** (they would end up in the install log): the database
  password lives in `ductus.env`. `C:\ProgramData\Ductus` is readable by administrators, SYSTEM and
  the service only; the service has no rights anywhere else. Give it access to what interfaces
  use (a folder a file destination writes to, a share) with `icacls "D:\Out" /grant "NT SERVICE\Ductus:(OI)(CI)M"`.
- **The account:** `NT SERVICE\Ductus` by default. A gMSA: `msiexec /i ductus.msi /qn
  SERVICEACCOUNT=HOSPITAL\svc-ductus$` (no password; upgrades keep it). An account with a password:
  install, then `ductus service account HOSPITAL\svc-ductus --start` (asks for it;
  `--password-stdin` in scripts), and again after an upgrade that had to stop the service (the
  installer keeps the name, leaves the service stopped and says so in the Event Log, event 1005). The installer and the
  command grant "Log on as a service"; the service's own SID is in its token whatever the account
  (`ServiceSidType` unrestricted), so the folder permissions above hold. An upgrade without
  `SERVICEACCOUNT` keeps the account the service has. Rules and Group Policy: `docs/nuances/windows.md`,
  "Windows".
- **Install:** registers the service (automatic start) but doesn't start it: nothing is configured,
  and without a database it would stop at once. After editing `ductus.env`, `Start-Service Ductus`
  (or reboot).
- **Stop:** the service manager's Stop, a Windows shutdown (the service takes preshutdown, 90 s)
  and `ductus drain --stop` all stop cleanly, like SIGTERM on Linux. While starting and stopping
  it reports progress, so a long migration or a stop finishing the messages in hand isn't taken
  for a hang. An engine that crashes is started again by the launcher, its ports kept open; if that gives up,
  Windows restarts the service after a minute, twice, then it waits for a person.
- **Upgrade:** `msiexec /i` of a newer MSI (or another build of the same version: development
  builds replace each other; the installer's version is major.minor.patch) installs the new engine
  beside the running one and has it take over (`ductus service upgraded`, the property `HANDOVER`
  in `ductus.wxs`): the service never stops, and if the new engine can't take over the installer
  rolls back (1603, event 1032). It stops, replaces and starts the service only from 0.9 and
  before, when `ductus-service.exe`'s version changed, or when `SERVICEACCOUNT` names another
  account. A service stopped on purpose stays stopped (a Stop leaves `logs\stopped`, which the
  installer looks for; the next start removes it), as does one whose account needs its password.
  Settings, project and logs are never touched.
  Installing the *same file* again is not an upgrade: Windows Installer only checks the installed
  product, removing and replacing nothing.
- **Uninstall:** removes the service, the program and the Event Log source; keeps `C:\ProgramData\Ductus`.
- `ductus dev` works on Windows too (its own Postgres), from a normal, non-elevated prompt.
- Test: `scripts/demo-windows.ps1 -Msi A -UpgradeMsi B` (elevated; two builds of the installer, so
  each upgrade is a real one; CI's `windows` job runs it on `windows-latest`): silent install,
  service account, SID type and settings, start, health, an MLLP round trip, the Event Log's text,
  clean stop, upgrade over a running install, an upgrade leaving a stopped service stopped, a named
  local account (logon right, process owner, a wrong password refused), an upgrade waiting for its
  password, uninstall, an install with `SERVICEACCOUNT`.
- Building on Windows: Rust (MSVC) and the VS Build Tools' C++ workload are enough (V8 comes
  prebuilt). rusty_v8's build script makes a symlink when the target folder and the cargo
  registry are on different drives, which needs Developer Mode or an elevated shell: keep
  `CARGO_HOME` and `CARGO_TARGET_DIR` on the same drive.
