#!/usr/bin/env bash
# What a patch release may not change (ci.yml's `supply-chain` job, on every push):
#
#   bash scripts/dev/patch-branch.sh REF
#
# REF is the ref a run is for: refs/heads/v1.0.x (or a pull request's base, v1.0.x) or a patch's
# tag, refs/tags/v1.0.3. Anything else passes: nothing to check. Against the minor's first release
# (v1.0.0), in the checkout as it is:
#
#   migrations         none added, changed or removed: a site takes a patch without a database step,
#                      and goes back from it by installing the version before
#   surface/           the same public names: a project written on one patch runs on every other
#   Cargo.toml         a version of this minor (on 1.0.x: 1.0.<something>)
#
# and it says so (without failing) when ductus-service.exe's version changed: that patch stops the
# service once at every Windows site, which its notes must say.
# How a patch is made: packaging/README.md "A patch release".
set -euo pipefail
cd "$(dirname "$0")/../.."
ref=${1:-}
if [[ "$ref" =~ ^(refs/heads/)?v([0-9]+\.[0-9]+)\.x$ ]]; then
  minor=${BASH_REMATCH[2]}
elif [[ "$ref" =~ ^refs/tags/v([0-9]+\.[0-9]+)\.[1-9][0-9]*$ ]]; then
  minor=${BASH_REMATCH[1]}
else
  echo "'$ref' isn't a patch branch or a patch's tag: nothing to check"
  exit 0
fi
base=v$minor.0
git rev-parse -q --verify "refs/tags/$base" >/dev/null || git fetch -q --depth 1 origin "refs/tags/$base:refs/tags/$base"
fail=""
refuse() { echo "FAILED: $1" >&2; fail=1; }

same() { # same PATH WHY: nothing under PATH differs from the minor's first release
  local changed
  git cat-file -e "$base:$1" 2>/dev/null || { refuse "$base has no $1: this check is looking in the wrong place"; return; }
  # Untracked files too: a new migration not yet added is still one.
  changed=$({ git diff --name-status "$base" -- "$1"; git ls-files --others --exclude-standard -- "$1" | sed 's/^/new\t/'; })
  [ -z "$changed" ] && echo "ok: $1 is $base's" || refuse "$1 differs from $base's: $2
$changed"
}
same crates/ductus-store/migrations "a patch release has no migration. Put it in the next minor, or fix this without one."
same surface "a patch release adds no public name and removes none. Put it in the next minor."

version() { sed -n "/^\[$2\]/,/^\[/s/^version = \"\([^\"]*\)\".*/\1/p" <<<"$1"; }
now=$(version "$(cat Cargo.toml)" workspace.package)
[[ "$now" == "$minor."* ]] && echo "ok: Cargo.toml says $now" || refuse "Cargo.toml says $now on ${ref##*/}"

launcher=crates/ductus-service/Cargo.toml
was=$(version "$(git show "$base:$launcher")" package)
is=$(version "$(cat "$launcher")" package)
if [ "$was" != "$is" ]; then
  echo "NOTE: ductus-service.exe goes from $was to $is: this patch stops the service once at every Windows site. Its notes must say so."
fi
[ -z "$fail" ]
