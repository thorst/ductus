#!/usr/bin/env bash
# The releases that get security fixes (SECURITY.md "Supported versions"), one tag per line; the
# daily advisories.yml checks each:
#
#   gh release list ... --json tagName,publishedAt --jq '.[] | "\(.tagName) \(.publishedAt)"' |
#     bash scripts/dev/supported-releases.sh
#
# stdin: `TAG PUBLISHED_AT` per published release.
#
# From 1.0: the newest full release, so the newest minor's newest patch. (Supporting the minor
# before it for a while is on the backlog.) Before the first 1.0 release nothing is supported, and the newest
# release of any kind is checked, since it's the one people try.
set -euo pipefail
input=$(tr -d '\r')
full=$(sed -nE 's/^v([1-9][0-9]*\.[0-9]+\.[0-9]+) /\1 /p' <<<"$input" | sort -V)
if [ -z "$full" ]; then
  sort -k2 <<<"$input" | tail -n 1 | cut -d' ' -f1
  exit 0
fi
echo "v$(tail -n 1 <<<"$full" | cut -d' ' -f1)"
