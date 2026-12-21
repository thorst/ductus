#!/usr/bin/env bash
# 1.2.8 demo: destination health routing. One results feed, two receivers that are down:
#   lab     has a `fallback:` (a folder someone loads by hand). After its sends have failed for
#           `after` (3 s here), its messages go to the folder; each message there counts as sent,
#           says so on its page, and the destination's state is `fallback`. Then the lab comes
#           back: the next try of it works, and messages go to the lab again.
#   device  has `hold_after: 1m`: after a minute of failing with nothing delivered, it pauses
#           itself (by the engine, in the audit log), its state is stalled (it alerts), and its
#           messages wait. Once the device is back and someone resumes it, they're all delivered,
#           in order.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB
export DUCTUS_API_URL=http://127.0.0.1:7797
TOKEN="demo-fallback-$$"

mkdir -p "$P/interfaces/results-fb"
printf 'api: { listen: 127.0.0.1:7797 }\n' >"$P/ductus.yaml"
cat >"$P/interfaces/results-fb/interface.yaml" <<'EOF'
name: results-fb
source: { mllp: { port: 6791 } }
ordering: { key: PID-3.1 }
destinations:
  lab:
    mllp: { host: 127.0.0.1, port: 6792, timeout: 2s }
    retry: { initial_backoff: 1s, max_backoff: 2s }
    fallback: { after: 3s, file: { dir: out/held } }
  device:
    mllp: { host: 127.0.0.1, port: 6793, timeout: 2s }
    retry: { initial_backoff: 1s, max_backoff: 5s }
    hold_after: 1m
EOF

cd "$P"
"$BIN" validate >/dev/null || { "$BIN" validate; echo "FAIL: validation"; exit 1; }
q() { psql -tA "$DB" -c "$1"; }
D="deliveries d JOIN destinations t ON t.id = d.destination_id"
# This run's messages only: an earlier run's are still stored.
SINCE=$(q "SELECT coalesce(max(id), 0) FROM messages")
D="$D AND d.message_id > $SINCE"
# Sent to the fallback (`deliveries.fallback` true) or to the lab itself (null there).
lab_sent() { q "SELECT count(*) FROM $D WHERE t.interface = 'results-fb' AND t.name = 'lab' AND d.status = 1 AND d.fallback IS $1"; }
api() { curl -s -H "Authorization: Bearer $DUCTUS_API_TOKEN" "$DUCTUS_API_URL/api/v1$1"; }
# The destination's health state and summary, from the interface's status.
health() {
  api /interfaces/results-fb | python3 -c "import json,sys; d=[d for d in json.load(sys.stdin)['destinations'] if d['name']=='$1'][0]; print(d['health']['state'] + ': ' + d['health']['summary'])"
}
"$BIN" run >"$P/run.log" 2>&1 &
ENGINE=$!
SINKS=""
# What it leaves waiting (a failed run) is filtered once the engine has stopped, so a later demo's
# interface of the same name doesn't send it; and the device's pause is ended.
forget() {
  psql -q "$DB" -c "UPDATE deliveries SET status = 2, last_error = 'demo-fallback ended' WHERE status = 0 AND destination_id IN (SELECT id FROM destinations WHERE interface = 'results-fb')" \
    -c "UPDATE messages SET status = 2, last_error = 'demo-fallback ended' WHERE status = 0 AND interface = 'results-fb'" \
    -c "UPDATE destination_activity SET paused_at = NULL, paused_by = NULL, pause_reason = NULL, reason_by = NULL, reason_at = NULL WHERE destination_id IN (SELECT id FROM destinations WHERE interface = 'results-fb')"
}
trap 'kill -INT $ENGINE $SINKS 2>/dev/null || true; wait $ENGINE 2>/dev/null || true; forget || true; forget_tokens "$TOKEN" || true' EXIT
until grep "started interfaces=" "$P/run.log" >/dev/null; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done
echo "engine log: $P/run.log"
"$BIN" token revoke "$TOKEN" >/dev/null 2>&1 || true
export DUCTUS_API_TOKEN=$("$BIN" token create "$TOKEN" --role operator --permission payloads 2>/dev/null)
began=$(date +%s)

echo "== 20 results while the lab and the device are both down"
timeout 60 "$BIN" gen --to 127.0.0.1:6791 --count 20 --patients 5 | tail -1 | sed 's/^/   /'
for _ in $(seq 1 120); do
  [ "$(lab_sent true)" = 20 ] && break
  sleep 0.25
