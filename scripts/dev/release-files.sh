#!/usr/bin/env bash
# What a release holds, made and checked (ci.yml's `release` job, a tag or a dry run):
#
#   bash scripts/dev/release-files.sh VERSION IN OUT
#
#   EDITION=official ENTERPRISE=DIR bash scripts/dev/release-files.sh VERSION IN OUT
#
# EDITION says which build the files must all be: `community` (the default: Apache-2.0, this
# repository alone) or `official` (ci.yml, when the release job has the official workspace:
# scripts/dev/official.sh, its folder in ENTERPRISE). Every archive, the zip and the MSI then hold
# LICENSE-OFFICIAL, or none does: a release is one edition, never half of each. The SBOMs list the
# crates of the binary the edition is (the official workspace's, the core's within it).
#
# IN holds the jobs' artifacts as downloaded (the .deb, .rpm and .tar.gz from `packaging` and
# `packaging-arm64`, the .msi and .zip from `windows`, in any folders). OUT gets the release's
# files, nothing else:
#
#   ductus_<v>_amd64.deb  ductus-<v>-1.x86_64.rpm  ductus-<v>-linux-x64.tar.gz      Linux x64
#   ductus_<v>_arm64.deb  ductus-<v>-1.aarch64.rpm  ductus-<v>-linux-arm64.tar.gz   Linux arm64
#   ductus-<v>-x64.msi  ductus-<v>-windows-x64.zip                                Windows
#   ductus-<v>-image-linux-x64.tar.gz  ductus-<v>-image-linux-arm64.tar.gz        the container image,
#                                  for `docker load`; publishing the release pushes the same (image.yml)
#   ductus-postgres-<pg>-x64.msi  ductus-postgres-setup.sh   Postgres with Ductus (Windows, Linux);
#                                  <pg> is its own version (scripts/dev/pg-windows.sh --version)
#   ductus-<v>.vsix                the VS Code extension, built here from editors/vscode
#   ductus-<v>.tgz                 the Helm chart (packaging/helm/ductus), its version and appVersion
#                                  the release's; publishing the release pushes it (image.yml)
#   ductus-docs-<v>.zip            the docs as a site on disk (mdBook's search works from file://)
#   ductus-<v>-{linux-x64,linux-arm64,windows-x64}.cdx.json  ductus-<v>-web-ui.cdx.json   SBOMs
#   SHA256SUMS                     every file above
#
# (A pre-release's .deb and .rpm are named with a dot, 0.6.1.rc.1 for 0.6.1-rc.1. nfpm writes
# 0.6.1~rc.1, Debian's and RPM's "sorts before", but GitHub turns a ~ in an asset's name into a dot,
# so SHA256SUMS named files the release didn't hold. The version inside keeps the ~.)
# Each package is opened and must say VERSION; the docs zip must open at index.html with every
# link inside it working; SHA256SUMS must verify. Exit 1 with what's wrong. This runs on x64, so
# the arm64 archive's program is checked by its machine type here and by `--version` in
# `packaging-arm64`. Needs helm, dpkg-deb, rpm, file, msiinfo and msiextract (msitools), osslsigncode, unzip, mdBook and lychee
# (docs-tools.sh), cargo-cyclonedx (release-tools.sh), cargo and npm. Takes about a minute, mostly
# the docs build and lychee.
# The extension's id (`<publisher>.<name>`) is pinned to the web UI's links by ui's vscode.test.ts,
# and its version to Cargo.toml's by cli.rs (the_release_version_comes_from_the_tag_or_the_dry_run).
set -euo pipefail
cd "$(dirname "$0")/../.."
export PATH="$HOME/.local/bin:$PATH"
[ $# -eq 3 ] || { echo "usage: release-files.sh VERSION IN OUT" >&2; exit 2; }
version=$1 in=$(realpath "$2") out=$(realpath -m "$3")
edition=${EDITION:-community}
case "$edition" in
  community) ;;
  official) [ -f "${ENTERPRISE:-}/Cargo.toml" ] || { echo "EDITION=official needs ENTERPRISE, the official workspace (scripts/dev/official.sh)" >&2; exit 2; } ;;
  *) echo "EDITION is community or official, not '$edition'" >&2; exit 2 ;;
