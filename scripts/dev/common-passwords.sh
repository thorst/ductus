#!/usr/bin/env bash
# Makes crates/ductus-core/data/common-passwords.txt: the passwords a person may not choose
# (ductus-core/src/password.rs), because they're among the most used and so the first an attacker
# tries (ASVS 5.0 6.2.4 and 6.2.12: at least the top 3,000 meeting the policy, from breaches).
#
# Source: SecLists' xato-net-10-million-passwords-1000000.txt (MIT, Daniel Miessler; the 1,000,000
# most common of 10 million passwords from public breaches, most common first), at a pinned commit
# and checked against its sha256. For each minimum length a site can set from 8 to 16
# (`auth.password.min_length`), the 5,000 most common at least that long are kept; the file is
# their union, lower case, sorted. A longer minimum keeps the 16's (fewer, as fewer exist).
#
# Run it only to move to another version of the list (then change COMMIT and SHA256 together).
set -euo pipefail
COMMIT=c205c36a445bff37f8e58a9ec829105cd4975c58
SHA256=424a3e03a17df0a2bc2b3ca749d81b04e79d59cb7aeec8876a5a3f308d0caf51
PER_LENGTH=5000
here=$(cd "$(dirname "$0")/../.." && pwd)
out="$here/crates/ductus-core/data/common-passwords.txt"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

curl -sfL "https://raw.githubusercontent.com/danielmiessler/SecLists/$COMMIT/Passwords/Common-Credentials/xato-net-10-million-passwords-1000000.txt" \
  -o "$tmp/list.txt"
echo "$SHA256  $tmp/list.txt" | sha256sum -c --quiet

# Lower case (the check is), printable ASCII only, first appearance wins (rank order kept). Lines
# starting "# " are the file's comments, so no password may (none of the kept ones does).
tr -d '\r' <"$tmp/list.txt" | tr 'A-Z' 'a-z' | LC_ALL=C grep -E '^[ -~]+$' | grep -v '^# ' |
  awk '!seen[$0]++' >"$tmp/ranked.txt"
for n in $(seq 8 16); do
  # (awk counts instead of `head`, whose early exit is a SIGPIPE under pipefail)
  awk -v n="$n" -v k="$PER_LENGTH" 'length($0) >= n && kept < k { print; kept++ }' "$tmp/ranked.txt"
done | LC_ALL=C sort -u >"$tmp/out.txt"

mkdir -p "$(dirname "$out")"
{
  echo "# The most common passwords at least 8 long, lower case (scripts/dev/common-passwords.sh)."
  echo "# From SecLists (MIT, Daniel Miessler), xato-net-10-million-passwords-1000000.txt at $COMMIT."
  cat "$tmp/out.txt"
} >"$out"
echo "$(grep -vc '^#' "$out") passwords in $out"
