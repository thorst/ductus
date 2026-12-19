#!/usr/bin/env bash
# Install the Kubernetes tools the Helm chart is checked and demonstrated with, pinned by version
# and checksum, into ~/.local/bin (or $1): helm (scripts/dev/check-helm.sh, check.sh's chart
# step), kind (a Kubernetes in Docker) and kubectl (scripts/demo-helm.sh). Linux x86-64.
#
# A new version is a deliberate change: update the version and its checksum together (each
# project publishes a .sha256sum or .sha256 beside its file; these matched when pinned).
set -euo pipefail

HELM_VERSION=v4.3.3
HELM_SHA256=6cdf79e68da335e67f615c89c9ff090ff4733dbfef5ee8fd5f93ffbdd7460656
KIND_VERSION=v0.33.0
KIND_SHA256=aee6151561422756b764a4ae28e7f44cda5af5a9eead3cc9985112b1de8d8e0d
KUBECTL_VERSION=v1.38.0
KUBECTL_SHA256=1926169e7cc6b4db41157ea544fb523ef2bf610602d2685839e5628fea9c6cdd

bin=${1:-$HOME/.local/bin}
mkdir -p "$bin"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

fetch() { # url sha256 file
  curl -fsSL -o "$work/$3" "$1"
  echo "$2  $work/$3" | sha256sum -c --quiet || { echo "$3: the checksum doesn't match $1" >&2; exit 1; }
}

fetch "https://get.helm.sh/helm-$HELM_VERSION-linux-amd64.tar.gz" $HELM_SHA256 helm.tar.gz
tar -xzf "$work/helm.tar.gz" -C "$work"
install -m 755 "$work/linux-amd64/helm" "$bin/helm"
fetch "https://github.com/kubernetes-sigs/kind/releases/download/$KIND_VERSION/kind-linux-amd64" $KIND_SHA256 kind
install -m 755 "$work/kind" "$bin/kind"
fetch "https://dl.k8s.io/release/$KUBECTL_VERSION/bin/linux/amd64/kubectl" $KUBECTL_SHA256 kubectl
install -m 755 "$work/kubectl" "$bin/kubectl"
echo "installed in $bin: helm $HELM_VERSION, kind $KIND_VERSION, kubectl $KUBECTL_VERSION"
