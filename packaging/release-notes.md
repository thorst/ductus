**A pre-release.** Ductus is in development until v1.0: try it, test it, pilot it, but don't run
production on it yet, and expect settings to change between releases (each change is in the
upgrade notes). No support is offered for pre-releases.

## Which file

| File | For | How |
|---|---|---|
| `ductus_@PACKAGE_VERSION@_amd64.deb` | Ubuntu 22.04+, Debian 12+ | [Linux packages](https://docs.getductus.com/install/linux.html) |
| `ductus-@PACKAGE_VERSION@-1.x86_64.rpm` | RHEL, Rocky, Alma 9 | [Linux packages](https://docs.getductus.com/install/linux.html) |
| `ductus_@PACKAGE_VERSION@_arm64.deb`, `ductus-@PACKAGE_VERSION@-1.aarch64.rpm` | The same on 64-bit ARM (Graviton, Ampere, Cobalt): `uname -m` says `aarch64` | [Linux packages](https://docs.getductus.com/install/linux.html) |
| `ductus-@VERSION@-x64.msi` | Windows Server, Windows 11 | [Windows installer](https://docs.getductus.com/install/windows.html) |
| `ductus-@VERSION@-linux-x64.tar.gz`, `ductus-@VERSION@-linux-arm64.tar.gz`, `ductus-@VERSION@-windows-x64.zip` | Checking an upgrade before installing it (`ductus upgrade --check`); servers without the packages | [The portable archive](https://docs.getductus.com/install/archive.html) |
| `ductus-@VERSION@-image-linux-x64.tar.gz`, `ductus-@VERSION@-image-linux-arm64.tar.gz` | The container image without a registry (`docker load`); with one: `ghcr.io/thorst/ductus:@VERSION@` | [Docker](https://docs.getductus.com/install/docker.html) |
| `ductus-postgres-setup.sh` (Linux), `ductus-postgres-*-x64.msi` (Windows) | A Postgres for the engine where no DBA sets one up: optional, never needed by the engine | [Postgres with Ductus](https://docs.getductus.com/install/postgres-with-ductus.html) |
| `ductus-@VERSION@.vsix` | The VS Code extension of this version: Extensions → … → Install from VSIX… | [In VS Code](https://docs.getductus.com/write/vscode.html#install) |
| `ductus-docs-@VERSION@.zip` | These docs as they are for this version, offline: unzip, open `ductus-docs-@VERSION@/index.html` | |
| `ductus-@VERSION@-linux-x64.cdx.json`, `ductus-@VERSION@-linux-arm64.cdx.json`, `ductus-@VERSION@-windows-x64.cdx.json`, `ductus-@VERSION@-web-ui.cdx.json` | Your security team's tools: every library in each build (CycloneDX SBOMs) | [Libraries and versions](https://github.com/thorst/ductus/blob/v@VERSION@/docs/reference/libraries.md) |
| `SHA256SUMS` | Checking a download | Below |

Every file was built and tested by this repository's CI from the tagged commit: every test, every
demo, the packages under real systemd (x64 and arm64, each built and tested on a machine of its
kind), the MSI installed, upgraded and removed as a service.

## Check a download before installing it

```sh
sha256sum --check --ignore-missing SHA256SUMS
gh attestation verify ductus_@PACKAGE_VERSION@_amd64.deb -R thorst/ductus
```

On Windows, `Get-AuthenticodeSignature ductus-@VERSION@-x64.msi` must say `Valid`: the installers and
programs are signed. SmartScreen can still warn about a version few people have downloaded yet. The
attestation proves GitHub built the file from this repository's tagged source
([how to check each](https://docs.getductus.com/install/download.html)).

## Before upgrading

Run the new version's `ductus upgrade --check` (from the portable archive) against your database
and project first: [Upgrade](https://docs.getductus.com/upgrade.html).
