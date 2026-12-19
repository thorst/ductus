#!/usr/bin/env bash
# The Helm chart (packaging/helm/ductus) on a real Kubernetes: a kind cluster on this machine,
# Postgres and a receiver in it, the engine installed by the chart, then a new image rolled out
# while a sender streams ADT through a NodePort. Checks: every pod ready (/api/v1/ready) before the
# install returns, every message sent once, each patient's in order, every pod on the new image.
#   One engine (the default): the chart's Recreate, so the sender waits out the gap (measured).
#   CLUSTER=<name> (the official build's BIN): two members, RollingUpdate; a new pod joins before
#   an old one stops, so the sender is never refused for long (measured).
# The image: IMAGE=<an image> (CI: the release image the docker demo built, ductus:dev) with the
# project added; else BIN (default ~/target/release/ductus) on this machine's Ubuntu, which is how
# the official build is tried (no official image yet). The sender is BIN, or the image's own `gen`
# on the host's network. KEEP=1 leaves the kind cluster (`kind delete cluster --name ductus-demo`
# removes it). Needs: Docker, kind, helm, kubectl, psql (scripts/dev/k8s-tools.sh installs the
# three); ports 30661, 30700, 30432 on 127.0.0.1.
set -euo pipefail

cd "$(dirname "$0")/.."
BASE=${IMAGE:-}
[ -n "$BASE" ] || BIN=$(realpath "${BIN:-$HOME/target/release/ductus}")
CLUSTER=${CLUSTER:-}
COUNT=${COUNT:-3000}
RATE=${RATE:-150}
KIND=ductus-demo
IMAGE=ductus-demo
IF=helm-adt
W=$(mktemp -d)
export KUBECONFIG=$W/kubeconfig
for tool in docker kind helm kubectl psql; do
  command -v $tool >/dev/null || { echo "FAIL: $tool isn't installed"; exit 1; }
done
cleanup() {
  [ -n "${GEN:-}" ] && kill "$GEN" 2>/dev/null
  if [ "${KEEP:-0}" = 1 ]; then echo "(kept: KUBECONFIG=$KUBECONFIG kubectl get pods)"; else kind delete cluster --name $KIND >/dev/null 2>&1 || true; fi
}
trap cleanup EXIT
fail=""

mkdir -p "$W/image/project/interfaces/$IF"
cat >"$W/image/project/interfaces/$IF/interface.yaml" <<EOF
name: $IF
source: { mllp: { port: 6661 } }
ordering: { key: PID-3.1, partitions: 8 }
destinations: { receiver: { mllp: { host: sink, port: 6662, timeout: 2s } } }
EOF
touch "$W/image/project/ductus.yaml"
if [ -z "$BASE" ]; then
  BASE=ductus-demo-base
  mkdir -p "$W/base"
  cp "$BIN" "$W/base/ductus"
  . /etc/os-release
  cat >"$W/base/Dockerfile" <<EOF
FROM ubuntu:$VERSION_ID
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/* \\
    && useradd --system --uid 10001 --user-group --home-dir /project --no-create-home ductus
COPY ductus /usr/local/bin/ductus
USER ductus
WORKDIR /project
ENTRYPOINT ["ductus"]
CMD ["run"]
EOF
  docker build -q -t $BASE "$W/base" >/dev/null
fi
# v1 and v2: the same engine, a new tag to roll out.
cat >"$W/image/Dockerfile" <<'EOF'
ARG BASE
FROM $BASE
COPY project /project
ARG REV
LABEL demo.rev=$REV
EOF
for rev in v1 v2; do docker build -q -t $IMAGE:$rev --build-arg BASE=$BASE --build-arg REV=$rev "$W/image" >/dev/null; done
echo "== the image: $BASE ($(docker run --rm $IMAGE:v1 --version)), with the project added (tags v1 and v2)"
# The sender: BIN, or the image's own on the host's network (the node ports are on 127.0.0.1).
gen() { if [ -n "${BIN:-}" ]; then "$BIN" gen "$@"; else docker run --rm --network host $IMAGE:v1 gen "$@"; fi; }

echo "== a kind cluster"
kind delete cluster --name $KIND >/dev/null 2>&1 || true
cat >"$W/kind.yaml" <<EOF
kind: Cluster
apiVersion: kind.x-k8s.io/v1alpha4
nodes:
  - role: control-plane
    extraPortMappings:
      - { containerPort: 30661, hostPort: 30661, listenAddress: 127.0.0.1 }
      - { containerPort: 30700, hostPort: 30700, listenAddress: 127.0.0.1 }
      - { containerPort: 30432, hostPort: 30432, listenAddress: 127.0.0.1 }
EOF
started=$(date +%s)
kind create cluster --name $KIND --config "$W/kind.yaml" --kubeconfig "$KUBECONFIG" --wait 120s >/dev/null 2>&1
# Only our images: a multi-platform one pulled here (postgres:18) holds this machine's layers
# only, which kind's import refuses; the node pulls Postgres itself.
kind load docker-image --name $KIND $IMAGE:v1 $IMAGE:v2 >/dev/null
echo "   up in $(($(date +%s) - started)) s: $(kubectl version -o json | sed -n 's/.*"gitVersion": "\(v[^"]*\)".*/\1/p' | tail -1)"

