#!/usr/bin/env bash
# One line of samples.csv: how big the engine and its database are right now, for `soak report`.
# Run every 5 minutes by soak-sample.timer on the server under test (and by demo-soak.sh). A value
# that can't be read is left empty: a sample taken while the engine is down says so (pid 0).
#
#   SOAK_OUT        the folder samples.csv goes in; once an hour also the engine's whole /metrics
#   SOAK_API        the engine's API (default http://127.0.0.1:7700)
#   SOAK_TOKEN      a viewer token for it
#   SOAK_PID        the engine's process (default: the ductus service's)
#   DUCTUS_DATABASE_URL
set -uo pipefail

api=${SOAK_API:-http://127.0.0.1:7700}
out=${SOAK_OUT:?the folder for samples.csv}
pid=${SOAK_PID:-$(systemctl show ductus -p MainPID --value)}
now=$(date +%s)
mkdir -p "$out/metrics"

rss="" threads="" fds="" cpu=""
if [ -r "/proc/$pid/status" ]; then
  rss=$(awk '/^VmRSS/ {print $2}' "/proc/$pid/status")
  threads=$(awk '/^Threads/ {print $2}' "/proc/$pid/status")
  fds=$(find "/proc/$pid/fd" -mindepth 1 2>/dev/null | wc -l)
  cpu=$(awk '{print $14 + $15}' "/proc/$pid/stat")
else
  pid=0
fi

# The token comes on standard input, so it isn't in the process list.
metrics=$(curl -sf --max-time 30 -K - "$api/api/v1/metrics" <<<"header = \"Authorization: Bearer ${SOAK_TOKEN:-}\"")
total() { # total FAMILY: the sum over its series
  awk -v name="$1" 'index($0, name "{") == 1 || $1 == name {s += $NF; n++} END {if (n) printf "%.0f", s}' <<<"$metrics"
}
# Everything, for the questions nobody thought of.
hourly=$out/metrics/$(date -u +%Y%m%d-%H).txt.gz
if [ -n "$metrics" ] && [ ! -e "$hourly" ]; then gzip -c <<<"$metrics" >"$hourly"; fi

# Partitioned tables count all their partitions; TOAST goes with the table.
read -r -d '' sql <<'SQL'
WITH parts AS (
  SELECT split_part(c.relname, '_', 1) AS family, c.oid FROM pg_class c
  WHERE c.relkind = 'r' AND c.relnamespace = 'public'::regnamespace
), sizes AS (
  SELECT family, count(*) AS n, sum(pg_table_size(oid)) AS data, sum(pg_indexes_size(oid)) AS indexes
  FROM parts GROUP BY family
)
SELECT concat_ws(',',
  pg_database_size(current_database()),
  (SELECT data FROM sizes WHERE family = 'messages'), (SELECT indexes FROM sizes WHERE family = 'messages'),
  (SELECT data FROM sizes WHERE family = 'deliveries'), (SELECT indexes FROM sizes WHERE family = 'deliveries'),
  (SELECT data + indexes FROM sizes WHERE family = 'dedupe'),
  (SELECT sum(n) FROM sizes WHERE family IN ('messages', 'deliveries')),
  (SELECT count(*) FROM pg_stat_activity WHERE datname = current_database()),
  pg_wal_lsn_diff(pg_current_wal_lsn(), '0/0')::bigint,
  coalesce((SELECT data + indexes FROM sizes WHERE family = 'archive'), 0))
SQL
database=$(psql -XAtq "$DUCTUS_DATABASE_URL" -c "$sql" 2>/dev/null)
free=$(df -Pk "$out" | awk 'NR == 2 {print $4}')

file=$out/samples.csv
[ -s "$file" ] || echo "time,pid,rss_kb,threads,fds,cpu_ticks,heap_old_live,heap_used,queue_pending,queue_quarantined,db_bytes,messages_bytes,messages_index_bytes,deliveries_bytes,deliveries_index_bytes,dedupe_bytes,partitions,db_connections,wal_written_bytes,archive_bytes,disk_free_kb" >"$file"
echo "$now,$pid,$rss,$threads,$fds,$cpu,$(total ductus_heap_old_live_bytes),$(total ductus_heap_used_bytes),$(total ductus_queue_pending),$(total ductus_queue_quarantined),${database:-,,,,,,,,,},$free" >>"$file"