esac
# edition_is yes|no: LICENSE-OFFICIAL is there, or not, as this edition's files must have it.
edition_is() { if [ "$edition" = official ]; then [ "$1" = yes ]; else [ "$1" = no ]; fi; }
yes_if() { if "$@"; then echo yes; else echo no; fi; }
nfpm=${version/-/\~} # nfpm's spelling of a pre-release (Debian's and RPM's "sorts before")
pkg=${version/-/.}   # the packages' file names: GitHub's spelling of nfpm's (above)
msi=${version%%-*}   # an MSI's ProductVersion: three numbers (packaging/windows/build.ps1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rm -rf "$out" && mkdir -p "$out"
fail=""
check() { # check <what> <condition...>
  local what=$1
  shift
  if eval "$@"; then echo "ok: $what" >&2; else echo "FAILED: $what" >&2; fail+="
  $what"; fi
}

# The packages, found by name wherever the download put them.
take() { # take <name among the artifacts> [<name in OUT>]
  local found
  found=$(find "$in" -type f -name "$1")
  if [ "$(echo "$found" | grep -c .)" != 1 ]; then
    echo "FAILED: one $1 among the artifacts (found: ${found:-none})" >&2
    fail+="
  $1"
    return
  fi
  cp "$found" "$out/${2:-$1}"
}
# Linux by architecture: <deb's> <rpm's> <archive's> names, and what `file` calls its programs.
linux_arches=("amd64 x86_64 x64 x86-64" "arm64 aarch64 arm64 ARM aarch64")
msifile=ductus-$version-x64.msi zip=ductus-$version-windows-x64.zip
for a in "${linux_arches[@]}"; do
  read -r d r t _ <<<"$a"
  take "ductus_${nfpm}_$d.deb" "ductus_${pkg}_$d.deb"
  take "ductus-${nfpm}-1.$r.rpm" "ductus-${pkg}-1.$r.rpm"
  take "ductus-$version-linux-$t.tar.gz"
  take "ductus-$version-image-linux-$t.tar.gz"
done
for f in "$msifile" "$zip"; do take "$f"; done
# Postgres with Ductus (0.8.9): the Windows installer, with a version of its own (Postgres's and
# our build: scripts/dev/pg-windows.sh --version), and the Linux setup script, from the source.
pgversion=$(bash scripts/dev/pg-windows.sh --version)
pgmsi=ductus-postgres-$pgversion-x64.msi
take "$pgmsi"
cp packaging/postgres/ductus-postgres-setup.sh "$out/"
[ -z "$fail" ] || { echo "release files missing:$fail" >&2; exit 1; }

# Each one says the version inside, not only in its name; each Linux one is built for the machine
# its name says (the arm64 job's files must not be x64 ones, or the other way round).
tsc_version=$(sed -n 's/^VERSION=//p' scripts/dev/tsc.sh)
here=$(bash scripts/dev/tsc.sh --arch "$(uname -m)")
for a in "${linux_arches[@]}"; do
  read -r d r t machine <<<"$a"
  deb=ductus_${pkg}_$d.deb rpm=ductus-${pkg}-1.$r.rpm tgz=ductus-$version-linux-$t.tar.gz
  check "$deb is version $nfpm for $d" \
    '[ "$(dpkg-deb -f "$out/$deb" Version)" = "$nfpm" ] && [ "$(dpkg-deb -f "$out/$deb" Architecture)" = "$d" ]'
  check "$rpm is version $nfpm for $r" \
    '[ "$(rpm -qp --qf "%{VERSION} %{ARCH}" "$out/$rpm" 2>/dev/null)" = "$nfpm $r" ]'
  mkdir -p "$work/$t"
  tar -xzf "$out/$tgz" -C "$work/$t"
  bin=$work/$t/ductus-$version
  check "$tgz's ductus and tsc are $machine programs" \
    'file -b "$bin/ductus" | grep -F "$machine" >/dev/null && file -b "$bin/typescript/tsc" | grep -F "$machine" >/dev/null'
  # cargo-auditable's section: what a scanner reads the crates from (docs/operate/vulnerabilities.md).
  check "$tgz's ductus lists its crates" 'grep -aqF .dep-v0 "$bin/ductus"'
  if [ "$t" = "$here" ]; then
    check "$tgz's ductus says $version" '[ "$("$bin/ductus" --version)" = "ductus $version" ]'
    check "$tgz's typescript/tsc is TypeScript $tsc_version" \
      '[ "$("$bin/typescript/tsc" --version)" = "Version $tsc_version" ]'
  fi
  check "$tgz holds the license, the unit and the settings file" \
    '[ -f "$bin/LICENSE" ] && [ -f "$bin/ductus.service" ] && [ -f "$bin/ductus.env" ]'
  check "$tgz is the $edition edition's (LICENSE-OFFICIAL: $(yes_if test -f "$bin/LICENSE-OFFICIAL"))" \
    'edition_is "$(yes_if test -f "$bin/LICENSE-OFFICIAL")"'
  # TypeScript's compiler where ductus looks for it (validate refuses to call a project valid
  # without it), with the lib.*.d.ts it can't run without.
  check "$deb holds /usr/lib/ductus/typescript/tsc and its libs" \
    'dpkg-deb -c "$out/$deb" | grep -E " \./usr/lib/ductus/typescript/(tsc|lib\.es2023\.d\.ts)$" | grep -c . | grep -qx 2'
  check "$rpm holds /usr/lib/ductus/typescript/tsc and its libs" \
    'rpm -qlp "$out/$rpm" 2>/dev/null | grep -E "^/usr/lib/ductus/typescript/(tsc|lib\.es2023\.d\.ts)$" | grep -c . | grep -qx 2'
