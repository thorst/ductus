#!/usr/bin/env bash
# The lab example the docs' outputs come from, run on this build, so a release can show what it
# prints (docs/STYLE.md: commands shown were run, outputs are what they printed). One engine on a
# database of its own (`ductus_lab`, made and dropped here): `ductus init`'s adt-in sending to
# `archive` (files) and to `lab` (MLLP, to a `ductus sink`), 300 messages. Each step's command and
# output go to $OUT/<step>.txt, ending with its exit code:
#
#   audit            ductus audit export (an ops-probe token paused and resumed lab): cli.md
#   check            ductus upgrade --check: upgrade.md
#   check-json       ductus upgrade --check --json | head -12: upgrade.md
#   replay           ductus replay --since 1h: resend.md
#   check-fail       upgrade --check --replay 1h with MSH-5 changed and not committed: upgrade.md
#   replay-baseline  ductus replay --baseline HEAD --report replay.html, the same change: upgrade.md
#   owner            a second `ductus run` on the same project and database, refused: troubleshooting.md
#   handover         ductus handover after a commit of todd's: upgrade.md
#   handover-warn    that commit amended, then Ann hands over: the warning, deployments.md
#   manifest, tar    demo-release's project (the interface renamed), its first release: releases.md
#
# releases.md's other blocks come from demo-release.sh and demo-promote.sh: run each with
# TRANSCRIPT=file and swap them in with `python3 scripts/dev/docs-rerecord.py`. The blocks from
# this lab are copied by hand (the pages elide some lines with `…` and show `~/` or `…/` paths);
# compare each with what's on its page: what changed beyond the version, times and ids is drift
# worth a line in the commit.
#
# Needs this machine's ports 6661 (the MLLP source), 7700 (the API) and 7799 free: no engine
# running here. Usage: bash scripts/dev/docs-lab.sh [OUT]  (default: a new temporary folder)
set -uo pipefail
cd "$(dirname "$0")/../.."
source scripts/dev/db.sh
BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
OUT=$(realpath -m "${1:-$(mktemp -d)}")
mkdir -p "$OUT"
W=$(mktemp -d)
P=$W/lab
ADMIN=$DUCTUS_DATABASE_URL
LAB=${DUCTUS_DATABASE_URL/\/$PGDATABASE_//ductus_lab}
SINK=17771
mkdir "$W/bin" && ln -s "$BIN" "$W/bin/ductus"
export PATH="$W/bin:$PATH" DUCTUS_DATABASE_URL=$LAB
g() { git -c core.autocrlf=false -c user.name="${USER:-todd}" -c user.email=lab@example.org "$@"; }
# A step: the command as shown, run by bash in the project ($P); the temporary folder shown as ~.
step() {
  local name=$1 command=$2
  { echo "\$ $command"; (cd "$P" && bash -o pipefail -c "$command" 2>&1); echo "[exit $?]"; } |
    sed "s|$W|$HOME|g" >"$OUT/$name.txt"
  echo "$name: $(tail -1 "$OUT/$name.txt")"
}
cleanup() {
  for pid in $(pgrep -f "$W/bin/ductus run" 2>/dev/null) ${SINKPID:-}; do kill -INT "$pid" 2>/dev/null; done
  sleep 2
  psql -q "$ADMIN" -c "DROP DATABASE IF EXISTS ductus_lab WITH (FORCE)" 2>/dev/null
  rm -rf "$W"
}
trap cleanup EXIT

psql -q "$ADMIN" -c "DROP DATABASE IF EXISTS ductus_lab WITH (FORCE)" -c "CREATE DATABASE ductus_lab" 2>/dev/null || exit 1

# The project: init's adt-in, and a lab destination with the same code.
ductus init "$P" >/dev/null
sed -i "s|^    script: archive.ts .*|&\n  lab:\n    mllp: { host: 127.0.0.1, port: $SINK }\n    script: lab.ts|" "$P/interfaces/adt-in/interface.yaml"
grep -q "^  lab:" "$P/interfaces/adt-in/interface.yaml" || { echo "FAIL: init's interface.yaml changed: add the lab destination by hand here"; exit 1; }
cp "$P/interfaces/adt-in/archive.ts" "$P/interfaces/adt-in/lab.ts"
(cd "$P" && g init -q -b main && g add . && g commit -qm "adt-in: archive and lab")

"$BIN" sink --port $SINK >"$W/sink.log" 2>&1 &
SINKPID=$!
(cd "$P" && DUCTUS_CONTROL=$W/control ductus run >"$W/engine.log" 2>&1) &
for _ in $(seq 1 100); do grep -q "started interfaces=" "$W/engine.log" && break; sleep 0.2; done
grep -q "started interfaces=" "$W/engine.log" || { cat "$W/engine.log"; exit 1; }

# An operator token pauses and resumes the lab (the audit export's rows).
TOKEN=$(cd "$P" && ductus token create ops-probe --role operator --permission payloads 2>/dev/null)
curl -sS -X POST -H "Authorization: Bearer $TOKEN" http://127.0.0.1:7700/api/v1/interfaces/adt-in/destinations/lab/pause >/dev/null
curl -sS -X DELETE -H "Authorization: Bearer $TOKEN" http://127.0.0.1:7700/api/v1/interfaces/adt-in/destinations/lab/pause >/dev/null

"$BIN" gen --to 127.0.0.1:6661 --count 300 --patients 30 --rate 100 >"$W/gen.log" 2>&1
tail -1 "$W/gen.log"
sleep 5 # every message delivered (300 at 100/s to a local sink)

step audit "ductus audit export --since $(date -u +%F)"
step check "ductus upgrade --check"
step check-json "ductus upgrade --check --json | head -12"
step replay "ductus replay --since 1h"

# A change not committed: every message's MSH-5 becomes LAB, and the test fails.
sed -i 's/"RECEIVER"/"LAB"/' "$P/interfaces/adt-in/archive.ts" "$P/interfaces/adt-in/lab.ts"
step check-fail "ductus upgrade --check --replay 1h"
step replay-baseline "ductus replay --since 1h --baseline HEAD --report replay.html"
(cd "$P" && g checkout -q -- . && rm -f replay.html)

# A second engine on the same project and database: refused, exit 3.
step owner "env -u DUCTUS_CONTROL ductus run --api-listen 127.0.0.1:7799"

# A handover after a commit (upgrade.md's lines).
sed -i 's|^  msg.set("MSH-5", "RECEIVER");|&\n  // wards: PV1-3|' "$P/interfaces/adt-in/lab.ts"
(cd "$P" && g commit -qam "lab: wards")
step handover "ductus handover --control $W/control"
# That commit rewritten (as a colleague's checkout has it), and someone else hands over: the
# warning (`sudo` sets SUDO_USER, which says who asks).
sed -i 's|// wards: PV1-3|// wards need PV1-3|' "$P/interfaces/adt-in/lab.ts"
(cd "$P" && g -c user.name=ann commit -qa --amend -m "wards need PV1-3")
step handover-warn "SUDO_USER=ann ductus handover --control $W/control -m \"wards need PV1-3\""

# releases.md's manifest: demo-release's project (init's, the interface renamed), its first release.
P=$W/integrations
ductus init "$P" >/dev/null
sed -i "s/^name: adt-in$/name: release-demo-adt/" "$P/interfaces/adt-in/interface.yaml"
(cd "$P" && git init -q -b main && git add . && git -c user.name="Ann Example" -c user.email=ann@example.org commit -qm "first interface")
step manifest "env -u DUCTUS_DATABASE_URL ductus release -m \"first release\" --json"
step tar "tar tzf .ductus/releases/integrations-*.tar.gz"

echo "outputs: $OUT"
