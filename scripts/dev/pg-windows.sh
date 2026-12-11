#!/usr/bin/env bash
# PostgreSQL for Windows, what the `ductus-postgres` installer holds (packaging/postgres/windows):
# EDB's build, the one postgresql.org links to for Windows, pinned by version and SHA-256; bump
# both on purpose, with the installer's version (build.ps1's -Version: <postgres>.<our build>).
#
#   bash scripts/dev/pg-windows.sh DIR     bin/, lib/, share/ and the licenses into DIR; prints DIR
#   bash scripts/dev/pg-windows.sh --version
#                                          the installer's version: 18.7.<BUILD> (BUILD below: up
#                                          by one when only our setup changes, back to 1 with a
#                                          new Postgres)
#
# Only what a server needs: the server, its tools (psql, pg_basebackup, pg_dump, pg_upgrade ...)
# and their libraries. Left out: pgAdmin, StackBuilder (and the wx libraries only it uses), the
# docs and the C headers. Not zonky's build (`ductus dev`'s): it has initdb, pg_ctl and postgres
# alone, no psql, no backup or upgrade tools. The zip (~390 MB) is kept in the per-user cache.
set -euo pipefail
VERSION=18.7-1
SHA256=ead0bbc27fb678fa24dcf86b738981323042abd073c744103bf7f3aed23f9a33
BUILD=2
[ "${1:-}" = --version ] && { echo "${VERSION%-*}.$BUILD"; exit 0; }
[ $# -eq 1 ] || { echo "usage: pg-windows.sh DIR | --version" >&2; exit 2; }
dir=$1
cache=${XDG_CACHE_HOME:-$HOME/.cache}/ductus/edb
zip=$cache/postgresql-$VERSION-windows-x64-binaries.zip
if [ ! -f "$zip" ] || ! echo "$SHA256  $zip" | sha256sum --check --quiet 2>/dev/null; then
  mkdir -p "$cache"
  curl -fsSL -o "$zip.part" "https://get.enterprisedb.com/postgresql/postgresql-$VERSION-windows-x64-binaries.zip"
  echo "$SHA256  $zip.part" | sha256sum --check --quiet
  mv "$zip.part" "$zip"
fi
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# All of it, then what isn't shipped removed: some unzips' `*` stops at a `/` (Git for Windows'),
# so a pattern like pgsql/share/* would leave share's folders behind. GitHub's Windows runners'
# Git Bash lost `unzip` (December 2026): there Windows' own tar.exe (bsdtar, which reads zip)
# unpacks it; Git Bash's tar is GNU's, which doesn't.
if command -v unzip >/dev/null; then
  unzip -q "$zip" -d "$work"
elif [ -n "${SYSTEMROOT:-}" ]; then
  "$(cygpath -u "$SYSTEMROOT")/System32/tar.exe" -xf "$(cygpath -w "$zip")" -C "$(cygpath -w "$work")"
else
  echo "pg-windows.sh: needs unzip (or Windows' tar.exe)" >&2
  exit 1
fi
rm -rf "$work/pgsql/pgAdmin 4" "$work/pgsql/StackBuilder" "$work/pgsql/doc" "$work/pgsql/include" \
  "$work/pgsql/bin/stackbuilder.exe" "$work"/pgsql/bin/wx* "$work"/pgsql/pgAdmin* "$work"/pgsql/StackBuilder*
[ -d "$work/pgsql/share/timezonesets" ] || { echo "pg-windows.sh: share/ came out incomplete" >&2; exit 1; }
rm -rf "$dir"
mkdir -p "$(dirname "$dir")"
mv "$work/pgsql" "$dir"
echo "$dir"
