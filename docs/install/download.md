# Downloading and checking a release

Every release is on GitHub: [github.com/thorst/ductus/releases](https://github.com/thorst/ductus/releases).
Each one holds the packages for every way to install, the docs for that version as a download,
lists of every library inside (SBOMs), and what you need to check that a file is the one the
project built: its SHA-256 checksum and GitHub's record of the build (an attestation).

**Check before you install**, every time: a file downloaded through a proxy, a mirror or a
colleague's share could have been changed on the way, and the Windows installer isn't
code-signed, so nothing else tells you it's genuine. **You can skip it** for the
[`ductus dev`](dev.md) laptop setup built from source, where nothing was downloaded.

> **Pre-releases until v1.0.** Every release before 1.0 is marked pre-release: for trying,
> testing and pilots, not production. Settings can change between releases; the
> [upgrade](../upgrade.md) page and `ductus upgrade --check` say what each one changes.

## Which file

| File | For | Page |
|---|---|---|
| `ductus_0.9.0_amd64.deb` | Ubuntu 22.04 and later, Debian 12 and later | [Linux packages](linux.md) |
| `ductus-0.9.0-1.x86_64.rpm` | RHEL, Rocky, Alma 9 | [Linux packages](linux.md) |
| `ductus_0.9.0_arm64.deb`, `ductus-0.9.0-1.aarch64.rpm` | The same, on 64-bit ARM (Graviton, Ampere, Cobalt) | [Linux packages](linux.md) |
| `ductus-0.9.0-x64.msi` | Windows Server, Windows 11 | [Windows installer](windows.md) |
| `ductus-0.9.0-linux-x64.tar.gz`, `ductus-0.9.0-linux-arm64.tar.gz`, `ductus-0.9.0-windows-x64.zip` | The program alone: checking an upgrade before installing it, servers without the packages | [The portable archive](archive.md) |
| `ductus-postgres-setup.sh`, `ductus-postgres-18.7.2-x64.msi` | A Postgres for the engine on Linux (a setup script over your distribution's packages) or Windows (an installer with its own version: Postgres's, then its build), optional | [Postgres with Ductus](postgres-with-ductus.md) |
| `ductus-0.9.0.vsix` | The VS Code extension of this version | [In VS Code](../write/vscode.md#install) |
| `ductus-1.0.0-image-linux-x64.tar.gz`, `ductus-1.0.0-image-linux-arm64.tar.gz` (from 1.0) | The container image as a file, for servers that can't reach a registry | [Docker](docker.md#without-a-registry) |
| `ductus-docs-0.9.0.zip` | These docs, as they are for this version, to read offline | [The docs as a download](#the-docs-as-a-download) |
| `ductus-0.9.0-linux-x64.cdx.json`, `ductus-0.9.0-linux-arm64.cdx.json`, `ductus-0.9.0-windows-x64.cdx.json`, `ductus-0.9.0-web-ui.cdx.json` | Your security team: every library in each build | [The SBOMs](#the-sboms-every-library-inside) |
| `SHA256SUMS` | Checking any of the files above | [Below](#check-the-checksum) |

Not sure which machine a Linux server is? `uname -m` prints `x86_64` (take `amd64`, `x86_64`,
`x64`) or `aarch64` (take `arm64`, `aarch64`). A package for the other kind refuses to install
(`package architecture (arm64) does not match system (amd64)`), and the archive's program
doesn't start (`cannot execute binary file: Exec format error`).

Every file comes from the same CI run, on the tagged commit, and only after every test and demo
passed on it: the Rust tests on Linux (x64 and arm64) and Windows, the end-to-end demos, the
packages installed, upgraded and removed under real systemd (on both kinds of Linux machine), the
MSI installed, upgraded and removed as a service. Each Linux build is made on a machine of its
own kind, never emulated. Nothing is built by hand.

## Which edition the files are

From 1.2, a release's files are the **official build**: the engine in this repository at the tag,
with the paid features built in from the private `ductus-enterprise` repository at the same tag
([Editions and license files](../operate/license.md)). One download for everyone: everything that
isn't paid runs without a license file, exactly as the community edition does, and a paid feature
is turned on by installing a file, never by reinstalling.

- **What tells you which one you have:** the first line of `ductus license` (`edition:
  enterprise` for the official build), and `LICENSE-OFFICIAL` beside `LICENSE` in each file (the
  archive's folder, `/usr/share/doc/ductus/` from the packages, `C:\Program Files\Ductus\` from
  the installer). The release's notes say it too.
- **Every file is the same edition.** The release job refuses a release whose files mix the two.
- **The community edition** (Apache-2.0, nothing paid) isn't a download: build it from the tag's
  source (the [Dockerfile](https://github.com/thorst/ductus/blob/main/Dockerfile) builds it by
  default). A release built without the private repository (a fork's) is the community edition's.
- **What the attestation covers** ([below](#check-who-built-it-the-attestation)): that this
  repository's release workflow built the file from its tagged commit. It names that commit, not
  the private repository's, whose code isn't public.

## Check the checksum

`SHA256SUMS` lists every file of the release with its SHA-256. Download it beside the files you
took, and check them.

On Linux, in the folder with the downloads (`--ignore-missing` skips the files you didn't
download):

```sh
sha256sum --check --ignore-missing SHA256SUMS
```

Each file says `OK`. Anything else (`FAILED`, `No such file`) means the file isn't the one the
release holds: download it again from the release page, and don't install it. On v0.9.0, with
only the `.deb` downloaded beside `SHA256SUMS`, then the same file with one byte added to it:

```text
$ sha256sum --check --ignore-missing SHA256SUMS
ductus_0.9.0_amd64.deb: OK
$ sha256sum --check --ignore-missing SHA256SUMS
ductus_0.9.0_amd64.deb: FAILED
sha256sum: WARNING: 1 computed checksum did NOT match
sha256sum: SHA256SUMS: no file was verified
```

The second exits 1, so a script can stop on it. (A pre-release's `.deb` and `.rpm` are named with
a dot where the version has `-`, as in `ductus_1.0.0.rc.2_amd64.deb`; inside, the package's version
is `1.0.0~rc.2`, Debian's and RPM's way of saying "sorts before 1.0.0", so `apt` and `dnf` upgrade
it to the release. Up to 1.0.0-rc.2, `SHA256SUMS` named these files with the `~`, which the release
page doesn't: rename the file you downloaded to that name, or compare hashes as on Windows below.)

On Windows, in PowerShell, the hash of the file, then the line `SHA256SUMS` has for it:

```powershell
(Get-FileHash .\ductus-0.9.0-x64.msi -Algorithm SHA256).Hash
Select-String ductus-0.9.0-x64.msi .\SHA256SUMS
```

The two must be the same 64 characters (`Get-FileHash` writes them in capitals, `SHA256SUMS` in
small letters: the case doesn't matter). On v0.9.0's MSI:

```text
PS> (Get-FileHash .\ductus-0.9.0-x64.msi -Algorithm SHA256).Hash
DAD9644251A6AB514472E530BCAC3A7F11841A8519C91E3B163F7055E67D4958
PS> Select-String ductus-0.9.0-x64.msi .\SHA256SUMS

SHA256SUMS:10:dad9644251a6ab514472e530bcac3a7f11841a8519c91e3b163f7055e67d4958  ductus-0.9.0-x64.msi
```

## Check who built it: the attestation

A checksum proves the file matches `SHA256SUMS`; it doesn't prove who wrote `SHA256SUMS`.
Every file of a release, `SHA256SUMS` included, is also **attested** by GitHub: a signed record,
made by the release job as it built the file, that names the repository, the workflow and the
exact commit. GitHub signs it through [Sigstore](https://www.sigstore.dev/)'s public log, so the
record can't be changed afterwards, even by the project.

Check one with the [GitHub CLI](https://cli.github.com/), signed in with any GitHub account
(`gh auth login`):

```sh
gh attestation verify ductus_0.9.0_amd64.deb -R thorst/ductus
```

It looks up the file's SHA-256 in GitHub's record of attestations, checks the signature, and
checks the attestation was made by a workflow of `thorst/ductus`. On v0.9.0's `.deb` (gh 2.87.3):

```text
$ gh attestation verify ductus_0.9.0_amd64.deb -R thorst/ductus
Loaded digest sha256:1c42d4c10b2e1929d3a2a02f3d7e1460cd9e330479d5d9fade7af4374b3e198c for file://ductus_0.9.0_amd64.deb
Loaded 1 attestation from GitHub API

The following policy criteria will be enforced:
- Predicate type must match:................ https://slsa.dev/provenance/v1
- Source Repository Owner URI must match:... https://github.com/thorst
- Source Repository URI must match:......... https://github.com/thorst/ductus
- Subject Alternative Name must match regex: (?i)^https://github.com/thorst/ductus/
- OIDC Issuer must match:................... https://token.actions.githubusercontent.com

✓ Verification succeeded!

The following 1 attestation matched the policy criteria

- Attestation #1
  - Build repo:..... thorst/ductus
  - Build workflow:. .github/workflows/ci.yml@refs/tags/v0.9.0
  - Signer repo:.... thorst/ductus
  - Signer workflow: .github/workflows/ci.yml@refs/tags/v0.9.0
```

**What to look for:** `✓ Verification succeeded!`, and a build workflow that names the release's
own tag (`@refs/tags/v0.9.0` for 0.9.0): the file was built by the project's CI from that tag,
not from a branch or someone's fork. The `Loaded digest` line's checksum is the same as the
file's line in `SHA256SUMS`.

On Windows it's the same command (`gh` installs with `winget install GitHub.cli`), and the same
output for the MSI, with its own checksum:

```text
PS> gh attestation verify ductus-0.9.0-x64.msi -R thorst/ductus
Loaded digest sha256:dad9644251a6ab514472e530bcac3a7f11841a8519c91e3b163f7055e67d4958 for file://ductus-0.9.0-x64.msi
Loaded 1 attestation from GitHub API
...
✓ Verification succeeded!
...
  - Build workflow:. .github/workflows/ci.yml@refs/tags/v0.9.0
```

The Windows files carry no code signature, so this is the check that says who made them
([nuance](../nuances/windows.md#the-windows-files-arent-signed-smartscreen-says-unknown-publisher-level-1)).

**When it fails**, it says so and exits 1. A file changed on the way (here the `.deb` with one
byte added) has a checksum GitHub has no attestation for:

```text
$ gh attestation verify ductus_0.9.0_amd64.deb -R thorst/ductus
Loaded digest sha256:4033ad7ac81b2aa757e0a749d523f02bf6f0bb9db869d832b86dd003d6772329 for file://ductus_0.9.0_amd64.deb
✗ Loading attestations from GitHub API failed

Error: HTTP 404: Not Found (https://api.github.com/repos/thorst/ductus/attestations/sha256:4033ad7ac81b2aa757e0a749d523f02bf6f0bb9db869d832b86dd003d6772329?per_page=30&predicate_type=https://slsa.dev/provenance/v1)
```

The "404" is the point: no attestation exists for a file with that content. Don't install it;
download it again from the release page. The same happens for a file from another repository.

**In a script, check the exit code, not the text:** `gh` writes this report only to a terminal.
Run from a script, a pipe or a CI job, it prints nothing at all and exits 0 (verified) or 1 (not):
`gh attestation verify ductus_0.9.0_amd64.deb -R thorst/ductus || exit 1`. Add `--format json`
for the details as JSON.

**The container image** has an attestation of its own:
`gh attestation verify oci://ghcr.io/thorst/ductus:1.0.0 -R thorst/ductus`. Its workflow is
`image.yml`, which pushes the release's own image files when the release is published.

**When to use which:** the checksum always (it needs nothing but the system's own tools); the
attestation once per release on the machine you download on, before the file is copied to
servers, or wherever your security policy asks for proof of origin.

## The SBOMs: every library inside

A Software Bill of Materials lists every library a program is made of, with its version and
license, in a format tools read: these are [CycloneDX](https://cyclonedx.org/) 1.5 JSON, the
format Dependency-Track, Microsoft Defender and most scanners import.

| File | Lists |
|---|---|
| `ductus-0.9.0-linux-x64.cdx.json` | Every Rust crate compiled into the Linux binary (the .deb, .rpm and .tar.gz hold the same one) |
| `ductus-0.9.0-linux-arm64.cdx.json` | The same for the arm64 Linux binary (from 0.8.0): x64's crates less two used only on x86 (`core_detect`, `curve25519-dalek-derive`) |
| `ductus-0.9.0-windows-x64.cdx.json` | The same for `ductus.exe` (the .msi and .zip): a few crates differ by platform |
| `ductus-0.9.0-web-ui.cdx.json` | The web UI's npm packages (the UI is built into both binaries) |

On v0.9.0: 697 crates in the x64 Linux binary's, 695 in the arm64 one's, 705 in the Windows
one's, 96 npm packages in the web UI's; about 900 KB each, 100 KB for the web UI's. They leave out the tools used only while building (code generators, the build scripts' own
libraries): those aren't in the program you run. The same lists, for reading, with the notable
libraries first (V8, TypeScript, rustls, sqlx, tokio), are on
[Libraries and versions](../reference/libraries.md); that page also counts build-time crates, so
its numbers are a little higher. Use the SBOMs when your security team asks "what's in it", or to
be told when a library in it has a published vulnerability. The project checks the latest
release's libraries every day itself ([the automatic checks](../operate/security.md#the-automatic-checks)).

From 0.9.0 the program carries its crate list inside too, so a scanner can read an installed
`ductus` with no SBOM at hand ([is my engine affected?](../operate/vulnerabilities.md#is-my-engine-affected)).

## The docs as a download

`ductus-docs-0.9.0.zip` is this site as it is for that version: unzip it anywhere, open
`ductus-docs-0.9.0/index.html` in a browser. Every page says the version in its title. It's
about 4.7 MB (4,673,542 bytes for 0.9.0). It's for:

- **A server room or network without internet access**: the docs are with the download, nothing
  is fetched from anywhere.
- **The version you run, not the newest**: docs.getductus.com describes the latest release; the
  zip describes the one you installed, and stays that way.

Search works from the unzipped folder (opened as `file://`): it's mdBook's own search, which
loads its index from the folder. The site's search (Pagefind) needs a web server, so the zip
doesn't have it. **Don't** put the zip's folder on a web server as your copy of the site: it
works, but people then read an old version's docs as current; link to docs.getductus.com instead.

## Between releases: development builds

Every push to `main` also builds the packages, the archives and the installer in CI as
development builds of what comes next (versions like `1.0.0-dev.2`, kept 90 days as the run's
artifacts `linux-packages`, `linux-packages-arm64` and `windows-installer`; no checksums, attestations or SBOMs), and
[the packages](linux.md) and [the installer](windows.md) can be built from a clone of the
repository. They are for testing the project itself: use a release for anything else.
