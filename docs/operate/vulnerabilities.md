# When a vulnerability is announced

A library is in the news, or your scanner flags Ductus. This page answers, in order: does my engine
have it, what do I do today, and how do I get the fix before there's a release with it.

**To report one** you found in Ductus, don't use this page: see
[`SECURITY.md`](https://github.com/thorst/ductus/blob/main/SECURITY.md), privately, never in a
public issue.

## Do this, in this order

1. **Look for an advisory**: [the project's advisories](https://github.com/thorst/ductus/security/advisories)
   say whether you're affected and which setting avoids it. To be mailed about new ones, choose
   **Watch > Custom > Security alerts** on the repository.
2. **No advisory yet?** [Check which version your engine has](#is-my-engine-affected).
3. **Close the door** while you decide. Nearly everything that can be done to an engine needs a
   connection to it: [`allow:`](../nuances/allow.md#its-defence-in-depth-next-to-the-firewall-level-2)
   on the source and the API, or the firewall.
4. **Upgrade** when a release has the fix ([upgrade](../upgrade.md)). That's the normal answer.
5. **Can't wait for the release?** [Patch it yourself](#patch-it-yourself).

## Is my engine affected?

Find the version of the library your engine was built with, and compare it with the advisory's
"patched" version. Here for `serde_json`, which RUSTSEC-2026-0650 says is fixed in 1.0.157.

**Any release**: look in its SBOM, from the [release page](../install/download.md#the-sboms-every-library-inside):

```text
$ grep -oE 'pkg:cargo/serde_json@[0-9.]+' ductus-0.8.0-linux-x64.cdx.json | sort -u
pkg:cargo/serde_json@1.0.151
```

1.0.151 is older than 1.0.157, so 0.8.0 has the vulnerable version.

**The program on your server**, from 0.9.0: it carries the list inside, so
[Grype](https://github.com/anchore/grype), Trivy or Syft can read it without an SBOM. This also
works on a build you made yourself:

```text
$ grype /usr/bin/ductus --quiet -o cyclonedx-json | grep -oE 'pkg:cargo/serde_json@[0-9.]+' | sort -u
pkg:cargo/serde_json@1.0.157
```

Before 0.9.0 a scanner finds no libraries in the program and reports no vulnerabilities, which
means nothing: use the SBOM.

- **A scanner that says nothing isn't an answer in the first days.** The day after RUSTSEC-2026-0650
  was published, Grype knew 0.8.0's older advisories and not that one. Compare the version yourself.
- **Having the version isn't being affected.** Many advisories are about a function Ductus never
  calls. The ones looked at and found harmless are in
  [`deny.toml`](https://github.com/thorst/ductus/blob/main/deny.toml) and
  [`.grype.yaml`](https://github.com/thorst/ductus/blob/main/.grype.yaml), each with the reason. If
  it isn't there and no advisory mentions it, ask: admin@getductus.com.
- **Postgres, the operating system and Docker's base image** aren't in this list. They're patched
  the way you patch any server; for the container, pull or build a newer image (a build takes the
  security fixes Debian has published by then, even before Debian's own base image has them).

## Patch it yourself

Build the version you run, with only the fixed library changed.

**When:** the advisory reaches you, no setting or firewall rule closes it, and the release with the
fix isn't out. **When not:** a release has the fix (install that: it was tested, and it's signed),
or the fix needs a new *major* version of the library (`0.11` to `0.12`, or `1` to `2`): Ductus's own
code may have to change, so ask.

You need a machine with Docker, Git and internet access, not the server itself. This makes 0.8.0 with
`serde_json` 1.0.157:

```sh
git clone --branch v0.8.0 --depth 1 https://github.com/thorst/ductus && cd ductus
sed -i 's/^version = "0.8.0"/version = "0.8.0+site.1"/' Cargo.toml
docker run --rm -v "$PWD":/src -w /src rust:1 cargo update -p serde_json --precise 1.0.157
docker build --target packages --build-arg VERSION=0.8.0+site.1 --output dist .
```

1. **Your version, not `main`**: `main` has unreleased changes.
2. **`+site.1` marks it as yours**, in `ductus --version`, the console and the audit log. It sorts
   after 0.8.0 and before 0.8.1, so the next release installs over it as usual.
3. **`cargo update`** changes the one library in `Cargo.lock`. "Failed to select a version" means
   another library holds it back: stop here and ask.
4. **The build** makes the `.deb`, the `.rpm` and the portable archive in `dist/`.

What it printed (trimmed), on a laptop's WSL that had built Ductus before, 7 minutes in all; the
first time, allow half an hour:

```text
    Updating ductus v0.8.0 (/src/crates/ductus-cli) -> v0.8.0+site.1
    …
    Updating serde_json v1.0.151 -> v1.0.157
$ ls dist
ductus-0.8.0+site.1-1.x86_64.rpm  ductus-0.8.0+site.1-linux-x64.tar.gz  ductus_0.8.0+site.1_amd64.deb
$ tar -xzf dist/ductus-0.8.0+site.1-linux-x64.tar.gz && ductus-0.8.0+site.1/ductus --version
ductus 0.8.0+site.1
```

For the container image, build without `--target packages` and `--output`:
`docker build -t ductus:0.8.0-site.1 .`. On arm64, run the same commands on an arm64 machine. On
Windows, build the program with `cargo build --release -p ductus -p ductus-service` and the installer with
`packaging/windows/build.ps1`
([packaging](https://github.com/thorst/ductus/blob/main/packaging/README.md)).

**Then check it and install it** like any upgrade:

1. `git diff Cargo.lock`: the library you meant is there at its new version. A few other lines can
   change with it (which `windows-sys` a library uses, say).
2. [`ductus upgrade --check`](../upgrade.md#ductus-upgrade---check) from the new archive, against your
   project: it runs your interfaces' tests with the new program.
3. Install it on the test server, send some traffic, then in production. On Linux the
   [handover](../upgrade.md#linux-packages-the-handover) refuses no connection. Going back is
   installing the release's package again.

**What you give up:** your build has no attestation and didn't go through the project's tests. Write
down what you built and why, and replace it with the release when it's out.

## What an advisory says

Each one on the [advisories page](https://github.com/thorst/ductus/security/advisories) answers the
same questions: what someone can do and from where; which versions and which configuration are
affected, and who isn't; the setting that avoids it until you upgrade; the release that fixes it; and
what it would have left in your logs. Severity is by [the scale](security.md#the-audit) the project
decided on before its audit. An advisory comes out with the release that fixes it, not before.

## How fast

The project checks every library on every push, and the latest release's every day
([the automatic checks](security.md#the-automatic-checks)). The aim is to know within a day whether
Ductus is affected, and, for a high or critical one that is, to have the fix in a release as soon as
it's tested. It's one person's best effort before 1.0, not a contract.

A drill on a real one, 7 December 2026: RUSTSEC-2026-0650 was published on the 6th. From the check
failing on the project's side, it took 5 minutes to show that it reached Ductus, and 10 to have a fix
with a test that fails without it. Patching 0.8.0 by the commands above took 7 minutes, and the
message that stopped 0.8.0's engine no longer did. What a release adds is its tests: 45 minutes to 2
hours of CI.
