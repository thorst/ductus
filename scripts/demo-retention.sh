#!/usr/bin/env bash
# v0.5 demo: retention. Each interface keeps its messages for 1, 3 or 7 weeks; old messages go
# by dropping whole partitions, never by deleting rows from the busy tables.
#
#   adt  (MLLP, retention 7w): four days of history, 3 to 120 days old, plus live traffic.
#   lab  (MLLP, no retention: this project's ductus.yaml says 3w): history 28 and 35 days old.
#
# 1. Startup drops what's expired: adt's 120-day-old partition, lab's 35-day-old one. Lab's
#    28-day-old partition holds quarantined messages (someone must look at them): they move to
#    the held area, and the partition drops too (demo-held.sh shows the held area in full).
# 2. adt is shortened to 3w while ADT keeps flowing. That deletes messages, so the engine waits
#    for `ductus retention confirm adt`; then it deletes adt's finished messages past 21 days
#    (never quarantined ones) and moves the rest into the 3w tier, in the background.
# 3. lab is lengthened to 7w: no confirmation, it starts at once and keeps everything; its
#    quarantined messages are within 7 weeks again, so they move from the held area to the 7w tier.
# 4. Storage analytics (1.3.5): the live ADT is counted as it's stored, by type; `ductus storage`
#    shows today's and the averages (with a day 3 days ago written as if counted then), and
#    `ductus retention` ends with what goes in the next 7 days.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
HISTORY=2000   # adt messages per day of history
LIVE=2000      # adt messages sent while the change runs
SINCE=$(date -u +%FT%TZ)
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB DUCTUS_API_URL=http://127.0.0.1:7791 PGTZ=UTC  # dates as the engine sees them
q() { psql -tA "$DB" -c "$1"; }
q "TRUNCATE messages, deliveries, dedupe_keys" >/dev/null
q "DELETE FROM retention WHERE interface IN ('adt', 'lab')" >/dev/null
q "DELETE FROM message_days WHERE interface IN ('adt', 'lab')" >/dev/null

mkdir -p "$P/interfaces/"{adt,lab}
printf 'retention: 3w\napi: { listen: 127.0.0.1:7791 }\n' >"$P/ductus.yaml"
cat >"$P/interfaces/adt/interface.yaml" <<'EOF'
name: adt
source: { mllp: { port: 6693 } }
ordering: { key: PID-3.1 }
destinations: { files: { file: { dir: out } } }
retention: 7w
EOF
cat >"$P/interfaces/lab/interface.yaml" <<'EOF'
name: lab
source: { mllp: { port: 6694 } }
destinations: { files: { file: { dir: out } } }
EOF

cd "$P"
ENGINE=""
trap 'kill -INT $ENGINE 2>/dev/null || true; forget_tokens "demo-$$" || true' EXIT
start_engine() {
  "$BIN" run >>"$P/run.log" 2>&1 &
  ENGINE=$!
  until [ "$(grep -c "started interfaces=" "$P/run.log")" -ge "$1" ]; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done
}
stop_engine() { kill -INT $ENGINE; wait $ENGINE 2>/dev/null || true; }
# wait_for <seconds> '<condition>': re-evaluated each time; on timeout, the engine log and FAIL.
wait_for() {
  local until=$(( $(date +%s) + $1 ))
  until eval "$2"; do
    if [ "$(date +%s)" -ge $until ] || ! kill -0 $ENGINE 2>/dev/null; then
      echo "FAIL: timed out waiting for: $2"; tail -30 "$P/run.log"; exit 1
    fi
    sleep 0.2
  done
}
tier_counts() {
  q "SELECT string_agg(tier || 'd: ' || n, ', ' ORDER BY tier) FROM (
       SELECT tier, count(*) n FROM messages WHERE interface = '$1' GROUP BY tier) t"
}
exists() { [ "$(q "SELECT to_regclass('$1') IS NOT NULL")" = t ]; }
leaf() { q "SELECT format('messages_t%s_%s', $1, to_char(date_trunc(ductus_tier_unit($1), current_date - $2), 'YYYYMMDD'))"; }
# History: `n` messages received `days` ago into `tier`, with status `status`, and their deliveries.
history() {
  local interface=$1 tier=$2 days=$3 n=$4 status=$5
  q "SELECT ductus_create_tier_partition('messages', $tier, current_date - $days)" >/dev/null
  q "SELECT ductus_ensure_delivery_partitions($tier)" >/dev/null
  q "WITH m AS (
       INSERT INTO messages (received_at, interface, partition_key, payload, status, tier)
       SELECT current_date - $days + interval '10 hours' + g * interval '1 second', '$interface', 0,
              convert_to('MSH|history|' || g, 'UTF8'), $status, $tier
       FROM generate_series(1, $n) g RETURNING id, received_at)
     INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, status, tier)
     SELECT id, received_at, (SELECT id FROM destinations WHERE interface = '$interface' AND name = 'files'), 0, $status, $tier FROM m" >/dev/null
}

