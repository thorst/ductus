#!/usr/bin/env bash
# Distance to the database, measured (0.8.5): what a network between the engine and its database,
# and between the database and a synchronous standby, costs `ductus bench`, for
# operate/reference-architectures.md (the Split, Cloud and Two-sites shapes).
#
#   bash scripts/bench-pgdistance.sh                 # both parts
#   PARTS=engine bash scripts/bench-pgdistance.sh    # or PARTS=standby
#
# The network is simulated on this machine's loopback with the kernel's netem (`tc`, so it needs
# sudo), filtered to this script's own traffic only: the throwaway primary's port ($PORT, default
# 55460) for the engine's distance, the address 127.0.0.2 (which only the standby's replication
# connection uses) for the standby's. A round trip of R adds R/2 each way. Everything else on the
# machine is untouched, and the filter is removed at the end (also on Ctrl-C).
#
# 1. engine: `ductus bench --json` with the database 0, 1 and 5 ms away (round trip).
# 2. standby: a synchronous standby (synchronous_commit = on) 0, 5 and 20 ms away, the engine
#    beside the primary.
# Each compared with `ductus bench compare` against its part's first run. Results in
# $WORK/results (summary.txt). Not a pass/fail demo: it prints what it measured.
# BENCH_ARGS is added to each `ductus bench` (BENCH_ARGS=--quick for a one-pass try of the script itself:
# its numbers are noise, see the bench nuances).
set -euo pipefail

