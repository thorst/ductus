#!/usr/bin/env bash
# v1.3.2 demo: database health. The engine reads Postgres's statistics of its own tables every hour
# and runs what they call for (`database: { maintenance: auto }`), or only says so (`report`).
#
#   dbh (MLLP, retention 7w, then 3w): one file destination. History 30 days old, finished.
#   keep (MLLP, retention 7w): a few messages stored after dbh's, in the same partition (other
#        interfaces share a tier's partitions), so the partition can't shrink by losing its end.
#
# 1. `maintenance: report`: dbh's retention is shortened to 3w and confirmed; the change deletes
#    its history (past 21 days), leaving the partition mostly empty space. The next look finds it
#    (and anything else: autovacuum behind, stale statistics) and says the statement to run; the
#    engine runs nothing, so the partition stays its size.
# 2. `maintenance: auto`, with the window open now: the next look runs it, a `VACUUM` first if
#    autovacuum hasn't been by, then the compaction (`VACUUM FULL`): the partition shrinks, the
#    audit log records it, `GET /database` and /metrics show it, and `ductus doctor` says the same.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
HISTORY=${HISTORY:-100000}  # dbh's messages 30 days old (~1 KB each: past the 64 MB a compaction needs)
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB DUCTUS_API_URL=http://127.0.0.1:7794 PGTZ=UTC
q() { psql -tA "$DB" -c "$1"; }
q "TRUNCATE messages, deliveries, dedupe_keys" >/dev/null
q "DELETE FROM retention WHERE interface IN ('dbh', 'keep')" >/dev/null

# The window open from an hour ago to two hours ahead (UTC): what production runs at 01:00-05:00.
WINDOW="$(date -u -d '-1 hour' +%H:00)-$(date -u -d '+2 hours' +%H:00)"
settings() { printf 'api: { listen: 127.0.0.1:7794 }\ntimezone: UTC\ndatabase: { maintenance: %s, window: "%s" }\n' "$1" "$WINDOW" >"$P/ductus.yaml"; }
iface() {
  mkdir -p "$P/interfaces/$1"
  cat >"$P/interfaces/$1/interface.yaml" <<EOF
name: $1
source: { mllp: { port: $2 } }
destinations:
  out: { file: { dir: out/$1 } }
retention: $3
EOF
}
settings report
iface dbh 6697 7w
iface keep 6698 7w

cd "$P"
ENGINE=""
trap 'kill -INT $ENGINE 2>/dev/null || true; wait $ENGINE 2>/dev/null || true; forget_tokens "demo-$$" || true' EXIT
start_engine() {
  "$BIN" run >>"$P/run.log" 2>&1 &
  ENGINE=$!
  until [ "$(grep -c "started interfaces=" "$P/run.log")" -ge "$1" ]; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done
}
stop_engine() { kill -INT $ENGINE; wait $ENGINE 2>/dev/null || true; }
wait_for() {
  local until=$(( $(date +%s) + $1 ))
  until eval "$2"; do
    if [ "$(date +%s)" -ge $until ] || ! kill -0 $ENGINE 2>/dev/null; then
      echo "FAIL: timed out waiting for: $2"; tail -30 "$P/run.log"; exit 1
    fi
    sleep 0.5
  done
}
api() { curl -s -H "Authorization: Bearer $TOKEN" "$DUCTUS_API_URL/api/v1/$1"; }
LEAF=$(q "SELECT ductus_create_tier_partition('messages', 49, current_date - 30)")
size() { q "SELECT pg_total_relation_size('$LEAF')"; }
mb() { echo "$(( $1 / 1048576 )) MB"; }
ran_at() { q "SELECT count(*) FROM audit_log WHERE action = 'database.maintenance' AND subject = '$LEAF' AND at > '$1'"; }

START=$(q "SELECT now()")
echo "== first start registers the interfaces"
start_engine 1
"$BIN" token revoke "demo-$$" >/dev/null 2>&1 || true
TOKEN=$("$BIN" token create "demo-$$" --role operator 2>/dev/null)
export DUCTUS_API_TOKEN=$TOKEN
stop_engine
q "SELECT ductus_ensure_delivery_partitions(49)" >/dev/null
history() { # <interface> <count> <first number>
  q "WITH m AS (
       INSERT INTO messages (received_at, interface, partition_key, payload, status, tier, ordering_key, control_id)
       SELECT current_date - 30 + interval '8 hours' + g * interval '10 ms', '$1', 0,
              convert_to('MSH|^~\\&|EPIC|EAST|DUCTUS|EAST|20261125||ADT^A08^ADT_A01|H' || g || '|P|2.5.1' || chr(13)
                         || 'PID|1||' || (1000000 + g % 3000) || '^^^EAST^MR' || chr(13)
                         || 'NTE|1||' || repeat(md5(g::text), 28) || chr(13), 'UTF8'),
              1, 49, (1000000 + g % 3000)::text, 'H' || g
       FROM generate_series($3, $3 + $2 - 1) g RETURNING id, received_at)
     INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, status, tier)
     SELECT m.id, m.received_at, t.id, 0, 1, 49 FROM m, destinations t WHERE t.interface = '$1'" >/dev/null
}
history dbh "$HISTORY" 1
history keep 200 "$((HISTORY + 1))"
q "ANALYZE $LEAF" >/dev/null
BEFORE=$(size)
echo "   history: $HISTORY of dbh's messages 30 days old (retention 7w), then 200 of keep's: $LEAF is $(mb "$BEFORE")"

