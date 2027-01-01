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
# Grype exits 2 for a finding and 1 when it couldn't scan (its database, the disk): then it says why.
errors=$(mktemp)
trap 'rm -f "$errors"' EXIT
scan() {
  local code=0
  grype "$image" --config .grype.yaml "$@" 2>"$errors" || code=$?
  if [ $code != 0 ] && [ $code != 2 ]; then
    echo "FAILED: grype couldn't scan $image (exit $code):" >&2
    tail -20 "$errors" >&2
    df -h / "${TMPDIR:-/tmp}" >&2
  fi
  return $code
}
crates=$(scan -o cyclonedx-json | grep -oE '"purl": ?"pkg:cargo/[^"]+"' | sort -u | wc -l)
echo "== $crates crates read from the binary in $image"
[ "$crates" -gt 300 ] || { echo "FAILED: the binary doesn't say what it's made of (cargo auditable, in the Dockerfile)"; exit 1; }
echo "== everything known in $image (high and critical)"
scan --only-fixed=false -o table |
  awk 'NR == 1 || /High|Critical/' || true
echo "== every one with a fix (a high or critical among them fails the check)"
scan --only-fixed --fail-on high -o table
echo "no fixable high or critical vulnerability in $image"
