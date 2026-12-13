#!/usr/bin/env bash
# The container image as a file of the release (ci.yml's packaging jobs, on a tag or a dry run):
#
#   bash scripts/dev/save-image.sh VERSION OUT      # OUT/ductus-<v>-image-linux-x64.tar.gz (or -arm64)
#
# The image the demo and the scan just used, labelled with the release's version: Docker has every
# layer already, only the labels are new. `docker load` brings it back as ghcr.io/thorst/ductus:<v>.
set -euo pipefail
version=$1 out=$(realpath -m "$2")
cd "$(dirname "$0")/../.."
image=ghcr.io/thorst/ductus:$version
docker build -q -t "$image" --build-arg VERSION="$version" . >/dev/null
said=$(docker run --rm "$image" --version)
[ "$said" = "ductus $version" ] || { echo "the image says '$said', not ductus $version" >&2; exit 1; }
mkdir -p "$out"
docker save "$image" | gzip -9 >"$out/ductus-$version-image-linux-$(bash scripts/dev/tsc.sh --arch "$(uname -m)").tar.gz"
