#!/usr/bin/env bash
# The official build's workspace for a release (ci.yml: `packaging`, `packaging-arm64`, `windows`
# and `release`, on a tag or a dry run, when the repository has the ENTERPRISE_DEPLOY_KEY secret):
#
#   bash scripts/dev/official.sh FROM TO KIND VERSION
#
# FROM is the private ductus-enterprise checkout (actions/checkout can only put it inside this
# one). It's moved to TO/ductus-enterprise, beside a link to this checkout under each name
# its Cargo.toml gives the core (path dependencies: `../ductus/crates/...`). Outside
# this checkout, so nothing that walks this one (Docker's context, a glob, `find`) meets the paid
# code, or a link back into itself.
#
# Then the two must be one release (KIND is release-version.sh's RELEASE_KIND):
#   tag      the workspace already says VERSION: its [workspace.package] version, every ductus crate
#            of its Cargo.lock that it builds from a path (the core's and its own; not
#            ductus-service, which has a version of its own), and its `core-ref` (vVERSION). Made
#            so before both repositories are tagged vVERSION (dev-guide/lifecycle-and-packaging.md).
#   dry-run  rewritten to say VERSION, as release-version.sh --apply rewrites this checkout, so
#            `cargo build --locked` agrees with the core's 0.0.0-dryrun.<run>.
# Prints ENTERPRISE=<TO/ductus-enterprise> for $GITHUB_ENV (on Windows as D:/a/..., which node
# and cargo read). Exit 1 with what's wrong.
set -euo pipefail
[ $# -eq 4 ] || { echo "usage: official.sh FROM TO KIND VERSION" >&2; exit 2; }
from=$1 to=$2 kind=$3 version=$4
core=$(cd "$(dirname "$0")/../.." && pwd)
[ -f "$from/Cargo.toml" ] && [ -f "$from/Cargo.lock" ] || { echo "$from isn't the ductus-enterprise workspace (no Cargo.toml and Cargo.lock)" >&2; exit 1; }
case "$kind" in tag | dry-run) ;; *) echo "KIND is tag or dry-run, not '$kind'" >&2; exit 2 ;; esac

mkdir -p "$to"
to=$(cd "$to" && pwd)
dir=$to/ductus-enterprise
[ ! -e "$dir" ] || { echo "$dir is there already" >&2; exit 1; }
mv "$from" "$dir"
names=$(sed -n 's#.*path = "\.\./\(ductus[^/"]*\)/.*#\1#p' "$dir/Cargo.toml" | sort -u)
[ -n "$names" ] || { echo "$dir/Cargo.toml has no path dependency on the core (../ductus/...)" >&2; exit 1; }
for name in $names; do
  if [[ "$(uname -s)" == MINGW* || "$(uname -s)" == MSYS* ]]; then
    # Git Bash's ln copies; a junction needs no privilege and cargo follows it. Its arguments as
    # they are: Git Bash would take /J for a path and rewrite it.
    MSYS2_ARG_CONV_EXCL='*' cmd /c mklink /J "$(cygpath -w "$to/$name")" "$(cygpath -w "$core")" >/dev/null
  else
    ln -s "$core" "$to/$name"
  fi
done

# Its [workspace.package] version, and each path-built ductus crate of its lock: "name version"
# lines. Windows' checkout ends lines with \r: kept as it is, never matched on.
toml_version() { sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)".*/\1/p' "$dir/Cargo.toml" | head -n 1; }
# lock MODE: `list` prints them, `set` rewrites them to VERSION (stdout: the new lock).
lock() {
  awk -v mode="$1" -v new="$version" '
    function flush(   i, l, ours) {
      ours = name ~ /^"ductus(-[a-z0-9]+)*"$/ && name != "\"ductus-service\"" && !source
      for (i = 1; i <= n; i++) {
        l = buf[i]
        if (ours && l ~ /^version = "/) {
          if (mode == "list") { v = l; sub(/^version = "/, "", v); sub(/".*/, "", v); print substr(name, 2, length(name) - 2), v }
          else sub(/version = "[^"]*"/, "version = \"" new "\"", l)
        }
        if (mode == "set") print l
      }
      n = 0; name = ""; source = 0
    }
    { line = $0; sub(/\r$/, "", line) }
    line == "[[package]]" { flush() }
    { buf[++n] = $0 }
    line ~ /^name = / { name = substr(line, 8) }
    line ~ /^source = / { source = 1 }
    END { flush() }' "$dir/Cargo.lock"
}
[ -n "$(lock list)" ] || { echo "$dir/Cargo.lock has no ductus crate built from a path" >&2; exit 1; }

if [ "$kind" = dry-run ]; then
  old=$(toml_version)
  sed -i "/^\[workspace.package\]/,/^\[/s/^version = \"$old\"/version = \"$version\"/" "$dir/Cargo.toml"
  lock set >"$dir/Cargo.lock.new" && mv "$dir/Cargo.lock.new" "$dir/Cargo.lock"
  echo "the official workspace now builds $version (it said $old)" >&2
fi

wrong=""
[ "$(toml_version)" = "$version" ] || wrong+="
  Cargo.toml's [workspace.package] version is $(toml_version)"
while read -r name said; do
  [ "$said" = "$version" ] || wrong+="
  Cargo.lock's $name is $said"
done < <(lock list)
if [ "$kind" = tag ]; then
  ref=$(head -n 1 "$dir/core-ref" 2>/dev/null | tr -d '\r' || true)
  [ "$ref" = "v$version" ] || wrong+="
  core-ref says '${ref:-nothing}'"
fi
if [ -n "$wrong" ]; then
  echo "the official workspace isn't $version's:$wrong
In ductus-enterprise: set its version to $version, core-ref to v$version, run cargo build (the lock), commit, and tag that commit v$version too." >&2
  exit 1
fi
echo "the official workspace is $version's ($(git -C "$dir" rev-parse --short HEAD 2>/dev/null || echo '?'))" >&2
if command -v cygpath >/dev/null; then dir=$(cygpath -m "$dir"); fi
echo "ENTERPRISE=$dir"
