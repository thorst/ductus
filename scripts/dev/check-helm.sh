#!/usr/bin/env bash
# The Helm chart (packaging/helm/ductus): lint it, render it as one engine and as a cluster with
# pools and roles, and check what comes out (the strategy, the probes, which pods each Service
# sends to) and that each refusal says why. No Kubernetes needed; scripts/demo-helm.sh installs it
# on kind and rolls it. Run by check.sh (when helm is installed) and by CI.
set -euo pipefail
cd "$(dirname "$0")/../.."
CHART=packaging/helm/ductus
command -v helm >/dev/null || { echo "helm isn't installed (https://helm.sh/docs/intro/install/)"; exit 1; }
fail=""
render() { helm template t "$CHART" "$@"; }
has() { # has <what> <rendered> <text>...
  local what=$1 out=$2; shift 2
  for text in "$@"; do grep -qF -- "$text" <<<"$out" || fail+=" $what:'$text'"; done
}
lacks() {
  local what=$1 out=$2; shift 2
  for text in "$@"; do grep -qF -- "$text" <<<"$out" && fail+=" $what-has:'$text'"; done
  return 0
}
refused() { # refused <what> <reason> <values, YAML>
  local what=$1 reason=$2 out f; f=$(mktemp)
  printf '%s\n' "$3" >"$f"
  if out=$(render -f "$f" 2>&1); then fail+=" $what-not-refused"; return; fi
  grep -qF -- "$reason" <<<"$out" || { echo "$what said: $out"; fail+=" $what-reason"; }
}

# The chart's version is the engine's (Cargo.toml's [workspace.package] version).
cargo=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\([^"]*\)".*/\1/p' Cargo.toml)
grep -q "^version: $cargo\$" "$CHART/Chart.yaml" || fail+=" chart-version(not $cargo)"
grep -q "^appVersion: \"$cargo\"\$" "$CHART/Chart.yaml" || fail+=" app-version(not $cargo)"

echo "== lint"
helm lint --strict "$CHART" >/tmp/ductus-helm-lint.log 2>&1 || { cat /tmp/ductus-helm-lint.log; fail+=" lint"; }

echo "== one engine (the defaults)"
one=$(render --set 'listeners[0].name=adt' --set 'listeners[0].port=6661')
has one "$one" "type: Recreate" "replicas: 1" "image: ghcr.io/thorst/ductus:$cargo" \
  "path: /api/v1/ready" "path: /api/v1/health" "terminationGracePeriodSeconds: 50" "value: \"30s\"" \
  "name: ductus-database" "readOnlyRootFilesystem: true" "runAsUser: 10001" "name: t-ductus-adt" \
  "port: 6661" "name: t-ductus-api" "seconds: 5"
lacks one "$one" "DUCTUS_CLUSTER" "DUCTUS_ROLE" "pool.getductus.com" "PodDisruptionBudget" "DUCTUS_SECRET_KEY"

echo "== a cluster: an intake tier, deliverers, and a pool of its own"
values=$(mktemp)
cat >"$values" <<'EOF'
cluster: east
image: { repository: registry.example/ductus-official, tag: "2026.12" }
secretKey: { existingSecret: ductus-key }
members:
  - { name: intake, role: intake, replicas: 2 }
  - { name: deliver, role: deliver, replicas: 3 }
  - { name: epic, pools: [epic], replicas: 2 }
  - { name: lab, pools: [lab, default], replicas: 1 }
listeners:
  - { name: adt, port: 6661 }
  - { name: epic-adt, port: 6670, pool: epic, nodePort: 30670 }
service: { type: NodePort }
EOF
c=$(render -f "$values")
helm lint --strict "$CHART" -f "$values" >/dev/null 2>&1 || fail+=" lint-cluster"
has cluster "$c" "name: t-ductus-intake" "name: t-ductus-deliver" "name: t-ductus-epic" \
  "type: RollingUpdate" "maxSurge: 1" "maxUnavailable: 0" "value: \"east\"" \
  "image: registry.example/ductus-official:2026.12" "name: ductus-key" "value: \"epic\"" "value: \"lab,default\"" \
  "nodePort: 30670" "type: NodePort"
lacks cluster "$c" "type: Recreate"
# Each listener's Service selects the pods taking input for its pool; deliverers never.
svc() { awk -v n="name: t-ductus-$1" '/^---/{p=0} $0 ~ n && /name:/{p=1} p' <<<"$c"; }
has adt-service "$(svc adt)" 'pool.getductus.com/default: "true"' 'getductus.com/takes-input: "true"'
has epic-service "$(svc epic-adt)" 'pool.getductus.com/epic: "true"'
dep() { awk -v n="name: t-ductus-$1\$" '/^---/{p=0} $0 ~ n{p=1} p' <<<"$c"; }
has deliverers "$(dep deliver)" 'getductus.com/takes-input: "false"' 'value: "deliver"'
has lab "$(dep lab)" 'pool.getductus.com/lab: "true"' 'pool.getductus.com/default: "true"'
# A disruption budget for each member with more than one pod.
[ "$(grep -c "kind: PodDisruptionBudget" <<<"$c")" = 3 ] || fail+=" pdbs($(grep -c "kind: PodDisruptionBudget" <<<"$c"))"

echo "== refusals say why"
# Values files, not --set: `--set members[0].replicas=2` replaces the whole list (Helm's rule).
refused two-engines "without \`cluster:\` there is one engine, so 1" 'members: [{ name: engine, replicas: 2 }]'
refused pools-alone "pools and role need \`cluster:\`" 'members: [{ name: engine, replicas: 1, pools: [epic] }]'
refused two-kinds "so one entry" 'members: [{ name: a, replicas: 1 }, { name: b, replicas: 1 }]'
refused same-name "two entries are named a" '{ cluster: east, members: [{ name: a, replicas: 1 }, { name: a, replicas: 1 }] }'
refused no-intake "no member takes input for it" \
  '{ cluster: east, members: [{ name: a, replicas: 2, role: deliver }], listeners: [{ name: adt, port: 6661 }] }'
refused no-epic-intake "adt is in pool epic" \
  '{ cluster: east, members: [{ name: a, replicas: 2 }], listeners: [{ name: adt, port: 6661, pool: epic }] }'
refused typo "additional properties 'replica' not allowed" 'members: [{ name: engine, replicas: 1, replica: 2 }]'
refused bad-role "/members/0/role" '{ cluster: east, members: [{ name: a, replicas: 2, role: sender }] }'
refused bad-pool "/members/0/pools/0" '{ cluster: east, members: [{ name: a, replicas: 2, pools: [Epic] }] }'
refused no-database "/database/existingSecret" 'database: { existingSecret: "" }'

if [ -n "$fail" ]; then echo "HELM CHART CHECK FAILED:$fail"; exit 1; fi
echo "helm chart: PASS"
