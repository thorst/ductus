#!/usr/bin/env bash
# The soak test's own tooling, in two minutes (scripts/soak/README.md has the real run): a project
# with every kind of feed, its load with bursts, a receiver that goes down, code that throws, a
# `kill -9` in a burst, and the senders and receiver killed and started again, two feeds archived. The
# report must find every message, in the archive too, and must notice when one is missing.
#   BIN=... SOAK=... FEEDS=60 SECONDS_=75 bash scripts/demo-soak.sh
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"
cd "$(dirname "$0")/.."

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
SOAK=${SOAK:-}
if [ -z "$SOAK" ]; then
  cargo build --release -q -p ductus-mllp --example soak
  SOAK=${CARGO_TARGET_DIR:-target}/release/examples/soak
fi
SOAK=$(realpath "$SOAK")
FEEDS=${FEEDS:-60}
SECONDS_=${SECONDS_:-75}
ADMIN=$DUCTUS_DATABASE_URL
DB=demo_soak_$$
W=$(mktemp -d)
API=7797
ENGINE="" RUN="" SAMPLER=""
cleanup() {
  kill -9 $RUN $ENGINE $SAMPLER 2>/dev/null || true
  wait 2>/dev/null || true
  psql -q "$ADMIN" -c "DROP DATABASE IF EXISTS $DB WITH (FORCE)" >/dev/null 2>&1 || true
}
trap cleanup EXIT

# A database of its own: the tables' sizes are the run's, and nothing of it is left behind.
psql -q "$ADMIN" -c "CREATE DATABASE $DB"
export DUCTUS_DATABASE_URL="postgres://${PGUSER_}:${PGPASS_}@${PGHOST_}:${PGPORT_}/$DB"
export DUCTUS_ENV=soak DUCTUS_API_LISTEN=127.0.0.1:$API

echo "== the project: $FEEDS feeds"
load=(--feeds "$FEEDS" --rate 60 --burst-rate 200 --cycle 30s --burst 8s --down-every 40s --down-at 10s --down-for 10s)
"$SOAK" project --out "$W/project" --receiver 127.0.0.1 --clinic "$DUCTUS_DATABASE_URL" --exchange "$W/exchange" --archive "${load[@]}"
psql -q "$DUCTUS_DATABASE_URL" -f "$W/project/clinic.sql"
"$BIN" validate --root "$W/project" --env soak >"$W/validate.log" 2>&1 || { cat "$W/validate.log"; echo "FAIL: the project isn't valid"; exit 1; }

start() { # start <log>
  DUCTUS_TEST_ARCHIVE_AFTER=2 "$BIN" run --root "$W/project" >"$1" 2>&1 &
  ENGINE=$!
  for _ in $(seq 1 300); do
    grep "started interfaces=" "$1" >/dev/null && return 0
    kill -0 $ENGINE 2>/dev/null || break
    sleep 0.1
  done
  cat "$1"; echo "FAIL: the engine didn't start"; exit 1
}
start "$W/engine-1.log"
SOAK_TOKEN=$("$BIN" token create demo-soak --role viewer 2>/dev/null)
export SOAK_TOKEN SOAK_API=http://127.0.0.1:$API SOAK_OUT=$W
sampler() { while :; do SOAK_PID=$1 bash scripts/soak/server/sample.sh || true; sleep 3; done; }
sampler $ENGINE & SAMPLER=$!

run() { "$SOAK" run --dir "$W" --engine 127.0.0.1 --for "${SECONDS_}s" --drain 60s "${load[@]}" >>"$W/run.log" 2>&1 & RUN=$!; }
echo "== the load, for $SECONDS_ s"
run
sleep 26
echo "== kill -9 on the engine, in a burst"
echo "$(date +%s),kill -9 on the engine" >>"$W/events.csv"
kill -9 $ENGINE $SAMPLER
sleep 1
start "$W/engine-2.log"
sampler $ENGINE & SAMPLER=$!
sleep 12
echo "== kill -9 on the senders and the receiver"
echo "$(date +%s),the senders and the receiver killed" >>"$W/events.csv"
kill -9 $RUN
sleep 2
run
for _ in $(seq 1 $((SECONDS_ + 90))); do kill -0 $RUN 2>/dev/null || break; sleep 1; done
if kill -0 $RUN 2>/dev/null; then tail -5 "$W/run.log"; echo "FAIL: the run didn't end"; exit 1; fi
wait $RUN || { tail -5 "$W/run.log"; echo "FAIL: the run failed"; exit 1; }
tail -1 "$W/run.log"
kill -9 $SAMPLER 2>/dev/null || true

echo "== the archive, once it has everything finished"
fail=""
left="SELECT count(*) FROM messages m WHERE interface IN (SELECT interface FROM archive_progress WHERE enabled)
        AND NOT EXISTS (SELECT 1 FROM archive_index i WHERE i.interface = m.interface AND i.message_id = m.id)"
# The archive looks again every minute once it's caught up.
for _ in $(seq 150); do [ "$(psql -XAtq "$DUCTUS_DATABASE_URL" -c "$left")" = 0 ] && break; sleep 1; done
bash scripts/soak/server/archived.sh >"$W/archived.csv"

echo "== the report"
archived=$W/archived.csv
report() { "$SOAK" report --dir "$1" --samples "$W/samples.csv" --events "$W/events.csv" --archived "$archived" --warm-up 5s; }
report "$W" >"$W/report.md" || fail+=" report"
cat "$W/report.md"
grep '^| Quarantined on purpose | [1-9]' "$W/report.md" >/dev/null || fail+=" nothing-quarantined"
# What the engine counted and what the journal did agree: the code that throws, nothing else.
quarantined=$(psql -XAtq "$DUCTUS_DATABASE_URL" -c "SELECT count(*) FROM deliveries WHERE status = 3")
grep "^| Quarantined on purpose | $quarantined " "$W/report.md" >/dev/null || fail+=" quarantined($quarantined)"
[ "$(grep -c '^| 20.* | [0-9.]* | [0-9]' "$W/report.md")" -ge 2 ] || fail+=" engine-stretches"

echo "== the same run with one arrival taken out of its journal: the report must fail"
mkdir "$W/cut"
cp "$W/plan.json" "$W/cut/"
# The last record of all is an arrival or an ACK; take the first arrival (kind 2) instead.
at=$(od -An -v -tu1 -w16 "$W/journal.bin" | awk '$1 == 2 && !n {n = NR} END {print n - 1}')
{ head -c $((at * 16)) "$W/journal.bin"; tail -c +$(((at + 1) * 16 + 1)) "$W/journal.bin"; } >"$W/cut/journal.bin"
if report "$W/cut" >"$W/cut/report.md" 2>&1; then fail+=" missed-a-loss"; fi
grep '^| Lost | 1 ' "$W/cut/report.md" >/dev/null || fail+=" loss-not-counted"

echo "== the same run with one message taken out of the archive's count: it must fail too"
awk -F, -v OFS=, 'NR == 2 { $2--; $3-- } 1' "$W/archived.csv" >"$W/archived-cut.csv"
archived=$W/archived-cut.csv
if report "$W" >"$W/archive-cut.md" 2>&1; then fail+=" missed-an-archive-gap"; fi
grep '1 of adt-main not archived' "$W/archive-cut.md" >/dev/null || fail+=" gap-not-counted"

if [ -z "$fail" ]; then rm -rf "$W"; echo PASS; else echo "logs: $W"; echo "FAIL:$fail"; exit 1; fi