done
check "$msifile is ProductVersion $msi" \
  '[ "$(msiinfo export "$out/$msifile" Property | tr -d "\r" | sed -n "s/^ProductVersion\t//p")" = "$msi" ]'
check "$pgmsi is ProductVersion $pgversion and holds postgres.exe, psql.exe, pg_basebackup.exe" \
  '[ "$(msiinfo export "$out/$pgmsi" Property | tr -d "\r" | sed -n "s/^ProductVersion\t//p")" = "$pgversion" ] &&
   [ "$(msiinfo export "$out/$pgmsi" File | tr -d "\r" | grep -ciP "[\t|](postgres|psql|pg_basebackup)\.exe\t")" -ge 3 ]' # (SHORT~1.EXE|long.exe); -P: -E has no \t
check "ductus-postgres-setup.sh is a script bash reads" 'bash -n "$out/ductus-postgres-setup.sh"'
check "$zip holds ductus-$version/ductus.exe" 'unzip -Z1 "$out/$zip" | grep -Fx "ductus-$version/ductus.exe" >/dev/null'
zipped() { unzip -Z1 "$out/$zip" | grep -Fx "ductus-$version/$1" >/dev/null; }
check "$zip holds ductus-$version/LICENSE" 'zipped LICENSE'
check "$zip is the $edition edition's (LICENSE-OFFICIAL: $(yes_if zipped LICENSE-OFFICIAL))" 'edition_is "$(yes_if zipped LICENSE-OFFICIAL)"'
check "$zip's ductus.exe lists its crates" 'unzip -p "$out/$zip" "ductus-$version/ductus.exe" | grep -aF .dep-v0 >/dev/null'
check "$zip holds ductus-$version/typescript/tsc.exe and its libs" \
  '[ "$(unzip -Z1 "$out/$zip" | grep -E "^ductus-$version/typescript/(tsc\.exe|lib\.es2023\.d\.ts)$" | grep -c .)" = 2 ]'
check "$msifile installs ductus-service.exe, and ductus.exe twice (the command, the service's engine)" \
  'files=$(msiinfo export "$out/$msifile" File | tr -d "\r" | cut -f1,3) &&
   grep -iP "^DuctusServiceExe\t.*ductus-service\.exe$" <<<"$files" >/dev/null &&
   [ "$(grep -ciP "\t(.*\|)?ductus\.exe$" <<<"$files")" = 2 ]'
check "$msifile installs typescript\\tsc.exe" \
  'msiinfo export "$out/$msifile" File | tr -d "\r" | grep -iE "tsc\.exe" >/dev/null'
# installs ID NAME: ductus.wxs's file ID, under its name (`SHORT~1|long name` or the name alone).
# By ID: TypeScript's folder holds a LICENSE of its own.
installs() { msiinfo export "$out/$msifile" File | tr -d "\r" | cut -f1,3 | grep -E "^$1"$'\t'"(.*\|)?$2\$" >/dev/null; }
check "$msifile installs LICENSE" 'installs LicenseFile LICENSE'
check "$msifile is the $edition edition's (LICENSE-OFFICIAL: $(yes_if installs OfficialLicenseFile LICENSE-OFFICIAL))" \
  'edition_is "$(yes_if installs OfficialLicenseFile LICENSE-OFFICIAL)"'

