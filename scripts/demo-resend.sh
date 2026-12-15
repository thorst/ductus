#!/usr/bin/env bash
# 1.1.2 demo: resending a period to one destination. An ADT feed ordered by MRN; `lab` takes only
# women at first (`when: { PID-8: F }`), so the men's messages are filtered for it. Then the
# engine restarts with lab taking everyone and a new destination, `archive`, which has no delivery
# of anything received before it. Then:
#   - `ductus resend ... archive --missing --dry-run` says what would go and changes nothing;
#   - `--missing` to archive backfills it: every message of the period, in order;
#   - `--missing` to lab sends the men's messages it filtered;
#   - `--all --key 100003` sends one patient's again, sent ones too (naming a key takes
#     `payloads`; the key reaches neither the engine's log nor the history);
#   - an empty period is refused before anything is asked.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
COUNT=${COUNT:-100}
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB
export DUCTUS_API_URL=http://127.0.0.1:7795
I=resend-adt

mkdir -p "$P/interfaces/$I"
printf 'api: { listen: 127.0.0.1:7795 }\n' >"$P/ductus.yaml"
config() {
  cat >"$P/interfaces/$I/interface.yaml" <<EOF
name: $I
source: { mllp: { port: 6712 } }
ordering: { key: PID-3.1 }
destinations:
$1
EOF
}
config '  lab:
    file: { dir: out/lab }
    when: { PID-8: F }'

cd "$P"
"$BIN" validate >/dev/null || { "$BIN" validate; echo "FAIL: validation"; exit 1; }
q() { psql -tA "$DB" -c "$1"; }
# This run's messages only (an earlier run's stay in the database).
S=$(q "SELECT coalesce(max(id), 0) FROM messages")
# The resends' period: since this run started (an earlier run's messages are there too).
SINCE=$(q "SELECT to_char(now() AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"')")
D="deliveries d JOIN destinations t ON t.id = d.destination_id JOIN messages m ON m.id = d.message_id AND m.received_at = d.received_at AND m.id > $S"
# A folder not made yet holds 0 (find fails on it: under pipefail that would end the script).
files() { { find "$P/interfaces/$I/out/$1" -type f 2>/dev/null || true; } | wc -l; }
ENGINE=
start() {
  "$BIN" run >>"$P/run.log" 2>&1 &
  ENGINE=$!
  until [ "$(grep -c "started interfaces=" "$P/run.log")" = "$1" ]; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done
}
stop() { kill -INT $ENGINE 2>/dev/null || true; wait $ENGINE 2>/dev/null || true; }
# Anything left waiting (a failed run) is filtered once the engine has stopped, so a later run of
# this demo doesn't send it.
forget_waiting() {
  psql -q "$DB" -c "UPDATE deliveries SET status = 2, last_error = 'demo-resend ended' WHERE status = 0 AND destination_id IN (SELECT id FROM destinations WHERE interface = '$I')" \
    -c "UPDATE messages SET status = 2, last_error = 'demo-resend ended' WHERE status = 0 AND interface = '$I'"
}
trap 'stop; forget_waiting || true; forget_tokens "demo-resend-$$%" || true' EXIT
start 1
echo "engine log: $P/run.log"
export DUCTUS_API_TOKEN=$("$BIN" token create "demo-resend-$$" --role operator --permission payloads --permission audit 2>/dev/null)
plain=$("$BIN" token create "demo-resend-$$-plain" --role operator 2>/dev/null)
viewer=$("$BIN" token create "demo-resend-$$-viewer" --role viewer 2>/dev/null)
api() { curl -s -H "Authorization: Bearer $1" "$DUCTUS_API_URL/api/v1$2"; }

echo "== $COUNT ADT messages (10 patients); lab takes only women"
"$BIN" gen --to 127.0.0.1:6712 --count $COUNT --patients 10 | tail -1 | sed 's/^/   /'
women=$(q "SELECT count(*) FROM messages WHERE interface = '$I' AND id > $S AND convert_from(payload, 'UTF8') ~ 'PID\|[^\r]*\|F\r'")
for _ in $(seq 1 120); do
  [ "$(q "SELECT count(*) FROM $D WHERE t.interface = '$I' AND d.status <> 0")" = $COUNT ] && break
  sleep 0.25
done
echo "   lab $(files lab) of $COUNT (women: $women; the rest filtered)"
lab_first=$(files lab)

echo "== restart: lab takes everyone, and a new destination, archive"
stop
config '  lab: { file: { dir: out/lab } }
  archive: { file: { dir: out/archive } }'
start 2
preview=$("$BIN" resend $I archive --since "$SINCE" --missing --dry-run)
sed 's/^/   /' <<<"$preview"
archive_before=$(files archive)

echo "== backfill archive, then send lab what it filtered"
T0=$(date +%s.%N)
backfill=$("$BIN" resend $I archive --since "$SINCE" --missing --reason "backfill the new archive")
echo "   (the backfill took $(awk "BEGIN { printf \"%.1f\", $(date +%s.%N) - $T0 }") s, its preview included)"
sed 's/^/   /' <<<"$backfill"
missing=$("$BIN" resend $I lab --since "$SINCE" --missing)
sed 's/^/   /' <<<"$missing"
for _ in $(seq 1 120); do [ "$(files archive)" = $COUNT ] && [ "$(files lab)" = $COUNT ] && break; sleep 0.25; done
echo "   archive $(files archive), lab $(files lab)"
# The archive's in id order: each delivery was sent no earlier than the one before it.
in_order=$(q "SELECT coalesce(bool_and(ok), false) FROM (SELECT d.updated_at >= lag(d.updated_at) OVER (PARTITION BY m.ordering_key ORDER BY d.message_id) IS NOT FALSE AS ok
  FROM $D WHERE t.interface = '$I' AND t.name = 'archive' AND d.status = 1) x")
