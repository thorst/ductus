#!/usr/bin/env bash
# A standby database, measured (0.8.5): what streaming replication costs each strict ACK, and what
# a failover to the standby does to senders, for operate/reference-architectures.md.
#
#   bash scripts/bench-pgreplication.sh            # both parts
#   PARTS=cost bash scripts/bench-pgreplication.sh  # or PARTS=failover
#
# Two throwaway clusters on this machine (initdb in $WORK, default ~/ductus-pgreplication: on the
# disk, never /tmp): a primary on $PORT (default 55440) and a standby streaming from it
# (pg_basebackup -R) on PORT+1. Both on one disk and one host, so a standby elsewhere adds its
# network's round trip to every synchronous commit on top of what's measured here.
#
# 1. cost: `ductus bench --json` against the primary with the standby asynchronous, then
#    synchronous (synchronous_standby_names='*') at synchronous_commit = remote_write, on
#    (the standby's disk flush) and remote_apply; each compared with `ductus bench compare`.
# 2. failover: an engine (one strict MLLP interface, a file destination) on the primary through a
#    TCP proxy that stands in for the virtual IP or DNS name a real failover moves; `ductus gen`
#    sends at RATE a second (default 100) on one connection; the primary is killed (immediate
#    stop), the standby promoted, the proxy pointed at it. Measured: how long from the standby
#    answering as primary to the engine's first message stored there, the sender's longest wait,
#    and acknowledged messages missing on the new primary, asynchronous and then synchronous.
#
# Results in $WORK/results (summary.txt). Not a pass/fail demo: it prints what it measured.
# BENCH_ARGS is added to each `ductus bench` (BENCH_ARGS=--quick for a one-pass try of the script itself:
# its numbers are noise, see the bench nuances).
set -euo pipefail