# Signed (Authenticode), when there's a signing account (the installer is the one asked): then all
# of it, or a release would be half trusted. Without one, none of it. All of it is: both installers, the zip's program and each program of ours the installer
# installs. Windows has checked the signer's chain (ci.yml's `windows` job, sign.ps1); here, that
# what reached the release is that file: it has a signature, its digests match its content and it's
# timestamped, so it stays valid once the certificate (three days long) has ended. Only a dry run may
# carry the test certificate's.
signed() { # signed FILE: yes, or what's wrong, on stderr
  local said current calculated signer
  said=$(osslsigncode verify -in "$1" 2>&1 || true)
  current=$(sed -nE 's/^ *Current [A-Za-z ]+: *([0-9A-F]+) *$/\1/p' <<<"$said")
  calculated=$(sed -nE 's/^ *Calculated (message digest|DigitalSignature|MsiDigitalSignatureEx) *: *([0-9A-F]+) *$/\2/p' <<<"$said")
  signer=$(sed -nE "/^Signer's certificate/,/Subject/s/^.*Subject: *//p" <<<"$said" | head -n 1)
  grep -q "^Signer's certificate" <<<"$said" && [ -n "$current" ] || { echo "${1##*/} isn't signed" >&2; return 1; }
  # The MSI's list can end with a plain digest of its content, which has no "current" beside it.
  [ "$current" = "$(head -n "$(wc -l <<<"$current")" <<<"$calculated")" ] || { echo "${1##*/} changed after it was signed" >&2; return 1; }
  grep -q 'Timestamp time:' <<<"$said" || { echo "${1##*/} has no timestamp" >&2; return 1; }
  if [[ "$said" == *"Ductus dry run"* && "$version" != 0.0.0-dryrun.* ]]; then echo "${1##*/} has the test signature" >&2; return 1; fi
  echo "    ${1##*/}: ${signer:-signer not named}" >&2
}
has_signer() { osslsigncode verify -in "$1" 2>&1 | grep "^Signer's certificate" >/dev/null; }
if has_signer "$out/$msifile"; then whole=signed; else whole=unsigned; fi
echo "== signatures ($whole)" >&2
same() { # same FILE: as the installer, signed or not
  if [ "$whole" = signed ]; then signed "$1"; else ! has_signer "$1"; fi
}
mkdir -p "$work/zip" "$work/msi"
unzip -q "$out/$zip" "ductus-$version/ductus.exe" -d "$work/zip"
(cd "$work/msi" && msiextract "$out/$msifile" >/dev/null)
for f in "$out/$msifile" "$out/$pgmsi" "$work/zip/ductus-$version/ductus.exe"; do
  check "${f##*/} is $whole" 'same "$f"'
done
mapfile -t installed < <(find "$work/msi" -type f \( -iname ductus.exe -o -iname ductus-service.exe \))
check "the programs $msifile installs: ductus.exe twice, ductus-service.exe" '[ "${#installed[@]}" = 3 ]'
for f in "${installed[@]}"; do check "$msifile's ${f#"$work/msi/"} is $whole" 'same "$f"'; done

# The container image, one file for each kind of machine: this version's, under the name a site
# would pull, so `docker load` and `docker pull` give the same image.
for a in "${linux_arches[@]}"; do
  read -r d _ t _ <<<"$a"
  image=ductus-$version-image-linux-$t.tar.gz
  check "$image is ghcr.io/thorst/ductus:$version for $d" \
    '[ "$(python3 scripts/dev/image-file.py "$out/$image")" = "ghcr.io/thorst/ductus:$version $d $version" ]'
done

# The VS Code extension: its version is three numbers (a pre-release 0.7.1-rc.1's is 0.7.1, as the
# MSI's), and its publisher the one its id (`getductus.ductus`) and the web UI's links name.
echo "== the extension" >&2
vsix=ductus-$version.vsix
(cd editors/vscode && npm ci --no-audit --no-fund --loglevel=error && npm run package --silent) >"$work/vsix.log" 2>&1 || {
  cat "$work/vsix.log" >&2
  echo "FAILED: the extension's package (npm run package in editors/vscode)" >&2
  exit 1
}
cp editors/vscode/dist/ductus.vsix "$out/$vsix"
identity=$(unzip -p "$out/$vsix" extension.vsixmanifest | grep -o '<Identity [^>]*>')
check "$vsix is getductus.ductus $msi ($identity)" \
  '[[ "$identity" == *" Id=\"ductus\""* && "$identity" == *" Version=\"$msi\""* && "$identity" == *" Publisher=\"getductus\""* ]]'