again=$("$BIN" resend $I archive --since "$SINCE" --missing)

echo "== one patient again to lab, sent ones too"
# Pending deliveries are never touched: wait until the lab's last ones are marked sent.
for _ in $(seq 1 120); do
  [ "$(q "SELECT count(*) FROM $D WHERE t.interface = '$I' AND d.status = 0")" = 0 ] && break
  sleep 0.25
done
refused=$(DUCTUS_API_TOKEN=$plain "$BIN" resend $I lab --since "$SINCE" --all --key 100003 2>&1 || true)
n3=$(q "SELECT count(*) FROM messages WHERE interface = '$I' AND id > $S AND ordering_key = '100003'")
keyed=$("$BIN" resend $I lab --since "$SINCE" --all --key 100003 --reason "the lab lost MRN 100003's")
sed 's/^/   /' <<<"$keyed"
for _ in $(seq 1 120); do
  [ "$(q "SELECT count(*) FROM $D WHERE t.interface = '$I' AND t.name = 'lab' AND d.status = 0")" = 0 ] && break
  sleep 0.25
done
resent3=$(q "SELECT count(*) FROM message_actions a JOIN destinations t ON t.id = a.destination_id WHERE t.interface = '$I' AND t.name = 'lab' AND a.message_id > $S AND a.reason LIKE 'the lab lost%'")
empty=$("$BIN" resend $I lab --since "2026-01-02T00:00:00Z" --until "2026-01-01T00:00:00Z" 2>&1 || true)
history=$(api "$viewer" "/interfaces/$I/history?destination=archive")
history_lab=$(api "$viewer" "/interfaces/$I/history?destination=lab")
audit=$(api "$DUCTUS_API_TOKEN" "/audit?interface=$I")

fail=""
[ "$women" -gt 0 ] && [ "$lab_first" = "$women" ] || fail+=" lab-first=$lab_first/$women"
grep "$COUNT messages to send again (missing)" <<<"$preview" | grep "$COUNT with no delivery" >/dev/null || fail+=" preview"
grep -q "nothing sent (--dry-run)" <<<"$preview" && [ "$archive_before" = 0 ] || fail+=" dry-run-sent=$archive_before"
grep -q "sent $COUNT messages again" <<<"$backfill" || fail+=" backfill"
grep -q "sent $((COUNT - women)) messages again" <<<"$missing" && grep -q "$((COUNT - women)) filtered" <<<"$missing" || fail+=" missing"
[ "$(files archive)" = $COUNT ] && [ "$(files lab)" = $COUNT ] || fail+=" files=$(files archive)/$(files lab)"
[ "$in_order" = t ] || fail+=" out-of-order"
grep -q "nothing to send again" <<<"$again" || fail+=" twice"
grep -q "doesn't have the \`payloads\` permission" <<<"$refused" || fail+=" key-without-payloads"
grep -q "sent $n3 messages again" <<<"$keyed" && [ "$resent3" = "$n3" ] || fail+=" keyed=$resent3/$n3"
grep -q "the period is empty" <<<"$empty" || fail+=" empty-period"
grep -q "sent $COUNT messages again to $I/archive (missing)" <<<"$history" || fail+=" history"
{ grep -q "sent $n3 messages of one key again to $I/lab (all)" <<<"$history_lab" && ! grep -q 100003 <<<"$history_lab"; } || fail+=" history-key"
grep -q 100003 "$P/run.log" && fail+=" key-in-log"
grep -q '"action":"destination.resend"' <<<"$audit" && grep -q '"none":'$COUNT <<<"$audit" || fail+=" audit"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; tail -20 "$P/run.log"; exit 1; fi