echo "== 1. maintenance: report; dbh's retention shortened to 3w, which deletes its history"
sed -i 's/^retention: 7w/retention: 3w/' interfaces/dbh/interface.yaml
start_engine 2
"$BIN" retention confirm dbh | sed 's/^/   /'
wait_for 120 'grep -q "retention change done.*dbh" run.log'
grep -o 'retention change done.*' run.log | tail -1 | sed 's/^/   log: /'
# The change's end wakes the hourly run, but its look comes too soon for Postgres's counts of what
# the change deleted (published within seconds). A restart looks again (its first run is 5 s after
# the start; until then GET /database reads it live).
sleep 3
stop_engine
start_engine 3
wait_for 60 'api database | grep -q "\"target\":\"$LEAF\""'
echo "   \$ curl /api/v1/database (in part)"
api database | python3 -c '
import json, sys
d = json.load(sys.stdin)
print("     score %s, maintenance %s, window %s" % (d["score"], d["maintenance"], d["window"]))
for f in d["findings"]:
    print("     %s %s: %s: %s" % (f["code"], f["severity"], f["target"], f["text"]))
    print("       %s: %s" % ("the engine runs" if f["automatic"] else "to fix it", f["statement"]))
'
report_findings=$(api database | python3 -c "import json,sys; d=json.load(sys.stdin); print(sum(1 for f in d['findings'] if f['target']=='$LEAF' and not f['automatic'] and f['statement']))")
report_ran=$(ran_at "$START")
AFTER_REPORT=$(size)
echo "   nothing run: $LEAF is $(mb "$AFTER_REPORT")"
stop_engine

echo "== 2. maintenance: auto, the window open now ($WINDOW UTC): the next look runs it"
settings auto
SINCE=$(q "SELECT now()")
start_engine 4
wait_for 120 '[ "$(q "SELECT count(*) FROM audit_log WHERE action = '"'"'database.maintenance'"'"' AND subject = '"'"'$LEAF'"'"' AND detail->>'"'"'action'"'"' = '"'"'compact'"'"' AND at > '"'"'$SINCE'"'"'")" -ge 1 ]'
grep -o 'database maintenance: .*' run.log | sed 's/^/   log: /'
echo "   \$ ductus audit --action database.maintenance (the engine's record)"
q "SELECT detail->>'action', detail->>'target', detail->>'took_ms' || ' ms', detail->>'bytes_before', detail->>'bytes_after'
   FROM audit_log WHERE action = 'database.maintenance' AND at > '$SINCE' ORDER BY id" | sed 's/^/     /'
AFTER=$(size)
echo "   $LEAF: $(mb "$BEFORE") before, $(mb "$AFTER") after"
wait_for 30 'api database | grep -q "\"ran\":\[{"'
api metrics | grep '^ductus_database' | sed 's/^/   metrics: /'
echo "   \$ ductus doctor (the engine database's health line)"
"$BIN" doctor 2>/dev/null | grep -E '^ +health|DOC01[5-9]|DOC02' | sed 's/^/   /' || true
doctor_line=$("$BIN" doctor 2>/dev/null | grep -c '^ *health ' || true)
compacted_left=$(api database | python3 -c "import json,sys; d=json.load(sys.stdin); print(sum(1 for f in d['findings'] if f['target']=='$LEAF' and f['code']=='DOC017'))")
kept=$(q "SELECT count(*) FROM messages WHERE interface = 'keep'")
stop_engine
"$BIN" token revoke "demo-$$" >/dev/null

fail=""
[ "$report_findings" -ge 1 ] || fail+=" report-mode-said-nothing"
[ "$report_ran" = 0 ] || fail+=" report-mode-ran($report_ran)"
[ "$AFTER_REPORT" -ge $((BEFORE / 2)) ] || fail+=" shrank-in-report-mode"
[ "$AFTER" -lt $((BEFORE / 4)) ] || fail+=" not-compacted($BEFORE->$AFTER)"
[ "$compacted_left" = 0 ] || fail+=" still-planned"
[ "$doctor_line" -ge 1 ] || fail+=" doctor-silent"
[ "$kept" = 200 ] || fail+=" keep-lost($kept)"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; tail -30 "$P/run.log"; exit 1; fi
