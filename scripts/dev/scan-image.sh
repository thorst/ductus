#!/usr/bin/env bash
# Known vulnerabilities in the container image, by Grype (scripts/dev/security-tools.sh pins it):
# the Debian packages under the engine, and the binary's own crates, from the list cargo-auditable
# puts in it (the Dockerfile). Without that list Grype sees no crate and says "no vulnerabilities"
# (as it did until 0.9.6), so the first step fails when the crates aren't there.
#
#   bash scripts/dev/scan-image.sh [image]        # default: ductus:dev (demo-docker.sh builds it)
#
# Fails on a high or critical vulnerability **that has a fix** (`--only-fixed`): the image takes
# Debian's published fixes as it's built (`apt-get upgrade`), so one failing here is in the
# binary's crates, or Docker reused an old upgrade layer (build with --no-cache-filter), and
# failing on it is the reminder. Ones without a fix are listed, not failed on: nothing can be done but wait (and
# docs/operate/security.md says which are known not to reach Ductus). A finding that doesn't
# apply goes in .grype.yaml with its reason and date, never left failing. CI's `packaging` job
# runs this after the image demo.
set -euo pipefail
cd "$(dirname "$0")/../.."
image=${1:-ductus:dev}
export PATH="$HOME/.local/bin:$PATH"
command -v grype >/dev/null || bash scripts/dev/security-tools.sh
crates=$(grype "$image" --config .grype.yaml --quiet -o cyclonedx-json | grep -oE '"purl": ?"pkg:cargo/[^"]+"' | sort -u | wc -l)
echo "== $crates crates read from the binary in $image"
[ "$crates" -gt 300 ] || { echo "FAILED: the binary doesn't say what it's made of (cargo auditable, in the Dockerfile)"; exit 1; }
echo "== everything known in $image (high and critical)"
grype "$image" --config .grype.yaml --quiet --only-fixed=false -o table 2>/dev/null |
  awk 'NR == 1 || /High|Critical/' || true
echo "== every one with a fix (a high or critical among them fails the check)"
grype "$image" --config .grype.yaml --quiet --only-fixed --fail-on high -o table
echo "no fixable high or critical vulnerability in $image"
