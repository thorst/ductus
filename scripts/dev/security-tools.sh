#!/usr/bin/env bash
# Install the supply-chain checks' tools, pinned by version and checksum, into ~/.local/bin (or
# $1): cargo-deny (advisories, licenses, sources and banned crates against deny.toml) and Grype
# (known vulnerabilities in the container image). Used by check.sh (cargo-deny, when installed),
# CI's `supply-chain` job, the daily advisories workflow and anyone running them locally.
# Linux x86-64.
#
# A new version is a deliberate change: update the version and its checksum together. Checksums
# are the release's own (GitHub's digest of the file; Grype's also match its signed
# checksums.txt). Dependabot can't see these: look for new releases when touching this file.
set -euo pipefail

CARGO_DENY_VERSION=0.22.3
CARGO_DENY_SHA256=f035cdae94653ba549241b4ef9e442b35649e9f7f5c1ee462381571763a9ff8c
GRYPE_VERSION=0.122.1
GRYPE_SHA256=f1ba7e2917ee1395618de20a98da0aa7c0fb1788927797651047c50502a37538

bin=${1:-$HOME/.local/bin}
mkdir -p "$bin"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

install() { # name version url sha256
  local name=$1 version=$2 url=$3 sha=$4
  if [ -x "$bin/$name" ] && "$bin/$name" --version 2>/dev/null | grep -F "$version" >/dev/null; then
    echo "$name $version: already installed" >&2
    return
  fi
  curl -fsSL -o "$work/$name.tar.gz" "$url"
  echo "$sha  $work/$name.tar.gz" | sha256sum --check --quiet
  tar -xzf "$work/$name.tar.gz" -C "$work"
  install_from=$(find "$work" -type f -name "$name" | sed -n 1p)
  cp "$install_from" "$bin/$name"
  chmod +x "$bin/$name"
  echo "$name $version: installed in $bin" >&2
}

install cargo-deny "$CARGO_DENY_VERSION" \
  "https://github.com/EmbarkStudios/cargo-deny/releases/download/$CARGO_DENY_VERSION/cargo-deny-$CARGO_DENY_VERSION-x86_64-unknown-linux-musl.tar.gz" \
  "$CARGO_DENY_SHA256"
install grype "$GRYPE_VERSION" \
  "https://github.com/anchore/grype/releases/download/v$GRYPE_VERSION/grype_${GRYPE_VERSION}_linux_amd64.tar.gz" \
  "$GRYPE_SHA256"
