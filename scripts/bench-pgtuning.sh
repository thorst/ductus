#!/usr/bin/env bash
# Postgres settings, measured (0.8.5): what each setting install/postgres.md's "Tuning" names does
# to `ductus bench`, on this machine, so the page publishes only what moved a number.
#
#   bash scripts/bench-pgtuning.sh [VARIANT...]     # default: every variant below, in order
#
# A throwaway cluster of its own (initdb in $WORK, default ~/ductus-pgtuning: on the machine's
# disk, never /tmp, which is tmpfs in WSL) on port $PORT (default 55432), started per variant with
# that variant's settings (ALTER SYSTEM, then a restart) and benched with the release binary's
# `ductus bench --json` (three passes; about 2 minutes each). Beside each run it samples the bench
# schema's message and delivery tables (updates, HOT updates, dead rows, autovacuum runs) and
# reads Postgres's WAL and checkpoint counters, so a setting's effect on the server shows next to
# its effect on the numbers. Baseline runs first and last: their difference is the machine's own
# drift over the run, the yardstick for every other difference.
#
# Results in $WORK/results: <variant>.json (the bench's), <variant>.stats (the samples),
# summary.txt (each variant against the first baseline with `ductus bench compare`, and the
# counters). Nothing outside $WORK is touched; the cluster is stopped at the end (and on Ctrl-C).
# BENCH_ARGS is added to each `ductus bench` (BENCH_ARGS=--quick for a one-pass try of the script itself:
# its numbers are noise, see the bench nuances).
set -euo pipefail

