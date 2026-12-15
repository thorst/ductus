#!/usr/bin/env bash
# 1.1.1 demo: routing without code, and pausing one key. One ADT feed ordered by MRN, four file
# destinations, no code at all:
#   all      everything
#   admits   `when: { MSH-9.2: [A01, A04] }`: the feed sends A08s, so every message is filtered,
#            each with why
#   women    `when: { PID-8: F }`: half the patients
#   lab      one patient (MRN 100003) paused while the feed runs: the lab gets everyone else's,
#            then, resumed, that patient's in order; another (100005) paused until a time ends by
#            itself; a third (100007) paused to quarantine. Naming a key takes `payloads`, and the
#            key reaches neither the engine's log nor the interface's history.
# And 1.1.3's stage timings: every receipt counted, each first try's wait, in /metrics and the API.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
COUNT=200
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB
export DUCTUS_API_URL=http://127.0.0.1:7794
I=keys-adt

mkdir -p "$P/interfaces/$I"
printf 'api: { listen: 127.0.0.1:7794 }\n' >"$P/ductus.yaml"
cat >"$P/interfaces/$I/interface.yaml" <<EOF
name: $I
source: { mllp: { port: 6711 } }
ordering: { key: PID-3.1 }
destinations:
  all: { file: { dir: out/all } }
  admits:
    file: { dir: out/admits }
    when: { MSH-9.2: [A01, A04] }
  women:
    file: { dir: out/women }
    when: { PID-8: F }
  lab: { file: { dir: out/lab } }
EOF

cd "$P"
"$BIN" validate >/dev/null || { "$BIN" validate; echo "FAIL: validation"; exit 1; }
q() { psql -tA "$DB" -c "$1"; }
# This run's messages only (an earlier run's stay in the database).
S=$(q "SELECT coalesce(max(id), 0) FROM messages")
STARTED=$(q "SELECT now()")
D="deliveries d JOIN destinations t ON t.id = d.destination_id JOIN messages m ON m.id = d.message_id AND m.received_at = d.received_at AND m.id > $S"
files() { find "$P/interfaces/$I/out/$1" -type f 2>/dev/null | wc -l; }
"$BIN" run >"$P/run.log" 2>&1 &
ENGINE=$!
# Anything left waiting or held (a failed run) is filtered once the engine has stopped, so a later
# run of this demo doesn't send it.
forget_waiting() {
  psql -q "$DB" -c "UPDATE deliveries SET status = 2, last_error = 'demo-keys ended' WHERE status IN (0, 5) AND destination_id IN (SELECT id FROM destinations WHERE interface = '$I')" \
    -c "DELETE FROM paused_deliveries WHERE destination_id IN (SELECT id FROM destinations WHERE interface = '$I')" \
    -c "DELETE FROM key_pauses WHERE destination_id IN (SELECT id FROM destinations WHERE interface = '$I')" \
    -c "UPDATE messages SET status = 2, last_error = 'demo-keys ended' WHERE status = 0 AND interface = '$I'"
}
trap 'kill -INT $ENGINE 2>/dev/null || true; wait $ENGINE 2>/dev/null || true; forget_waiting || true; forget_tokens "demo-keys-$$%" || true' EXIT
until grep "started interfaces=" "$P/run.log" >/dev/null; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done
echo "engine log: $P/run.log"
export DUCTUS_API_TOKEN=$("$BIN" token create "demo-keys-$$" --role operator --permission payloads --permission audit 2>/dev/null)
plain=$("$BIN" token create "demo-keys-$$-plain" --role operator 2>/dev/null)
viewer=$("$BIN" token create "demo-keys-$$-viewer" --role viewer 2>/dev/null)
api() { curl -s -H "Authorization: Bearer $1" "$DUCTUS_API_URL/api/v1$2"; }

