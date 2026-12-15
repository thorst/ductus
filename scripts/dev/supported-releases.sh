#!/usr/bin/env bash
# The releases that get security fixes (SECURITY.md "Supported versions"), one tag per line; the
# daily advisories.yml checks each:
#
#   gh release list ... --json tagName,publishedAt --jq '.[] | "\(.tagName) \(.publishedAt)"' |
#     bash scripts/dev/supported-releases.sh
#
# stdin: `TAG PUBLISHED_AT` per published release.
#
# From 1.0: the newest full release, so the newest minor's newest patch; and for 90 days after
# that minor's first release, the minor before it too (its newest patch: SECURITY.md, 1.1.9).
# Today is `SUPPORTED_TODAY` (YYYY-MM-DD, for the tests) or the date in UTC. Before the first 1.0
# release nothing is supported, and the newest release of any kind is checked, since it's the one
# people try.
set -euo pipefail
input=$(tr -d '\r')
full=$(sed -nE 's/^v([1-9][0-9]*\.[0-9]+\.[0-9]+) /\1 /p' <<<"$input" | sort -V)
if [ -z "$full" ]; then
  sort -k2 <<<"$input" | tail -n 1 | cut -d' ' -f1
  exit 0
fi
newest=$(tail -n 1 <<<"$full" | cut -d' ' -f1)
echo "v$newest"
# The newest minor's first release, and the minor before it (whatever sorts last that isn't it).
minor=${newest%.*}
since=$(awk -v m="$minor" '{ split($1, v, "."); if (v[1] "." v[2] == m) print $2 }' <<<"$full" | sort | head -n 1)
previous=$(awk -v m="$minor" '{ split($1, v, "."); if (v[1] "." v[2] != m) print $1 }' <<<"$full" | tail -n 1)
[ -n "$previous" ] || exit 0
today=${SUPPORTED_TODAY:-$(date -u +%F)}
age=$((($(date -ud "$today" +%s) - $(date -ud "${since%%T*}" +%s)) / 86400))
[ "$age" -lt 90 ] && echo "v$previous"
exit 0