WORK=${WORK:-$HOME/ductus-pgtuning}
PORT=${PORT:-55432}
DUCTUS=${DUCTUS:-${CARGO_TARGET_DIR:-$HOME/target}/release/ductus}
PG=${PG_BIN:-$(ls -d /usr/lib/postgresql/*/bin 2>/dev/null | sort -V | tail -n 1)}
[ -x "$PG/initdb" ] || { echo "no Postgres server binaries (apt-get install postgresql, or set PG_BIN)" >&2; exit 2; }
[ -x "$DUCTUS" ] || { echo "no ductus binary at $DUCTUS (cargo build --release -p ductus)" >&2; exit 2; }

# name|settings (`;`-separated name=value), measured in this order.
VARIANTS=(
  "baseline|"
  "synchronous-commit-off|synchronous_commit=off"
  "commit-delay|commit_delay=1000;commit_siblings=5"
  "wal-compression|wal_compression=lz4"
  "shared-buffers|shared_buffers=4GB"
  "max-wal-size|max_wal_size=8GB"
  "planner|random_page_cost=1.1;effective_cache_size=10GB"
  "autovacuum-off|autovacuum=off"
  "baseline-again|"
)
if [ $# -gt 0 ]; then
  wanted=("$@")
  chosen=()
  for v in "${VARIANTS[@]}"; do
    for w in "${wanted[@]}"; do [ "${v%%|*}" = "$w" ] && chosen+=("$v"); done
  done
  VARIANTS=("${chosen[@]}")
fi

DATA=$WORK/data
RESULTS=$WORK/results
URL="postgres://ductus:ductus@127.0.0.1:$PORT/ductus"
psql_() { "$PG/psql" -X -q -At -h "$WORK" -p "$PORT" -U ductus -d ductus -v ON_ERROR_STOP=1 "$@"; }
stop_pg() { [ -f "$DATA/postmaster.pid" ] && "$PG/pg_ctl" -D "$DATA" -m fast -w -t 60 stop >/dev/null 2>&1 || true; }
SAMPLER=
cleanup() {
  [ -n "$SAMPLER" ] && kill "$SAMPLER" 2>/dev/null || true
  stop_pg
}
trap cleanup EXIT

mkdir -p "$WORK" "$RESULTS"
stop_pg
rm -rf "$DATA"
printf 'ductus\n' >"$WORK/password"
"$PG/initdb" -D "$DATA" -U ductus --pwfile="$WORK/password" --auth-local=trust --auth-host=scram-sha-256 \
  -E UTF8 --no-instructions >"$WORK/initdb.log" 2>&1 || { cat "$WORK/initdb.log" >&2; exit 1; }
cat >>"$DATA/postgresql.conf" <<EOF
listen_addresses = '127.0.0.1'
port = $PORT
unix_socket_directories = '$WORK'
EOF
"$PG/pg_ctl" -D "$DATA" -l "$WORK/postgres.log" -w -t 60 start >/dev/null
"$PG/psql" -X -q -h "$WORK" -p "$PORT" -U ductus -d postgres -c "CREATE DATABASE ductus OWNER ductus" >/dev/null

# The bench schema's tables, summed by kind (messages*, deliveries*), once a second while a bench
# runs: the last sample before the schema is dropped is the run's.
sample() {
  local out=$1
  while true; do
    psql_ -F ' ' -c "
      SELECT now()::time(0), CASE WHEN relname LIKE 'deliveries%' THEN 'deliveries' ELSE 'messages' END,
             sum(n_tup_ins), sum(n_tup_upd), sum(n_tup_hot_upd), sum(n_dead_tup), sum(autovacuum_count)
        FROM pg_stat_user_tables
       WHERE schemaname LIKE 'ductus_bench_%' AND (relname LIKE 'messages%' OR relname LIKE 'deliveries%')
       GROUP BY 2 ORDER BY 2" >>"$out" 2>/dev/null || true
    sleep 1
  done
}

{
  echo "Postgres settings measured with ductus bench, $(date -u +%Y-%m-%dT%H:%MZ)"
  echo "machine: $(nproc) cores, $(free -g | awk '/Mem:/{print $2}') GB, $("$PG/postgres" --version)"
  echo "data: $DATA ($(df -h "$DATA" | awk 'NR==2{print $1}'))"
  echo
} >"$RESULTS/summary.txt"

DEFAULTS="Postgres's defaults" # (an apostrophe inside "${x:-...}" breaks bash's parsing)
first=
for v in "${VARIANTS[@]}"; do
  name=${v%%|*}
  settings=${v#*|}
  echo "== $name: ${settings:-$DEFAULTS}" >&2
  psql_ -c "ALTER SYSTEM RESET ALL" >/dev/null
  IFS=';' read -ra pairs <<<"$settings"
  for p in "${pairs[@]}"; do
    [ -n "$p" ] && psql_ -c "ALTER SYSTEM SET ${p%%=*} = '${p#*=}'" >/dev/null
  done
  "$PG/pg_ctl" -D "$DATA" -l "$WORK/postgres.log" -m fast -w -t 60 restart >/dev/null
  shown=$(psql_ -c "SELECT string_agg(name || '=' || setting || coalesce(unit, ''), ' ' ORDER BY name) FROM pg_settings
                     WHERE name IN ('synchronous_commit','commit_delay','commit_siblings','wal_compression','shared_buffers',
                                    'max_wal_size','random_page_cost','effective_cache_size','autovacuum')")
  psql_ -c "SELECT pg_stat_reset_shared('wal'), pg_stat_reset_shared('checkpointer')" >/dev/null
  : >"$RESULTS/$name.stats"
  sample "$RESULTS/$name.stats" &
  SAMPLER=$!
  DUCTUS_DATABASE_URL=$URL "$DUCTUS" bench --json ${BENCH_ARGS:-} >"$RESULTS/$name.json" 2>"$RESULTS/$name.log"
  kill "$SAMPLER" 2>/dev/null || true
  wait "$SAMPLER" 2>/dev/null || true
  SAMPLER=
  wal=$(psql_ -F ' ' -c "SELECT wal_records, wal_fpi, pg_size_pretty(wal_bytes) FROM pg_stat_wal")
  ckpt=$(psql_ -F ' ' -c "SELECT num_timed, num_requested FROM pg_stat_checkpointer")
  last=$(grep -E ' (messages|deliveries) ' "$RESULTS/$name.stats" | tail -n 2 | cut -d' ' -f2- | tr '\n' ';' || true)
  maxdead=$(awk '{d[$2] = ($6 > d[$2] ? $6 : d[$2])} END {for (k in d) printf "%s %d; ", k, d[k]}' "$RESULTS/$name.stats")
  {
    echo "== $name: ${settings:-$DEFAULTS}"
    echo "settings: $shown"
    echo "wal: records fpi bytes = $wal; checkpoints timed requested = $ckpt"
    echo "tables (kind inserted updated hot_updated dead autovacuums), last sample: $last"
    echo "most dead rows seen: $maxdead"
    if [ -z "$first" ]; then
      first=$name
    else
      "$DUCTUS" bench compare "$RESULTS/$first.json" "$RESULTS/$name.json"
    fi
    echo
  } >>"$RESULTS/summary.txt"
  echo "   done: $(tail -n 1 "$RESULTS/$name.log")" >&2
done
echo "results in $RESULTS (summary.txt)" >&2