WORK=${WORK:-$HOME/ductus-pgdistance}
PORT=${PORT:-55460}
SPORT=$((PORT + 1))
PARTS=${PARTS:-engine standby}
ENGINE_RTT=${ENGINE_RTT:-0 1 5}
STANDBY_RTT=${STANDBY_RTT:-0 5 20}
DUCTUS=${DUCTUS:-${CARGO_TARGET_DIR:-$HOME/target}/release/ductus}
PG=${PG_BIN:-$(ls -d /usr/lib/postgresql/*/bin 2>/dev/null | sort -V | tail -n 1)}
[ -x "$PG/initdb" ] || { echo "no Postgres server binaries (apt-get install postgresql, or set PG_BIN)" >&2; exit 2; }
[ -x "$DUCTUS" ] || { echo "no ductus binary at $DUCTUS (cargo build --release -p ductus)" >&2; exit 2; }
sudo -n tc qdisc show dev lo >/dev/null || { echo "needs sudo for tc (netem on loopback)" >&2; exit 2; }
RESULTS=$WORK/results
PRIMARY=$WORK/primary
STANDBY=$WORK/standby

stop_pg() { [ -f "$1/postmaster.pid" ] && "$PG/pg_ctl" -D "$1" -m fast -w -t 60 stop >/dev/null 2>&1 || true; }
unshape() { sudo -n tc qdisc del dev lo root 2>/dev/null || true; }
cleanup() {
  unshape
  stop_pg "$STANDBY"
  stop_pg "$PRIMARY"
}
trap cleanup EXIT
psql_() { "$PG/psql" -X -q -At -h "$WORK" -p "$PORT" -U ductus -d ductus -v ON_ERROR_STOP=1 "$@"; }
say() { echo "$*" | tee -a "$RESULTS/summary.txt" >&2; }

# netem on loopback for the packets `match` selects (u32 selectors: both directions), half the
# round trip each way; band 4 of a prio qdisc only takes what the filters send it.
shape() { # rtt_ms match_out match_back
  unshape
  [ "$1" = 0 ] && return 0
  local half
  half=$(awk -v r="$1" 'BEGIN { print r / 2 }')
  sudo -n tc qdisc add dev lo root handle 1: prio bands 4
  sudo -n tc qdisc add dev lo parent 1:4 handle 40: netem delay "${half}ms" limit 100000
  sudo -n tc filter add dev lo parent 1: protocol ip prio 1 u32 $2 flowid 1:4
  sudo -n tc filter add dev lo parent 1: protocol ip prio 1 u32 $3 flowid 1:4
}

primary() {
  stop_pg "$STANDBY"
  stop_pg "$PRIMARY"
  rm -rf "$PRIMARY" "$STANDBY"
  printf 'ductus\n' >"$WORK/password"
  "$PG/initdb" -D "$PRIMARY" -U ductus --pwfile="$WORK/password" --auth-local=trust --auth-host=trust \
    -E UTF8 --no-instructions >"$WORK/initdb.log" 2>&1 || { cat "$WORK/initdb.log" >&2; exit 1; }
  cat >"$PRIMARY/pg_hba.conf" <<EOF
local all         all                trust
host  all         all  127.0.0.0/8   trust
host  replication all  127.0.0.0/8   trust
EOF
  cat >>"$PRIMARY/postgresql.conf" <<EOF
listen_addresses = '127.0.0.1,127.0.0.2'
port = $PORT
unix_socket_directories = '$WORK'
EOF
  "$PG/pg_ctl" -D "$PRIMARY" -l "$WORK/primary.log" -w -t 60 start >/dev/null
  "$PG/psql" -X -q -h "$WORK" -p "$PORT" -U ductus -d postgres -c "CREATE DATABASE ductus OWNER ductus" >/dev/null
}

standby() { # streaming from the primary over 127.0.0.2, synchronous
  "$PG/pg_basebackup" -h 127.0.0.2 -p "$PORT" -U ductus -D "$STANDBY" -R -X stream >/dev/null
  printf "port = %s\nlisten_addresses = '127.0.0.1'\n" "$SPORT" >>"$STANDBY/postgresql.conf"
  "$PG/pg_ctl" -D "$STANDBY" -l "$WORK/standby.log" -w -t 60 start >/dev/null
  until [ "$(psql_ -c "SELECT count(*) FROM pg_stat_replication WHERE state = 'streaming'")" = 1 ]; do sleep 0.2; done
  psql_ -c "ALTER SYSTEM SET synchronous_standby_names = '*'" -c "SELECT pg_reload_conf()" >/dev/null
  sleep 1
}

bench() { # name
  local url="postgres://ductus@127.0.0.1:$PORT/ductus"
  say "-- $1"
  DUCTUS_DATABASE_URL=$url "$DUCTUS" bench --json ${BENCH_ARGS:-} >"$RESULTS/$1.json" 2>"$RESULTS/$1.log"
  say "   the bench's $(grep -o '"round_trip_ms": [0-9.]*' "$RESULTS/$1.json" | sed -n 1p); standby: $(
    psql_ -c "SELECT coalesce(string_agg(sync_state, ','), 'none') FROM pg_stat_replication")"
}

mkdir -p "$WORK" "$RESULTS"
: >"$RESULTS/summary.txt"
say "Distance to the database measured with ductus, $(date -u +%Y-%m-%dT%H:%MZ); $(nproc) cores, $("$PG/postgres" --version); simulated with netem on loopback"

if [[ " $PARTS " == *" engine "* ]]; then
  say "== 1. the engine's distance to its database"
  primary
  first=
  for rtt in $ENGINE_RTT; do
    shape "$rtt" "match ip dport $PORT 0xffff" "match ip sport $PORT 0xffff"
    bench "engine-${rtt}ms"
    if [ -z "$first" ]; then first=engine-${rtt}ms; else "$DUCTUS" bench compare "$RESULTS/$first.json" "$RESULTS/engine-${rtt}ms.json" >>"$RESULTS/summary.txt"; fi
  done
  unshape
fi

if [[ " $PARTS " == *" standby "* ]]; then
  say "== 2. a synchronous standby's distance (synchronous_commit = on; the engine beside the primary)"
  primary
  standby
  first=
  for rtt in $STANDBY_RTT; do
    shape "$rtt" "match ip dst 127.0.0.2/32" "match ip src 127.0.0.2/32"
    bench "standby-${rtt}ms"
    if [ -z "$first" ]; then first=standby-${rtt}ms; else "$DUCTUS" bench compare "$RESULTS/$first.json" "$RESULTS/standby-${rtt}ms.json" >>"$RESULTS/summary.txt"; fi
  done
  unshape
fi
echo "results in $RESULTS (summary.txt)" >&2