# The Helm chart, packaged with the release's version (a dry run's too: Chart.yaml says Cargo.toml's).
echo "== the Helm chart" >&2
helm package packaging/helm/ductus --version "$version" --app-version "$version" -d "$out" >&2
chart=$(helm show chart "$out/ductus-$version.tgz" 2>/dev/null | grep -E '^(version|appVersion):' | tr -d '"' | sort | tr '\n' ' ')
check "ductus-$version.tgz is the chart at $version ($chart)" '[ "$chart" = "appVersion: $version version: $version " ]'

# The docs, as the site's pages with mdBook's search (it works from file://; Pagefind, the site's,
# doesn't), titled with the version on every page, under one folder.
echo "== the docs" >&2
MDBOOK_BOOK__TITLE="Ductus $version" bash scripts/dev/docs-check.sh >"$work/docs-check.log" 2>&1 || {
  cat "$work/docs-check.log" >&2
  echo "FAILED: the docs build and their links (docs-check.sh)" >&2
  exit 1
}
docs=ductus-docs-$version
rm -rf "${work:?}/$docs" && cp -r target/book "$work/$docs"
(cd "$work" && zip -qr9 "$out/$docs.zip" "$docs")
mkdir "$work/unpacked" && unzip -q "$out/$docs.zip" -d "$work/unpacked"
check "$docs.zip opens at $docs/index.html, titled with the version" \
  'grep -F "<title>" "$work/unpacked/$docs/index.html" | grep -F "Ductus $version" >/dev/null'
check "every link inside $docs.zip works, unpacked (lychee, offline)" \
  'lychee --no-progress --offline --include-fragments --root-dir "$work/unpacked/$docs" "$work/unpacked/$docs/**/*.html" >"$work/lychee.log" 2>&1 || { cat "$work/lychee.log" >&2; false; }'

# The SBOMs: every crate in each binary (build-only tools left out) and the web UI's npm packages,
# dated by the commit so a rebuild writes the same files.
echo "== the SBOMs" >&2
export SOURCE_DATE_EPOCH=${SOURCE_DATE_EPOCH:-$(git log -1 --format=%ct)}
builds=(linux-x64 linux-arm64 windows-x64)
# The binary's crate: the core's CLI, or the official workspace's (the core's crates are its
# dependencies, so they're listed too).
binary=crates/ductus-cli name=ductus
if [ "$edition" = official ]; then binary=$ENTERPRISE/crates/ductus-enterprise name=ductus-enterprise; fi
for target in x86_64-unknown-linux-gnu:linux-x64 aarch64-unknown-linux-gnu:linux-arm64 x86_64-pc-windows-msvc:windows-x64; do
  cargo cyclonedx -q --manifest-path "$binary/Cargo.toml" --format json --spec-version 1.5 \
    --target "${target%%:*}" --no-build-deps --override-filename "release-sbom"
  mv "$binary/release-sbom.json" "$out/ductus-$version-${target##*:}.cdx.json"
  # It writes one beside every crate of the workspace.
  find crates ${ENTERPRISE:+"$ENTERPRISE/crates"} -name 'release-sbom.json' -delete
done
(cd ui && npm sbom --sbom-format cyclonedx --omit dev --package-lock-only) >"$out/ductus-$version-web-ui.cdx.json"
sbom() { # sbom FILE: the component it describes and how many it lists
  node -e 'const b = require(process.argv[1]); if (b.bomFormat !== "CycloneDX") process.exit(1);
    console.log(`${b.metadata.component.name} ${b.metadata.component.version}, ${b.components.length} components`)' "$1"
}
for b in "${builds[@]}"; do
  check "the $b SBOM describes $name $version ($(sbom "$out/ductus-$version-$b.cdx.json"))" \
    '[[ "$(sbom "$out/ductus-$version-$b.cdx.json")" == "$name $version, "* ]]'
done
check "the web UI's SBOM lists its packages ($(sbom "$out/ductus-$version-web-ui.cdx.json"))" \
  '[[ "$(sbom "$out/ductus-$version-web-ui.cdx.json")" == *", "[1-9]*" components" ]]'

# Checksums last, over everything.
(cd "$out" && sha256sum -- * >SHA256SUMS)
check "SHA256SUMS verifies" '(cd "$out" && sha256sum --check --quiet SHA256SUMS)'
check "no file name has a ~ (GitHub would rename it, and SHA256SUMS would name what the release lacks)" '! ls "$out" | grep -qF "~"'

[ -z "$fail" ] || { echo "the release isn't right:$fail" >&2; exit 1; }
echo "== $out (the $edition edition)" >&2
(cd "$out" && ls -l --time-style=+ -- * | awk '{ printf "%12d  %s\n", $5, $NF }') >&2
