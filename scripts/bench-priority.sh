#!/usr/bin/env bash
# Priority (expedite) measured before it's built (0.8.6.2): on a backlog of BACKLOG pending
# messages for one destination, 1% of them STAT, what the next-message query costs with the
# priority rule and without, what the rule's index costs the inserts, and how many STAT messages
# the rule could actually move forward. The rule (roadmap): the worker takes the highest-priority
# pending message that has no earlier pending message with the same ordering key, so a STAT for
# patient A passes patient B's routine messages, never A's own earlier ones.
#
#   bash scripts/bench-priority.sh                       # BACKLOG=50000, PATIENTS="2000 20000 50000"
#
# A schema of its own in the dev database (scripts/dev/db.sh), made and dropped by this script;
# the engine's tables made in it by one start of the engine (migrations, partitions), then filled
# with SQL. The prototype's column and index exist only in that schema: nothing in the engine
# changes. Times are medians of REPEAT runs of each query (psql's \timing). Not a pass/fail demo.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/dev/db.sh
BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
BACKLOG=${BACKLOG:-50000}
PATIENTS=${PATIENTS:-2000 20000 50000}
REPEAT=${REPEAT:-20}
SCHEMA="bench_priority_$$"
WORK=$(mktemp -d)
ENGINE=
sep="?"
[[ "$DUCTUS_DATABASE_URL" == *"?"* ]] && sep="&"
URL="${DUCTUS_DATABASE_URL}${sep}options=-c%20search_path%3D$SCHEMA"
psql_() { psql "$DUCTUS_DATABASE_URL" -X -q -At -v ON_ERROR_STOP=1 -c "SET search_path = $SCHEMA" "$@"; }
cleanup() {
  [ -n "$ENGINE" ] && kill -INT "$ENGINE" 2>/dev/null && wait "$ENGINE" 2>/dev/null || true
  psql "$DUCTUS_DATABASE_URL" -X -q -c "DROP SCHEMA IF EXISTS $SCHEMA CASCADE" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

# The engine's tables, made by the engine itself.
psql "$DUCTUS_DATABASE_URL" -X -q -c "CREATE SCHEMA $SCHEMA" >/dev/null
mkdir -p "$WORK/interfaces/prio"
port=$(python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])')
printf 'name: prio\nsource: { mllp: { host: 127.0.0.1, port: %s } }\nordering: { key: PID-3.1 }\ndestinations: { out: { file: { dir: out } } }\n' \
  "$port" >"$WORK/interfaces/prio/interface.yaml"
DUCTUS_DATABASE_URL=$URL "$BIN" run --root "$WORK" --api-listen off >"$WORK/run.log" 2>&1 &
ENGINE=$!
until grep "started interfaces=" "$WORK/run.log" >/dev/null 2>&1; do
  kill -0 "$ENGINE" || { cat "$WORK/run.log" >&2; exit 1; }
  sleep 0.2
done
kill -INT "$ENGINE"; wait "$ENGINE" || true; ENGINE=

# Median of REPEAT runs of one statement, in ms.
timed() { # sql
  { echo '\timing on'; for _ in $(seq "$REPEAT"); do echo "$1;"; done; } >"$WORK/q.sql"
  psql_ -f "$WORK/q.sql" | sed -n 's/^Time: \([0-9.]*\) ms.*/\1/p' | sort -n | awk '{a[NR]=$1} END {printf "%.2f", a[int((NR+1)/2)]}'
}
# An array, as the worker binds its lanes (`= ANY((SELECT …))` would be a subquery of rows).
LANES="ARRAY(SELECT generate_series(0, 63))"
# Today's read (QUEUE_READ), for a worker owning all 64 lanes (a shared interface).
NOW="SELECT d.message_id, d.received_at, m.payload, d.attempts, m.origin_id, d.partition_key
     FROM (SELECT message_id, received_at, attempts, partition_key FROM deliveries
           WHERE destination_id = 1 AND status = 0 AND partition_key = ANY($LANES)
           ORDER BY message_id LIMIT 200) d
     CROSS JOIN LATERAL (SELECT payload, origin_id FROM messages m
                         WHERE m.id = d.message_id AND m.received_at = d.received_at LIMIT 1) m
     ORDER BY d.message_id"
