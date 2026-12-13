#!/usr/bin/env bash
# Pushes a release's container image, from the two files the release holds:
#
#   gh release list ... | bash scripts/dev/publish-image.sh VERSION DIR REPOSITORY
#
# DIR holds ductus-<v>-image-linux-x64.tar.gz and -linux-arm64.tar.gz (`docker save`d by ci.yml's
# packaging jobs after their demos and the scan). Nothing is built here: what's pushed is what was
# tested and reviewed. Each goes up as <v>-amd64 and <v>-arm64, then one multi-arch image over both
# gets the release's tags (image-tags.sh, which reads the published releases from stdin).
# Prints `digest=sha256:…` for $GITHUB_OUTPUT (image.yml attests it). REPOSITORY is
# ghcr.io/thorst/ductus; a dry run uses a throwaway registry, localhost:5000/ductus.
set -euo pipefail
[ $# -eq 3 ] || { echo "usage: publish-image.sh VERSION DIR REPOSITORY" >&2; exit 2; }
version=$1 dir=$(realpath "$2") repository=$3
cd "$(dirname "$0")/../.."
mapfile -t tags < <(bash scripts/dev/image-tags.sh "$version")
[ "${#tags[@]}" -gt 0 ] || exit 1
parts=()
for arch in x64:amd64 arm64:arm64; do
  file=$dir/ductus-$version-image-linux-${arch%%:*}.tar.gz part=$repository:$version-${arch##*:}
  docker load -q -i "$file" >&2
  # Both files load as the same name; what's loaded must be the machine's the file says.
  is=$(docker image inspect "ghcr.io/thorst/ductus:$version" --format '{{.Architecture}}')
  [ "$is" = "${arch##*:}" ] || { echo "$file holds an image for $is" >&2; exit 1; }
  docker tag "ghcr.io/thorst/ductus:$version" "$part"
  docker push -q "$part" >&2
  parts+=("$part")
done
for tag in "${tags[@]}"; do
  docker buildx imagetools create -t "$repository:$tag" "${parts[@]}" >&2
done
digest=$(docker buildx imagetools inspect "$repository:${tags[0]}" | sed -nE 's/^Digest: *(sha256:[0-9a-f]+)$/\1/p')
[[ "$digest" == sha256:* ]] || { echo "no digest for $repository:${tags[0]}" >&2; exit 1; }
# Pulled back by its digest, as a site would pin it. (arm64's was started by its own demo.)
docker rmi -f "ghcr.io/thorst/ductus:$version" "${parts[@]}" >/dev/null
said=$(docker run --rm --platform linux/amd64 "$repository@$digest" --version)
[ "$said" = "ductus $version" ] || { echo "the image says '$said', not ductus $version" >&2; exit 1; }
echo "pushed $repository: ${tags[*]} ($digest)" >&2
echo "digest=$digest"