echo "== first start registers the interfaces; then history is written straight to the tables"
start_engine 1
stop_engine
for days in 120 35 14 3; do history adt 49 $days $HISTORY 1; done
history adt 49 35 5 3     # quarantined, 35 days old
history lab 21 35 1000 1
history lab 21 28 3 3     # quarantined, 28 days old
echo "   adt: $(tier_counts adt)   lab: $(tier_counts lab)"
adt120=$(leaf 49 120) lab35=$(leaf 21 35) lab28=$(leaf 21 28)
# A token of this name left by an earlier run (process ids repeat after a reboot) would refuse the new one.
"$BIN" token revoke "demo-$$" >/dev/null 2>&1 || true
TOKEN=$("$BIN" token create "demo-$$" --role operator 2>/dev/null)
export DUCTUS_API_TOKEN=$TOKEN

echo "== adt shortened to 3w; the engine starts while ADT keeps coming"
sed -i 's/retention: 7w/retention: 3w/' interfaces/adt/interface.yaml
start_engine 2
"$BIN" gen --to 127.0.0.1:6693 --count $LIVE --patients 100 --connections 4 >"$P/gen.log" &
GEN=$!
sleep 6 # the first drop of expired partitions runs 5 s after startup
wait_for 30 '! exists "$lab28"'
# Logged beside the start: on a busy machine after the drop above. Waited for, since a grep that
# finds nothing ends this script silently (`set -e` with `pipefail`).
wait_for 30 'grep -q "shorter retention not applied" run.log'
grep -o 'shorter retention not applied.*' run.log | sed 's/^/   log: /'
echo "   \$ ductus retention"
"$BIN" retention | sed 's/^/     /'
deleted_before=$(q "SELECT count(*) FROM messages WHERE interface = 'adt' AND received_at < current_date - 21 AND status = 1")
exists "$adt120" && dropped_adt120=no || dropped_adt120=yes
exists "$lab35" && dropped_lab35=no || dropped_lab35=yes
lab_held=$(q "SELECT count(*) FROM messages WHERE interface = 'lab' AND tier = 0 AND status = 3")
echo "   expired partitions dropped: $adt120 $dropped_adt120, $lab35 $dropped_lab35, $lab28 yes (its $lab_held quarantined messages are in the held area)"

echo "== \$ ductus retention confirm adt"
start=$(date +%s%N)
"$BIN" retention confirm adt | sed 's/^/   /'
wait_for 120 '"$BIN" retention | grep -E "^adt +3w *$" >/dev/null'
elapsed=$(( ($(date +%s%N) - start) / 1000000 ))
wait $GEN
tail -1 "$P/gen.log" | sed 's/^/   gen: /'
wait_for 60 '[ "$(q "SELECT count(*) FROM messages WHERE interface = '"'adt'"' AND tier = 21 AND status = 1 AND received_at >= current_date")" = $LIVE ]'
wait_for 30 'grep -q "retention change done" run.log'
grep -o 'retention change done.*' run.log | sed 's/^/   log: /'
echo "   adt after ${elapsed} ms: $(tier_counts adt)"

