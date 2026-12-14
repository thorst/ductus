#!/usr/bin/env bash
# Everything the soak's server needs, in one folder to copy there (scripts/soak/README.md):
#
#   bash scripts/soak/bundle.sh OUT [DEB...]
#
# Without packages named, it builds two from this checkout (1.0.0-dev.1 and 1.0.0-dev.2: the same
# engine, packaged twice, to rehearse an upgrade). setup.sh installs the lowest version.
set -euo pipefail
cd "$(dirname "$0")/../.."
out=${1:?the folder to make}
shift
[ -f ~/.cargo/env ] && source ~/.cargo/env
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$HOME/target}

mkdir -p "$out"
if [ $# = 0 ]; then
  packages=$(mktemp -d)
  for v in 1.0.0-dev.1 1.0.0-dev.2; do
    echo "== the package $v"
    docker build -q --target packages --build-arg VERSION=$v --output "$packages" . >/dev/null
  done
  set -- "$packages"/*.deb
fi
cp "$@" "$out/"
echo "== soak"
cargo build --release -q -p ductus-mllp --example soak
cp "$CARGO_TARGET_DIR/release/examples/soak" scripts/soak/server/* "$out/"
ls -la "$out"