echo "== pause patient 100003 for the lab, then $COUNT ADT messages (10 patients)"
refused=$(DUCTUS_API_TOKEN=$plain "$BIN" pause $I lab --key 100003 2>&1 || true)
"$BIN" pause $I lab --key 100003 --reason "merging MRN 100003 at the lab" | sed 's/^/   /'
"$BIN" gen --to 127.0.0.1:6711 --count $COUNT --patients 10 | tail -1 | sed 's/^/   /'
held=$(q "SELECT count(*) FROM messages WHERE interface = '$I' AND id > $S AND ordering_key = '100003'")
women=$(q "SELECT count(*) FROM messages WHERE interface = '$I' AND id > $S AND convert_from(payload, 'UTF8') ~ 'PID\|[^\r]*\|F\r'")
for _ in $(seq 1 120); do
  [ "$(files all)" = $COUNT ] && [ "$(files lab)" = $((COUNT - held)) ] && [ "$(files women)" = "$women" ] \
    && [ "$(q "SELECT count(*) FROM $D WHERE t.interface = '$I' AND t.name = 'lab' AND d.status = 5")" = "$held" ] && break
  sleep 0.25
done
admits_why=$(q "SELECT DISTINCT d.last_error FROM $D WHERE t.interface = '$I' AND t.name = 'admits'")
admits_filtered=$(q "SELECT count(*) FROM $D WHERE t.interface = '$I' AND t.name = 'admits' AND d.status = 2")
women_files=$(files women)
echo "   all $(files all), admits $(files admits) (filtered $admits_filtered: $admits_why), women $(files women) of $women, lab $(files lab) (holding $held of 100003's)"
pending_103=$(q "SELECT DISTINCT m.status FROM messages m WHERE interface = '$I' AND id > $S AND ordering_key = '100003'")
keys=$(api "$DUCTUS_API_TOKEN" "/interfaces/$I/destinations/lab/keys")
keys_viewer=$(api "$viewer" "/interfaces/$I/destinations/lab/keys")
history=$(api "$viewer" "/interfaces/$I/history?destination=lab")
status=$("$BIN" status 2>&1 || true)

echo "== resume patient 100003"
resumed=$("$BIN" resume $I lab --key 100003)
sed 's/^/   /' <<<"$resumed"
for _ in $(seq 1 120); do [ "$(files lab)" = $COUNT ] && break; sleep 0.25; done
# In order: the lab's deliveries of 100003, by message id, were sent one after another.
in_order=$(q "SELECT coalesce(bool_and(ok), false) FROM (SELECT d.updated_at >= lag(d.updated_at) OVER (ORDER BY d.message_id) IS NOT FALSE AS ok
  FROM $D WHERE t.interface = '$I' AND t.name = 'lab' AND m.ordering_key = '100003' AND d.status = 1) x")

echo "== pause 100005 for 5 s, and 100007 to quarantine; 40 more messages"
before=$(q "SELECT max(id) FROM messages WHERE interface = '$I' AND id > $S")
"$BIN" pause $I lab --key 100005 --until 5s | sed 's/^/   /'
"$BIN" pause $I lab --key 100007 --quarantine --reason "check each at the lab" | sed 's/^/   /'
"$BIN" gen --to 127.0.0.1:6711 --count 40 --patients 10 | tail -1 | sed 's/^/   /'
quarantined=$(q "SELECT count(*) FROM messages WHERE interface = '$I' AND id > $S AND ordering_key = '100007' AND id > $before")
# Ends within 30 s of its time (the queue check): everything but 100007's then reaches the lab.
for _ in $(seq 1 200); do
  [ "$(files lab)" = $((COUNT + 40 - quarantined)) ] && break
  sleep 0.25