echo "== storage: what adt stored today, by type (counted as stored, saved every 5 s)"
counted() { q "SELECT coalesce(sum(messages), 0) FROM message_days WHERE interface = 'adt' AND day = (now() AT TIME ZONE 'UTC')::date"; }
wait_for 30 '[ "$(counted)" = $LIVE ]'
# A day 3 days ago, as if counted then: averages use the whole days since counting began.
q "INSERT INTO message_days VALUES ((now() AT TIME ZONE 'UTC')::date - 3, 'adt', 'ADT^A08', 6000, 912000)" >/dev/null
echo "   \$ ductus storage"
"$BIN" storage | tee "$P/storage.txt" | sed 's/^/     /'
types=$(q "SELECT count(DISTINCT message_type) FROM message_days WHERE interface = 'adt' AND day = (now() AT TIME ZONE 'UTC')::date AND message_type LIKE 'ADT^%'")
"$BIN" storage --json >"$P/storage.json"
"$BIN" retention >"$P/retention.txt"
sed -n '/^in the next 7 days:/,$p' "$P/retention.txt" | sed 's/^/     /'
grep -q "^in the next 7 days:" "$P/retention.txt" && upcoming=yes || upcoming=no

echo "== lab lengthened to 7w (no confirmation needed)"
stop_engine
echo "retention: 7w" >>interfaces/lab/interface.yaml
start_engine 3
wait_for 60 '"$BIN" retention | grep -E "^lab +7w *$" >/dev/null'
echo "   lab: $(tier_counts lab)"
"$BIN" retention | sed 's/^/   /'
echo "== the audit log's record of it (1.3.9)"
echo "   \$ ductus audit export --action retention --interface adt --since <the demo's start>"
wait_for 30 '"$BIN" audit export --action retention --interface adt --since "$SINCE" 2>/dev/null | grep "a shorter retention" >/dev/null'
"$BIN" audit export --action retention --interface adt --since "$SINCE" 2>/dev/null >"$P/audit.txt"
cut -c1-330 "$P/audit.txt" | sed 's/^/     /'
stop_engine
"$BIN" token revoke "demo-$$" >/dev/null

fail=""
grep "\"subject\":\"$adt120\"" "$P/audit.txt" | grep -q '"action":"retention.purge".*"adt"' || fail+=" partition-not-audited"
grep -q "\"messages\":$HISTORY[,}]" "$P/audit.txt" || fail+=" deletion-not-audited"
grep -q '"action":"retention.confirm"' "$P/audit.txt" || fail+=" confirm-not-audited"
[ "$dropped_adt120" = yes ] || fail+=" adt-120-days-not-dropped"
[ "$dropped_lab35" = yes ] || fail+=" lab-35-days-not-dropped"
[ "$lab_held" = 3 ] || fail+=" lab-quarantined-not-held($lab_held)"
[ "$deleted_before" = $HISTORY ] || fail+=" deleted-before-confirmation($deleted_before)"
[ "$(tier_counts adt)" = "21d: $((2 * HISTORY + LIVE)), 49d: 5" ] || fail+=" adt-tiers($(tier_counts adt))"
[ "$(q "SELECT count(*) FROM messages WHERE interface = 'adt' AND status = 3")" = 5 ] || fail+=" adt-quarantined"
[ "$(q "SELECT count(*) FROM deliveries d JOIN messages m ON m.id = d.message_id AND m.received_at = d.received_at WHERE m.interface = 'adt' AND d.tier <> m.tier")" = 0 ] || fail+=" deliveries-split"
[ "$(tier_counts lab)" = "49d: 3" ] || fail+=" lab-tiers($(tier_counts lab))"
grep -q "^adt: today $LIVE, " "$P/storage.txt" || fail+=" storage-today"
grep -q "last 7 days 2000/day" "$P/storage.txt" || fail+=" storage-average"
[ "$types" -ge 1 ] || fail+=" storage-by-type"
grep -q '"counted_since"' "$P/storage.json" || fail+=" storage-json"
[ "$upcoming" = yes ] || fail+=" retention-upcoming"
exists "$lab28" && fail+=" lab-28-not-dropped"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; tail -30 "$P/run.log"; exit 1; fi