echo "== Postgres and a receiver in it"
kubectl apply -f - >/dev/null <<EOF
apiVersion: apps/v1
kind: Deployment
metadata: { name: postgres }
spec:
  selector: { matchLabels: { app: postgres } }
  template:
    metadata: { labels: { app: postgres } }
    spec:
      containers:
        - name: postgres
          image: postgres:18
          env:
            - { name: POSTGRES_USER, value: ductus }
            - { name: POSTGRES_PASSWORD, value: demo }
          readinessProbe: { exec: { command: [pg_isready, -U, ductus] }, periodSeconds: 1 }
---
apiVersion: v1
kind: Service
metadata: { name: postgres }
spec:
  type: NodePort
  selector: { app: postgres }
  ports: [{ port: 5432, nodePort: 30432 }]
---
apiVersion: apps/v1
kind: Deployment
metadata: { name: sink }
spec:
  selector: { matchLabels: { app: sink } }
  template:
    metadata: { labels: { app: sink } }
    spec:
      containers:
        - { name: sink, image: "$IMAGE:v1", imagePullPolicy: Never, args: [sink, --port, "6662"] }
---
apiVersion: v1
kind: Service
metadata: { name: sink }
spec:
  selector: { app: sink }
  ports: [{ port: 6662 }]
EOF
kubectl create secret generic ductus-database --from-literal=url=postgres://ductus:demo@postgres/ductus >/dev/null
kubectl rollout status deploy/postgres deploy/sink --timeout=300s >/dev/null
DB=postgres://ductus:demo@127.0.0.1:30432/ductus
q() { psql -tA "$DB" -c "$1"; }

echo "== helm install ($([ -n "$CLUSTER" ] && echo "cluster $CLUSTER, 2 members" || echo "one engine"))"
cat >"$W/values.yaml" <<EOF
image: { repository: $IMAGE, tag: v1, pullPolicy: Never }
cluster: "$CLUSTER"
members: [{ name: engine, replicas: $([ -n "$CLUSTER" ] && echo 2 || echo 1) }]
listeners: [{ name: adt, port: 6661, nodePort: 30661 }]
service: { type: NodePort }
api: { service: { type: NodePort, nodePort: 30700 } }
EOF
started=$(date +%s.%N)
helm install demo packaging/helm/ductus -f "$W/values.yaml" --wait --timeout 5m >"$W/install.log" 2>&1 || {
  cat "$W/install.log"; kubectl get pods; kubectl logs -l app.kubernetes.io/instance=demo --tail 30; exit 1; }
printf '   installed and ready in %.1f s: %s\n' "$(awk "BEGIN { print $(date +%s.%N) - $started }")" \
  "$(kubectl get pods -l app.kubernetes.io/instance=demo --no-headers | awk '{ printf "%s %s %s; ", $1, $2, $3 }')"
# Retried: the node port can answer a moment after the pods are ready (kube-proxy's rules).
# The first pods' logs, for a failure after they're gone (rolled away).
sleep 3
for pod in $(kubectl get pods -l app.kubernetes.io/instance=demo -o name); do kubectl logs "$pod" >"$W/first-${pod#pod/}.log"; done
ready=$(curl -s --retry 10 --retry-all-errors --retry-delay 1 http://127.0.0.1:30700/api/v1/ready || true)
echo "   GET /api/v1/ready: $ready"
[ "$ready" = '{"ready":true}' ] || fail+=" not-ready"

sent() { q "SELECT count(*) FROM messages WHERE interface = '$IF' AND status = 1"; }
waiting() { q "SELECT count(*) FROM messages WHERE interface = '$IF' AND status = 0"; }
out_of_order() {
  q "SELECT count(*) FROM (
       SELECT d.updated_at < lag(d.updated_at) OVER (PARTITION BY m.ordering_key ORDER BY m.id) AS early
       FROM messages m JOIN deliveries d ON d.message_id = m.id AND d.received_at = m.received_at
       WHERE m.interface = '$IF' AND d.status = 1) t WHERE early"
}