done
lab_quarantined=$(q "SELECT count(*) FROM $D WHERE t.interface = '$I' AND t.name = 'lab' AND d.status = 3")
quarantine_why=$(q "SELECT DISTINCT d.last_error FROM $D WHERE t.interface = '$I' AND t.name = 'lab' AND d.status = 3")
ended=$(q "SELECT count(*) FROM audit_log WHERE action = 'destination.resume_key' AND actor_kind = 'system' AND interface = '$I' AND at > '$STARTED'")
echo "   lab $(files lab); quarantined $lab_quarantined: $quarantine_why; ended by the engine at its time: $ended"
"$BIN" resume $I lab --key 100007 >/dev/null
# 1.1.3's stages: every message's receipt, and each lab delivery's first pick-up (the quarantined
# key's never reach the code: not counted). Prometheus series of one destination, as the docs say.
metrics=$(api "$viewer" "/metrics")
received_count=$(sed -n "s/^ductus_receive_seconds_count{interface=\"$I\"} //p" <<<"$metrics")
wait_count=$(sed -n "s/^ductus_wait_seconds_count{interface=\"$I\",destination=\"lab\"} //p" <<<"$metrics")
series=$(grep -c "interface=\"$I\",destination=\"lab\"" <<<"$metrics" || true)
flow=$(api "$viewer" "/interfaces/$I")
echo "   stages: received $received_count, lab's first tries $wait_count; $series Prometheus series for lab"

fail=""
grep "doesn't have the \`payloads\` permission" <<<"$refused" >/dev/null || fail+=" key-without-payloads"
[ "$(files all)" = $((COUNT + 40)) ] || fail+=" all=$(files all)"
[ "$(files admits)" = 0 ] && [ "$admits_filtered" = $COUNT ] || fail+=" admits=$(files admits)/$admits_filtered"
grep 'when: MSH-9.2 is "A08", not A01 or A04' <<<"$admits_why" >/dev/null || fail+=" admits-why"
[ "$women" -gt 0 ] && [ "$women" -lt $COUNT ] && [ "$women_files" = "$women" ] || fail+=" women=$women_files/$women"
[ "$held" -gt 0 ] || fail+=" none-held"
[ "$pending_103" = 0 ] || fail+=" held-messages-not-pending=$pending_103"
grep "\"key\":\"100003\"" <<<"$keys" >/dev/null && grep "\"held\":$held" <<<"$keys" >/dev/null || fail+=" keys-api"
{ grep -q '"keys_hidden":true' <<<"$keys_viewer" && ! grep -q 100003 <<<"$keys_viewer"; } || fail+=" keys-shown-without-payloads"
{ grep -q "paused a key for $I/lab" <<<"$history" && ! grep -q 100003 <<<"$history"; } || fail+=" history"
{ grep -q "‖ keys *1 key paused" <<<"$status" && ! grep -q 100003 <<<"$status"; } || fail+=" status"
grep "sending the $held it held first, in order" <<<"$resumed" >/dev/null || fail+=" resumed"
[ "$in_order" = t ] || fail+=" out-of-order"
[ "$quarantined" -gt 0 ] && [ "$lab_quarantined" = "$quarantined" ] || fail+=" quarantined=$lab_quarantined/$quarantined"
grep "key \`100007\` is paused to quarantine its messages: check each at the lab" <<<"$quarantine_why" >/dev/null || fail+=" quarantine-why"
[ "$ended" = 1 ] || fail+=" until-not-ended=$ended"
[ "$(files lab)" = $((COUNT + 40 - quarantined)) ] || fail+=" lab=$(files lab)"
[ "$received_count" = $((COUNT + 40)) ] && [ "$wait_count" = $((COUNT + 40 - quarantined)) ] || fail+=" stages=$received_count/$wait_count"
grep -q '"wait":{"count":[1-9][0-9]*,"mean_ms":[0-9.]*,"p50_ms":[0-9.]*,"p95_ms":[0-9.]*,"p99_ms"' <<<"$flow" || fail+=" flow-api"
for k in 100003 100005 100007; do grep -q "$k" "$P/run.log" && fail+=" $k-in-log"; done
grep "\"action\":\"destination.pause_key\"" <(api "$DUCTUS_API_TOKEN" "/audit?interface=$I") >/dev/null || fail+=" audit"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; tail -20 "$P/run.log"; exit 1; fi
