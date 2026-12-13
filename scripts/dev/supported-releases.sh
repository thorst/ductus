#!/usr/bin/env bash
# The releases that get security fixes (SECURITY.md "Supported versions"), one tag per line; the
# daily advisories.yml checks each:
#
#   gh release list ... --json tagName,publishedAt --jq '.[] | "\(.tagName) \(.publishedAt)"' |
#     bash scripts/dev/supported-releases.sh [TODAY]
#
# stdin: `TAG PUBLISHED_AT` per published release; TODAY (2027-04-01) is for the test.
#
# From 1.0: the newest patch of the newest minor, and of the minor before it until 3 months after
# the newest minor came out. Before the first 1.0 release nothing is supported, and the newest
# release of any kind is checked, since it's the one people try.
set -euo pipefail
today=${1:-$(date -u +%F)}
input=$(tr -d '\r')
full=$(sed -nE 's/^v([1-9][0-9]*\.[0-9]+\.[0-9]+) /\1 /p' <<<"$input" | sort -V)
if [ -z "$full" ]; then
  sort -k2 <<<"$input" | tail -n 1 | cut -d' ' -f1
  exit 0
fi
minors=$(cut -d' ' -f1 <<<"$full" | cut -d. -f1,2 | uniq)
patch() { grep -E "^${1/./\\.}\\." <<<"$full" | "$2" -n 1; } # patch MINOR head|tail: its first or newest
newest=$(tail -n 1 <<<"$minors")
echo "v$(patch "$newest" tail | cut -d' ' -f1)"
before=$(tail -n 2 <<<"$minors" | head -n 1)
[ "$before" != "$newest" ] || exit 0
out=$(patch "$newest" head | cut -d' ' -f2 | cut -dT -f1)
if [[ "$today" < "$(date -u -d "$out +3 months" +%F)" ]]; then
  echo "v$(patch "$before" tail | cut -d' ' -f1)"
fi