# The rule's extra read: the STAT deliveries whose message has no earlier pending message of the
# same key (the interface's, pending anywhere: never passes its own patient, at any destination).
URGENT="SELECT d.message_id FROM deliveries d
        JOIN messages m ON m.id = d.message_id AND m.received_at = d.received_at
        WHERE d.destination_id = 1 AND d.status = 0 AND d.priority > 0 AND d.partition_key = ANY($LANES)
          AND NOT EXISTS (SELECT 1 FROM messages n
                          WHERE n.interface = m.interface AND n.ordering_key = m.ordering_key
                            AND n.status = 0 AND n.id < m.id)
        ORDER BY d.message_id LIMIT 200"

printf "%-9s %-28s %s\n" patients measure value
for patients in $PATIENTS; do
  psql_ -c "DROP INDEX IF EXISTS messages_key_pending" \
    -c "ALTER TABLE deliveries DROP COLUMN IF EXISTS priority" \
    -c "DELETE FROM deliveries" -c "DELETE FROM messages" >/dev/null
  fill="INSERT INTO messages (interface, partition_key, ordering_key, control_id, payload, status, tier)
        SELECT 'prio', k % 64, 'MRN' || k, g::text, convert_to(repeat('x', 500), 'UTF8'), 0, 21
        FROM generate_series(1, $BACKLOG) g, LATERAL (SELECT (random() * ($patients - 1))::int + g * 0 AS k) r"
  # (`+ g * 0` ties the random patient to each row: an uncorrelated LATERAL runs once.)
  # The inserts without the rule's index, then (after emptying) with it: what it costs ingest.
  { echo '\timing on'; echo "$fill;"; } >"$WORK/f.sql"
  without=$(psql_ -f "$WORK/f.sql" | sed -n 's/^Time: \([0-9.]*\) ms.*/\1/p')
  psql_ -c "DELETE FROM messages" -c "CREATE INDEX messages_key_pending ON messages (interface, ordering_key, id) WHERE status = 0" >/dev/null
  with=$(psql_ -f "$WORK/f.sql" | sed -n 's/^Time: \([0-9.]*\) ms.*/\1/p')
  psql_ -c "ALTER TABLE deliveries ADD COLUMN priority smallint NOT NULL DEFAULT 0" \
    -c "INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, tier, priority)
        SELECT id, received_at, 1, partition_key, tier, CASE WHEN random() < 0.01 THEN 1 ELSE 0 END FROM messages" \
    -c "CREATE INDEX deliveries_urgent ON deliveries (destination_id, message_id) WHERE status = 0 AND priority > 0" \
    -c "ANALYZE messages" -c "ANALYZE deliveries" >/dev/null
  stat=$(psql_ -c "SELECT count(*) FROM deliveries WHERE priority > 0")
  # Every STAT the rule could move now, not only the first 200: the query without its LIMIT.
  movable=$(psql_ -c "SELECT count(*) FROM (${URGENT% LIMIT 200}) u")
  printf "%-9s %-28s %s\n" "$patients" "inserts, ms per 1,000" "$(awk -v t="$without" -v n="$BACKLOG" 'BEGIN {printf "%.1f", t / n * 1000}') without the key index, $(awk -v t="$with" -v n="$BACKLOG" 'BEGIN {printf "%.1f", t / n * 1000}') with it"
  printf "%-9s %-28s %s\n" "$patients" "STAT pending" "$stat"
  printf "%-9s %-28s %s\n" "$patients" "STAT the rule can move" "$movable ($(awk -v a="$movable" -v b="$stat" 'BEGIN {printf "%.0f", b ? a * 100 / b : 0}')%; the rest wait behind their own patient)"
  printf "%-9s %-28s %s ms\n" "$patients" "read today (200)" "$(timed "$NOW")"
  printf "%-9s %-28s %s ms\n" "$patients" "read the rule adds" "$(timed "$URGENT")"
done
