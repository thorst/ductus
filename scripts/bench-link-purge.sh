#!/usr/bin/env bash
# What a receiving Ductus link's `link_received` costs, measured (0.8.10.4): its size per message
# kept, and its hourly purge (`Store::purge_link_received`: 10,000 rows a statement, the rows older
# than the longest retention of the link's receiving interfaces). For docs/nuances/link.md.
#
#   bash scripts/bench-link-purge.sh                  # 50 msg/s kept for 3 days
#   RATE=200 DAYS=1 bash scripts/bench-link-purge.sh
#
# On the dev database (scripts/dev/db.sh), in a copy of the table made for the run
# (`LIKE link_received INCLUDING ALL`: its columns, primary key and indexes; the real table is
# untouched) and dropped at the end. RATE messages a second for DAYS days are inserted as a link
# brings them (ids and times rising, 64 lanes), the table and its indexes measured, then the
# oldest hour purged the way the engine does it, each statement timed, then a VACUUM (what
# autovacuum does after it) timed. Not a pass/fail demo: it prints what it measured.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/dev/db.sh
DB=$DUCTUS_DATABASE_URL
RATE=${RATE:-50}
DAYS=${DAYS:-3}
T=link_received_bench_$$
q() { psql -X -q -tA -v ON_ERROR_STOP=1 "$DB" -c "$1"; }
trap 'q "DROP TABLE IF EXISTS $T" || true' EXIT
rows=$((RATE * 86400 * DAYS))
echo "link_received at $RATE msg/s kept $DAYS days: $rows rows ($(psql -X -tA "$DB" -c 'SHOW server_version'))"
q "CREATE TABLE $T (LIKE link_received INCLUDING ALL)"
start=$(date +%s.%N)
# Inserted a day at a time, as one transaction each (a whole run's in one would need WAL for it all).
for d in $(seq 0 $((DAYS - 1))); do
  q "INSERT INTO $T (stream, lane, id, resend, message_id, received_at, sent_received_at)
     SELECT 1, i % 64, i, 0, i, t, t - interval '30 ms'
     FROM (SELECT i, timestamptz '2026-11-01' + i * interval '1 second' / $RATE AS t
           FROM generate_series($((d * RATE * 86400)), $(((d + 1) * RATE * 86400 - 1))) i) x"
done
q "ANALYZE $T"
echo "   inserted in $(awk -v s="$start" -v e="$(date +%s.%N)" 'BEGIN { printf "%.0f", e - s }') s"
q "SELECT '   table ' || pg_size_pretty(pg_table_size('$T')) || ', indexes ' || pg_size_pretty(pg_indexes_size('$T'))
     || ': ' || round(pg_total_relation_size('$T')::numeric / $rows) || ' bytes a message kept ('
     || round(pg_table_size('$T')::numeric / $rows) || ' table, ' || round(pg_indexes_size('$T')::numeric / $rows) || ' indexes)'"
q "SELECT '   at $RATE msg/s for 21 days (the 3w tier): ' || pg_size_pretty(pg_total_relation_size('$T') * 21 / $DAYS)"

# The purge: the oldest hour, as the engine does it (the same statement, 10,000 at a time).
before=$(q "SELECT timestamptz '2026-11-01' + interval '1 hour'")
times=()
n=0
while :; do
  s=$(date +%s%N)
  got=$(psql -X -tA "$DB" -c "DELETE FROM $T WHERE ctid = ANY(ARRAY(SELECT ctid FROM $T WHERE received_at < '$before' LIMIT 10000))" | awk '{print $2}')
  e=$(date +%s%N)
  [ "$got" = 0 ] && break
  times+=($(((e - s) / 1000000)))
  n=$((n + got))
done
sorted=$(printf '%s\n' "${times[@]}" | sort -n)
total=$(printf '%s\n' "${times[@]}" | awk '{t += $1} END {print t}')
echo "   the hourly purge: $n rows in ${#times[@]} statements, $total ms in all; a statement $(echo "$sorted" | sed -n "$(((${#times[@]} + 1) / 2))p") ms (median), $(echo "$sorted" | tail -n 1) ms (longest)"
s=$(date +%s%N)
q "VACUUM $T"
echo "   then VACUUM: $((($(date +%s%N) - s) / 1000000)) ms"
