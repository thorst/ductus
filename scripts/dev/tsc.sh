#!/usr/bin/env bash
# TypeScript 7's compiler: `tsc`, a native program (no Node needed), with the lib.*.d.ts files it
# reads beside it (it refuses to run without them). It is what `ductus validate` type-checks with,
# and every package ships it in a `typescript` folder beside the binary. Pinned by version and
# SHA-256 (npm's own package for the platform, @typescript/typescript-<platform>); bump both on
# purpose, with crates/ductus-script/src/tsc.rs's TSC_VERSION (a test keeps them the same).
#
#   bash scripts/dev/tsc.sh                  this machine's, into the per-user cache where ductus
#                                            looks (builds from source, tests, CI); prints the folder
#   bash scripts/dev/tsc.sh PLATFORM DIR     a platform's (linux-x64, linux-arm64, win32-x64) into
#                                            DIR, for a package
#   bash scripts/dev/tsc.sh --arch ARCH      prints the name TypeScript and our archives give a
#                                            machine (x64, arm64) for Docker's or uname's (amd64,
#                                            x86_64, arm64, aarch64): the Dockerfile's
#
# Downloaded once: a folder already holding tsc is left as it is.
set -euo pipefail
VERSION=7.1.2
sha256() {
  case $1 in
  linux-x64) echo aebf2043dea481bfe914e5c5243c3cd988ab3b390a412340de0f96583938e866 ;;
  linux-arm64) echo 4a04ab4ee5df406b2de7fa09e8c32bdb6992d759cb7d646e176e19bbd8f2d7ea ;;
  win32-x64) echo 8b337c0f12bdd65c6377bee8a9457e0f9ad5684d738601af0557de550f4b6b66 ;;
  *) echo "tsc.sh: no checksum for platform $1 (linux-x64, linux-arm64, win32-x64)" >&2; exit 2 ;;
  esac
}
arch() {
  case $1 in
  amd64 | x86_64) echo x64 ;;
  arm64 | aarch64) echo arm64 ;;
  *) echo "tsc.sh: no builds for the machine $1 (x86_64 and arm64 only)" >&2; exit 2 ;;
  esac
}
if [ "${1:-}" = --arch ]; then
  arch "${2:?usage: tsc.sh --arch ARCH}"
  exit 0
fi

windows=false
case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) windows=true ;; esac
if [ $# -eq 0 ]; then
  if $windows; then
    platform=win32-x64
    dir=$(cygpath -u "$LOCALAPPDATA")/ductus/typescript-$VERSION
  else
    platform=linux-$(arch "$(uname -m)")
    dir=${XDG_CACHE_HOME:-$HOME/.cache}/ductus/typescript-$VERSION
  fi
elif [ $# -eq 2 ]; then
  platform=$1 dir=$2
else
  echo "usage: tsc.sh [PLATFORM DIR]" >&2
  exit 2
fi
exe=tsc
[ "$platform" = win32-x64 ] && exe=tsc.exe
expected=$(sha256 "$platform")

if [ ! -f "$dir/$exe" ]; then
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  archive=$work/typescript-$platform-$VERSION.tgz
  curl -fsSL -o "$archive" "https://registry.npmjs.org/@typescript/typescript-$platform/-/typescript-$platform-$VERSION.tgz"
  echo "$expected  $archive" | sha256sum --check --quiet
  tar -xzf "$archive" -C "$work"
  # The compiler and its lib.*.d.ts, with the package's license and notices.
  mkdir -p "$work/out"
  cp -r "$work/package/lib/." "$work/out/"
  cp "$work/package/LICENSE" "$work/package/NOTICE.txt" "$work/out/"
  chmod 0755 "$work/out/$exe"
  # Moved into place whole, so a folder with tsc in it is always complete.
  mkdir -p "$(dirname "$dir")"
  rm -rf "$dir"
  mv "$work/out" "$dir"
fi
if $windows; then cygpath -w "$dir"; else echo "$dir"; fi