echo "== a new image rolled out while $COUNT messages stream in ($RATE/s)"
gen --to 127.0.0.1:30661 --count "$COUNT" --patients 50 --rate "$RATE" >"$W/gen.log" 2>&1 &
GEN=$!
sleep 3
started=$(date +%s.%N)
helm upgrade demo packaging/helm/ductus --reuse-values --set image.tag=v2 --wait --timeout 5m >"$W/upgrade.log" 2>&1 || {
  cat "$W/upgrade.log"; kubectl get pods; fail+=" upgrade"; }
rolled=$(date +%s.%N)
printf '   rolled out in %.1f s\n' "$(awk "BEGIN { print $rolled - $started }")"
wait $GEN || fail+=" gen"
GEN=""
sed 's/^/   sender: /' "$W/gen.log"
until=$((SECONDS + 60))
while [ $SECONDS -lt $until ] && { [ "$(sent)" -lt "$COUNT" ] || [ "$(waiting)" != 0 ]; }; do sleep 0.5; done
stored=$(q "SELECT count(*) FROM messages WHERE interface = '$IF'")
distinct=$(q "SELECT count(DISTINCT control_id) FROM messages WHERE interface = '$IF'")
echo "   stored $stored ($distinct different), sent $(sent), waiting $(waiting), out of order $(out_of_order)"
[ "$distinct" = "$COUNT" ] || fail+=" lost($distinct)"
[ "$(sent)" -ge "$COUNT" ] && [ "$(waiting)" = 0 ] || fail+=" not-sent"
[ "$(out_of_order)" = 0 ] || fail+=" order"
[ "$stored" = "$distinct" ] || echo "   ($((stored - distinct)) stored twice: a sender resending what it had no ACK for, as at-least-once allows)"
images=$(kubectl get pods -l app.kubernetes.io/instance=demo -o jsonpath='{range .items[*]}{.spec.containers[0].image}{"\n"}{end}' | sort -u)
echo "   pods now on: $images"
[ "$images" = "$IMAGE:v2" ] || fail+=" old-pods"
if [ -n "$CLUSTER" ]; then
  # `helm upgrade --wait` returns once the new pods are ready; the last old one may still be
  # stopping (its preStop, then a clean stop): it leaves the cluster within its grace period.
  members() { q "SELECT count(*) FROM engines WHERE cluster = '$CLUSTER' AND stopped_at IS NULL"; }
  until=$((SECONDS + 60))
  while [ $SECONDS -lt $until ] && [ "$(members)" != 2 ]; do sleep 0.5; done
  printf '   live members: %s (%.1f s after the roll returned); clean stops: %s\n' "$(members)" \
    "$(awk "BEGIN { print $(date +%s.%N) - $rolled }")" \
    "$(q "SELECT count(*) FROM engines WHERE cluster = '$CLUSTER' AND stopped_at IS NOT NULL")"
  [ "$(members)" = 2 ] || {
    q "SELECT instance, host, pid, started_at, stopped_at FROM engines WHERE cluster = '$CLUSTER' ORDER BY started_at"
    fail+=" members($(members))"; }
fi
if kubectl logs -l app.kubernetes.io/instance=demo --tail -1 | grep -E "ERROR|panicked" >/dev/null; then
  kubectl logs -l app.kubernetes.io/instance=demo --tail -1 | grep -E "ERROR|panicked" | head -5
  fail+=" errors-logged"
fi

if [ -n "$fail" ]; then
  for f in "$W"/first-*.log; do echo "--- $(basename "$f") (rolled away)"; grep -vE "WARN|certificates" "$f" | tail -25; done
  kubectl get pods
  kubectl logs -l app.kubernetes.io/instance=demo --tail 40
  echo "FAIL:$fail"
  exit 1
fi
echo "PASS"