done
held=$({ find "$P/interfaces/results-fb/out/held" -type f 2>/dev/null || true; } | wc -l)
on_fallback=$(health lab)
echo "   lab: $(lab_sent true) sent to the fallback, $held files in out/held"
echo "   lab: $on_fallback"
first=$(q "SELECT min(d.message_id) FROM $D WHERE t.interface = 'results-fb' AND t.name = 'lab'")
page=$(api "/messages/$first")
lab_delivery=$(python3 -c "import json,sys; d=[d for d in json.load(sys.stdin)['deliveries'] if d['destination']=='lab'][0]; print(d['status'], d['fallback'], d['last_error'])" <<<"$page")
echo "   message $first for the lab: $lab_delivery"
metric=$(api /metrics | grep '^ductus_fallback_sent_total{interface="results-fb",destination="lab"}' || true)
echo "   $metric"

echo "== the lab is back: 10 more"
"$BIN" sink --port 6792 >"$P/lab.log" 2>&1 &
LAB=$!
SINKS+=" $LAB"
sleep 3 # past the next try of the lab (at most `max_backoff` away)
timeout 60 "$BIN" gen --to 127.0.0.1:6791 --count 10 --patients 5 --offset 1000 | tail -1 | sed 's/^/   /'
for _ in $(seq 1 120); do
  [ "$(lab_sent 'NOT TRUE')" = 10 ] && break
  sleep 0.25
done
back=$(health lab)
echo "   lab: $(lab_sent 'NOT TRUE') sent to the lab itself; $back"

echo "== the device has failed for a minute: it holds itself"
for _ in $(seq 1 120); do
  q "SELECT paused_by FROM destination_activity a JOIN destinations t ON t.id = a.destination_id WHERE t.interface = 'results-fb' AND t.name = 'device'" | grep engine >/dev/null && break
  sleep 1
done
held_at=$(($(date +%s) - began))
stalled=$(health device)
echo "   after ${held_at}s: device: $stalled"
audit=$(q "SELECT actor_name || ' ' || action || ' ' || subject FROM audit_log WHERE action = 'destination.pause' AND subject = 'results-fb/device' ORDER BY id DESC LIMIT 1")
echo "   audit log: $audit"
retries_held=$(q "SELECT attempts FROM $D WHERE t.interface = 'results-fb' AND t.name = 'device' AND d.status = 0 ORDER BY d.message_id LIMIT 1")
sleep 6
retries_later=$(q "SELECT attempts FROM $D WHERE t.interface = 'results-fb' AND t.name = 'device' AND d.status = 0 ORDER BY d.message_id LIMIT 1")
echo "   its first message's attempts: $retries_held, 6 s later $retries_later (nothing retried while held)"

echo "== the device is back; someone resumes it"
"$BIN" sink --port 6793 >"$P/device.log" 2>&1 &
DEVICE=$!
SINKS+=" $DEVICE"
"$BIN" resume results-fb device | sed 's/^/   /'
for _ in $(seq 1 120); do
  [ "$(q "SELECT count(*) FROM $D WHERE t.interface = 'results-fb' AND t.name = 'device' AND d.status = 1")" = 30 ] && break
  sleep 0.25
done
sleep 0.5
kill -INT $LAB $DEVICE; wait $LAB $DEVICE 2>/dev/null || true
SINKS=""
echo "   lab: $(tail -1 "$P/lab.log")"
echo "   device: $(tail -1 "$P/device.log")"

fail=""
[ "$held" = 20 ] || fail+=" held-files=$held"
grep '^fallback: on its fallback since [0-9:]* (last error: .*), 20 sent there' <<<"$on_fallback" >/dev/null || fail+=" state-fallback"
grep '^sent True ' <<<"$lab_delivery" >/dev/null || fail+=" page-fallback"
grep ' 20$' <<<"$metric" >/dev/null || fail+=" metric"
grep '^ok' <<<"$back" >/dev/null || fail+=" lab-back"
grep -q "final: received 10 | unique 10 | duplicates 0 | out of order 0" "$P/lab.log" || fail+=" lab-sink"
[ "$held_at" -ge 60 ] && [ "$held_at" -le 90 ] || fail+=" held-after=${held_at}s"
grep '^stalled: held by the engine at [0-9:]*: nothing delivered for 1 min (`hold_after`); last error: .*resume it once the receiver is back, 30 waiting' <<<"$stalled" >/dev/null || fail+=" state-held"
[ "$audit" = "engine destination.pause results-fb/device" ] || fail+=" audit=$audit"
[ "$retries_held" = "$retries_later" ] || fail+=" retried-while-held"
grep -q "final: received 30 | unique 30 | duplicates 0 | out of order 0" "$P/device.log" || fail+=" device-sink"
[ "$(lab_sent 'NOT TRUE')" = 10 ] || fail+=" lab-itself=$(lab_sent 'NOT TRUE')"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; tail -20 "$P/run.log"; exit 1; fi
