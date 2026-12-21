#!/usr/bin/env bash
# Pushes a release's Helm chart, the file the release holds, to an OCI registry:
#
#   bash scripts/dev/publish-chart.sh VERSION DIR REPOSITORY [--plain-http]
#
# DIR holds ductus-<v>.tgz (`helm package`d by release-files.sh, its version and appVersion the
# release's). Nothing is packaged here: what's pushed is what the release holds, checked against
# SHA256SUMS and its attestation by image.yml first. REPOSITORY is oci://ghcr.io/thorst/charts
# (the chart is then oci://ghcr.io/thorst/charts/ductus, tagged with its version); a dry run uses
# a throwaway registry, oci://localhost:5000/charts with --plain-http. After the push the chart is
# pulled back by its digest, as a site would pin it, and must say VERSION.
# Prints `digest=sha256:…` for $GITHUB_OUTPUT (image.yml attests it). Needs helm 3.8 or later.
set -euo pipefail
[ $# -ge 3 ] || { echo "usage: publish-chart.sh VERSION DIR REPOSITORY [--plain-http]" >&2; exit 2; }
version=$1 dir=$(realpath "$2") repository=${3%/}
shift 3
file=$dir/ductus-$version.tgz
[ -f "$file" ] || { echo "no $file" >&2; exit 1; }
said=$(helm show chart "$file" | sed -n 's/^version: //p')
[ "$said" = "$version" ] || { echo "$file is the chart's version '$said', not $version" >&2; exit 1; }
pushed=$(helm push "$file" "$repository" "$@" 2>&1) || { echo "$pushed" >&2; exit 1; }
echo "$pushed" >&2
digest=$(sed -nE 's/^Digest: *(sha256:[0-9a-f]+)$/\1/p' <<<"$pushed")
[[ "$digest" == sha256:* ]] || { echo "no digest in helm push's answer" >&2; exit 1; }
back=$(mktemp -d)
trap 'rm -rf "$back"' EXIT
helm pull "$repository/ductus@$digest" "$@" -d "$back" >&2
said=$(helm show chart "$back"/*.tgz | sed -n 's/^appVersion: //p' | tr -d '"')
[ "$said" = "$version" ] || { echo "the chart pulled back is appVersion '$said', not $version" >&2; exit 1; }
echo "pushed $repository/ductus:$version ($digest)" >&2
echo "digest=$digest"