WORK=${WORK:-$HOME/ductus-pgreplication}
PORT=${PORT:-55440}
SPORT=$((PORT + 1))
PROXY=$((PORT + 2))
MLLP=$((PORT + 3))
RATE=${RATE:-100}
PARTS=${PARTS:-cost failover}
DUCTUS=${DUCTUS:-${CARGO_TARGET_DIR:-$HOME/target}/release/ductus}
PG=${PG_BIN:-$(ls -d /usr/lib/postgresql/*/bin 2>/dev/null | sort -V | tail -n 1)}
[ -x "$PG/initdb" ] || { echo "no Postgres server binaries (apt-get install postgresql, or set PG_BIN)" >&2; exit 2; }
[ -x "$DUCTUS" ] || { echo "no ductus binary at $DUCTUS (cargo build --release -p ductus)" >&2; exit 2; }
RESULTS=$WORK/results
PRIMARY=$WORK/primary
STANDBY=$WORK/standby
ENGINE=
GEN=
PROXYPID=

stop_pg() { [ -f "$1/postmaster.pid" ] && "$PG/pg_ctl" -D "$1" -m "${2:-fast}" -w -t 60 stop >/dev/null 2>&1 || true; }
cleanup() {
  [ -n "$GEN" ] && kill "$GEN" 2>/dev/null || true
  [ -n "$ENGINE" ] && kill -INT "$ENGINE" 2>/dev/null && wait "$ENGINE" 2>/dev/null || true
  [ -n "$PROXYPID" ] && kill "$PROXYPID" 2>/dev/null || true
  stop_pg "$STANDBY"
  stop_pg "$PRIMARY"
}
trap cleanup EXIT
psql_on() { local port=$1; shift; "$PG/psql" -X -q -At -h "$WORK" -p "$port" -U ductus -d ductus -v ON_ERROR_STOP=1 "$@"; }
say() { echo "$*" | tee -a "$RESULTS/summary.txt" >&2; }

# A primary and a standby streaming from it, both new.
clusters() {
  stop_pg "$STANDBY"
  stop_pg "$PRIMARY"
  rm -rf "$PRIMARY" "$STANDBY"
  printf 'ductus\n' >"$WORK/password"
  "$PG/initdb" -D "$PRIMARY" -U ductus --pwfile="$WORK/password" --auth-local=trust --auth-host=trust \
    -E UTF8 --no-instructions >"$WORK/initdb.log" 2>&1 || { cat "$WORK/initdb.log" >&2; exit 1; }
  cat >"$PRIMARY/pg_hba.conf" <<EOF
local all         all                trust
host  all         all  127.0.0.1/32  trust
host  replication all  127.0.0.1/32  trust
EOF
  cat >>"$PRIMARY/postgresql.conf" <<EOF
listen_addresses = '127.0.0.1'
port = $PORT
unix_socket_directories = '$WORK'
EOF
  "$PG/pg_ctl" -D "$PRIMARY" -l "$WORK/primary.log" -w -t 60 start >/dev/null
  "$PG/psql" -X -q -h "$WORK" -p "$PORT" -U ductus -d postgres -c "CREATE DATABASE ductus OWNER ductus" >/dev/null
  "$PG/pg_basebackup" -h 127.0.0.1 -p "$PORT" -U ductus -D "$STANDBY" -R -X stream >/dev/null
  # -R wrote primary_conninfo (in postgresql.auto.conf) and standby.signal; only the port differs.
  printf "port = %s\n" "$SPORT" >>"$STANDBY/postgresql.conf"
  "$PG/pg_ctl" -D "$STANDBY" -l "$WORK/standby.log" -w -t 60 start >/dev/null
  until [ "$(psql_on "$PORT" -c "SELECT count(*) FROM pg_stat_replication WHERE state = 'streaming'")" = 1 ]; do sleep 0.2; done
}

# synchronous_standby_names and synchronous_commit on the primary (a reload applies both).
replication() { # standby_names commit
  psql_on "$PORT" -c "ALTER SYSTEM SET synchronous_standby_names = '$1'" -c "ALTER SYSTEM SET synchronous_commit = '$2'" \
    -c "SELECT pg_reload_conf()" >/dev/null
  sleep 1
  say "   primary: synchronous_standby_names='$1' synchronous_commit=$2; standby: $(psql_on "$PORT" -c "SELECT sync_state FROM pg_stat_replication")"
}

mkdir -p "$WORK" "$RESULTS"
: >"$RESULTS/summary.txt"
say "A standby database measured with ductus, $(date -u +%Y-%m-%dT%H:%MZ); $(nproc) cores, $("$PG/postgres" --version); both clusters on $(df -h "$WORK" | awk 'NR==2{print $1}')"

if [[ " $PARTS " == *" cost "* ]]; then
  say "== 1. what replication costs ductus bench"
  clusters
  first=
  for mode in "async||on" "remote-write|*|remote_write" "sync-on|*|on" "remote-apply|*|remote_apply" "async-again||on"; do
    name=${mode%%|*}
    rest=${mode#*|}
    say "-- $name"
    replication "${rest%%|*}" "${rest#*|}"
    DUCTUS_DATABASE_URL="postgres://ductus@127.0.0.1:$PORT/ductus" "$DUCTUS" bench --json ${BENCH_ARGS:-} \
      >"$RESULTS/$name.json" 2>"$RESULTS/$name.log"
    if [ -z "$first" ]; then first=$name; else "$DUCTUS" bench compare "$RESULTS/$first.json" "$RESULTS/$name.json" >>"$RESULTS/summary.txt"; fi
  done
fi

if [[ " $PARTS " == *" failover "* ]]; then
  say "== 2. a failover to the standby, with a sender at $RATE/s on one connection"
  # The stand-in for a virtual IP: forwards each new connection to the port in $WORK/target.
  cat >"$WORK/proxy.py" <<'EOF'
import asyncio, sys
listen, target_file = int(sys.argv[1]), sys.argv[2]
async def pipe(r, w):
    try:
        while data := await r.read(65536):
            w.write(data)
            await w.drain()
    except Exception:
        pass
    finally:
        w.close()
async def serve(r, w):
    port = int(open(target_file).read())
    try:
        ur, uw = await asyncio.open_connection("127.0.0.1", port)
    except OSError:
        w.close()
        return
    await asyncio.gather(pipe(r, uw), pipe(ur, w))
async def main():
    server = await asyncio.start_server(serve, "127.0.0.1", listen)
    async with server:
        await server.serve_forever()
asyncio.run(main())
EOF
  P=$WORK/project
  rm -rf "$P"
  mkdir -p "$P/interfaces/failover"
  printf 'name: failover\nsource: { mllp: { port: %s } }\nordering: { key: PID-3.1 }\ndestinations: { files: { file: { dir: out } } }\n' \
    "$MLLP" >"$P/interfaces/failover/interface.yaml"
  for mode in "async||on" "sync|*|on"; do
    name=${mode%%|*}
    rest=${mode#*|}
    say "-- $name"
    clusters
    replication "${rest%%|*}" "${rest#*|}"
    echo "$PORT" >"$WORK/target"
    python3 "$WORK/proxy.py" "$PROXY" "$WORK/target" &
    PROXYPID=$!
    sleep 0.5
    # Started directly, not in a subshell: a background subshell ignores SIGINT (dev-guide).
    cd "$P"
    DUCTUS_DATABASE_URL="postgres://ductus@127.0.0.1:$PROXY/ductus" "$DUCTUS" run --api-listen off \
      >"$RESULTS/engine-$name.log" 2>&1 &
    ENGINE=$!
    until grep "started interfaces=" "$RESULTS/engine-$name.log" >/dev/null 2>&1; do
      kill -0 "$ENGINE" || { cat "$RESULTS/engine-$name.log" >&2; exit 1; }
      sleep 0.2
    done
    "$DUCTUS" gen --to "127.0.0.1:$MLLP" --count $((RATE * 30)) --rate "$RATE" --connections 1 --patients 50 \
      >"$RESULTS/gen-$name.log" 2>&1 &
    GEN=$!
    sleep 10
    killed=$(date +%s.%N)
    stop_pg "$PRIMARY" immediate
    "$PG/pg_ctl" -D "$STANDBY" -w -t 60 promote >/dev/null
    echo "$SPORT" >"$WORK/target"
    promoted=$(date +%s.%N)
    before=$(psql_on "$SPORT" -c "SELECT count(*) FROM messages")
    stored=
    for _ in $(seq 1 1200); do
      if [ "$(psql_on "$SPORT" -c "SELECT count(*) FROM messages")" -gt "$before" ]; then stored=$(date +%s.%N); break; fi
      sleep 0.05
    done
    wait "$GEN" || true
    GEN=
    sleep 2
    answered=$(sed -n 's/^sent \([0-9,]*\) .*/\1/p' "$RESULTS/gen-$name.log" | tr -d ,)
    present=$(psql_on "$SPORT" -c "SELECT count(DISTINCT control_id) FROM messages")
    took() { awk -v a="$1" -v b="$2" 'BEGIN { printf "%.2f s", b - a }'; }
    say "   kill to promoted and pointed at: $(took "$killed" "$promoted"); promoted to the first message stored there: $(
      if [ -n "$stored" ]; then took "$promoted" "$stored"; else echo 'none in 60 s'; fi)"
    say "   sender: $(tail -n 1 "$RESULTS/gen-$name.log")"
    say "   acknowledged ${answered:-?}, on the new primary $present (distinct control ids)"
    kill -INT "$ENGINE"
    wait "$ENGINE" || true
    ENGINE=
    kill "$PROXYPID" 2>/dev/null || true
    PROXYPID=
  done
fi
echo "results in $RESULTS (summary.txt)" >&2
