#!/usr/bin/env bash
# Build docs.getductus.com with every minor from 1.0 into target/site (or $1): this checkout's
# minor, the newest, at the root and at /X.Y/; each older minor at /X.Y/ from its `docs-X.Y` branch
# (the remote's when fetched, else the local one), built by that branch's own docs-site.sh. Then
# docs/site/versions.js and .css (the version menu, and a note on an older minor's pages) on every
# page, and /versions.json.
#
# Why branches: a minor's docs describe that minor, and its fixes between releases go to its
# branch (docs.yml). Publishing from the newest one builds them all, so the older branches' fixes
# go out with it and the github-pages environment still allows one branch (1.1.9).
#
# Before 1.0 there's one version: docs-site.sh alone, at the root, as before.
#
# docs.yml fetches the docs branches first:
#   git fetch --no-tags --depth=1 origin '+refs/heads/docs-*:refs/remotes/origin/docs-*'
# Tools: scripts/dev/docs-tools.sh.
set -euo pipefail
cd "$(dirname "$0")/../.."
out=$(realpath -m "${1:-target/site}")

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)".*/\1/p' Cargo.toml)
newest=$(sed -nE 's/^([0-9]+\.[0-9]+)\..*/\1/p' <<<"$version")
[ -n "$newest" ] || { echo "no version in Cargo.toml's [workspace.package]" >&2; exit 1; }
if [[ $newest == 0.* ]]; then
  exec bash scripts/dev/docs-site.sh "$out"
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
rm -rf "$out"
mkdir -p "$out"
bash scripts/dev/docs-site.sh "$out/$newest"
minors=("$newest")

# Older minors, newest first: X.Y below this checkout's, from 1.0.
older=$(git for-each-ref --format='%(refname:lstrip=-1)' 'refs/remotes/origin/docs-*' 'refs/heads/docs-*' |
  sed -nE 's/^docs-([1-9][0-9]*\.[0-9]+)$/\1/p' | sort -Vru)
for minor in $older; do
  [ "$minor" != "$newest" ] && [ "$(printf '%s\n%s\n' "$minor" "$newest" | sort -V | tail -n 1)" = "$newest" ] || continue
  ref=$(git rev-parse -q --verify "refs/remotes/origin/docs-$minor" || git rev-parse "refs/heads/docs-$minor")
  mkdir "$work/$minor"
  git archive "$ref" docs scripts/dev Cargo.toml | tar -x -C "$work/$minor"
  bash "$work/$minor/scripts/dev/docs-site.sh" "$out/$minor"
  minors+=("$minor")
done

# The newest at the root too: the links people have keep working.
cp -r "$out/$newest/." "$out/"

{
  printf '{"newest": "%s", "versions": [' "$newest"
  sep=""
  for minor in "${minors[@]}"; do
    printf '%s{"version": "%s", "path": "/%s/"}' "$sep" "$minor" "$minor"
    sep=", "
  done
  printf ']}\n'
} >"$out/versions.json"
cp docs/site/versions.js docs/site/versions.css "$out/"
# Every page of every version, older ones too (their branches don't have the menu).
find "$out" -name '*.html' -print0 | xargs -0 sed -i \
  -e 's#</head>#<link rel="stylesheet" href="/versions.css">\n</head>#' \
  -e 's#</body>#<script src="/versions.js"></script>\n</body>#'
echo "docs site: $out (versions ${minors[*]}; the newest, $newest, also at the root)" >&2
