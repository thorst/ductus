#!/usr/bin/env bash
# Which tags a release's container image gets (scripts/dev/publish-image.sh). Prints one per line:
#
#   gh release list ... | bash scripts/dev/image-tags.sh VERSION
#
# stdin: the published releases, one tag or version per line (v1.0.0 or 1.0.0), this one or not.
#
#   1.0.0        always: this release and nothing else, ever
#   1.0          when it's the newest 1.0.x: a patch moves it, an older patch published late doesn't
#   1            when it's the newest 1.x (from 1.0: there is no `0`, whose versions promised nothing)
#
# A pre-release (1.1.0-rc.1) gets its own tag only. Never `latest`: an engine shouldn't cross a
# major version, which its database can't come back from, because someone pulled an image.
set -euo pipefail
version=${1#v}
[[ "$version" =~ ^([0-9]+)\.([0-9]+)\.[0-9]+(-[0-9A-Za-z.]+)?$ ]] || { echo "not a version: '$version'" >&2; exit 1; }
major=${BASH_REMATCH[1]} minor=${BASH_REMATCH[2]} pre=${BASH_REMATCH[3]}
echo "$version"
[ -z "$pre" ] || exit 0
released=$({ tr -d '\r' | sed 's/^v//'; printf '\n%s\n' "$version"; } | grep -E '^[0-9]+\.[0-9]+\.[0-9]+$' | sort -Vu)
newest() { grep -E "^$1\\." <<<"$released" | tail -n 1; }
[ "$(newest "$major\\.$minor")" = "$version" ] && echo "$major.$minor"
[ "$major" -ge 1 ] && [ "$(newest "$major")" = "$version" ] && echo "$major"
exit 0
