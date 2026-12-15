#!/usr/bin/env bash
# 1.1.8 demo: `isolation: process`, an interface's code in a child process of its own.
#   1. Two interfaces: proc-adt in a process of its own, shared-adt in the shared pool. The engine
#      starts one child for proc-adt; five messages go through its code, whose `console` lines
#      reach the engine's log.
#   2. A message whose code spins (patient 100099) is in the child when the child is killed (-9):
#      the engine starts a new child and retries it; meanwhile shared-adt delivers as before.
#   3. Killed with that message in it three times in a row: the message is quarantined, and the
#      messages after it go through.
#   4. proc-two has `workers: 2`: two children, each taking half the lanes, all delivered.
#   5. The engine stops: no child is left.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
ADMIN=$DUCTUS_DATABASE_URL
D=ductus_process_$$
DB=$(sed -E "s#/[^/?]*(\?|$)#/$D\1#" <<<"$ADMIN")
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB DUCTUS_API_URL=http://127.0.0.1:7803
fail=""
ENGINE=""

PGTZ=UTC psql "$ADMIN" -qc "CREATE DATABASE $D"
cleanup() {
  [ -n "$ENGINE" ] && { kill -INT $ENGINE 2>/dev/null || true; while kill -0 $ENGINE 2>/dev/null; do sleep 0.2; done; }
  pkill -9 -f "isolate --root $P" 2>/dev/null || true
  PGTZ=UTC psql "$ADMIN" -qc "DROP DATABASE IF EXISTS $D WITH (FORCE)" || true
}
trap cleanup EXIT
q() { psql -tA "$DB" -c "$1"; }
children() { pgrep -f "isolate --root $P .*--interface $1\$" || true; }
child() { children proc-adt; }
files() { find "$P/interfaces/$1/out" -type f 2>/dev/null | wc -l; }
wait_for() { # <seconds> '<condition>'
  for _ in $(seq $(($1 * 5))); do eval "$2" && return 0; sleep 0.2; done
  echo "   timed out waiting for: $2"; tail -20 "$P/engine.log"; return 1
}

mkdir -p "$P/interfaces/proc-adt" "$P/interfaces/shared-adt" "$P/interfaces/proc-two"
printf 'api: { listen: 127.0.0.1:7803 }\n' >"$P/ductus.yaml"
cat >"$P/interfaces/proc-adt/interface.yaml" <<'EOF'
name: proc-adt
source: { mllp: { port: 6743 } }
script: transform.ts
isolation: process
timeout: 30s
ordering: { key: PID-3.1 }
retry: { initial_backoff: 200ms, max_backoff: 1s }
destinations:
  chart: { transform: transform, file: { dir: out } }
EOF
cat >"$P/interfaces/proc-adt/transform.ts" <<'EOF'
import type { Message } from "@ductus/sdk";
export function transform(msg: Message): Message {
  const mrn = msg.get("PID-3.1");
  console.log(`transforming ${mrn}`);
  if (mrn === "100099") {
    // Stands in for code that brings its process down: it spins until the demo kills it.
    const end = Date.now() + 25_000;
    while (Date.now() < end) {}
  }
  msg.set("MSH-4", "PROCESS");
  return msg;
}
EOF
cat >"$P/interfaces/shared-adt/interface.yaml" <<'EOF'
name: shared-adt
source: { mllp: { port: 6744 } }
destinations:
  chart: { file: { dir: out } }
EOF
cat >"$P/interfaces/proc-two/interface.yaml" <<'EOF2'
name: proc-two
source: { mllp: { port: 6745 } }
script: transform.ts
isolation: process
workers: 2
ordering: { key: PID-3.1, partitions: 8 }
destinations:
  chart: { transform: transform, file: { dir: out } }
EOF2
cp "$P/interfaces/proc-adt/transform.ts" "$P/interfaces/proc-two/transform.ts"
cd "$P"
"$BIN" validate >/dev/null || { "$BIN" validate; echo "FAIL: validation"; exit 1; }

echo "== 1. proc-adt runs in a child of the engine's"
"$BIN" run >"$P/engine.log" 2>&1 &
ENGINE=$!
wait_for 60 'grep -q "started interfaces=" "$P/engine.log"'
export DUCTUS_API_TOKEN=$("$BIN" token create process-demo --role admin 2>/dev/null)
pid=$(child)
echo "   engine pid $ENGINE, proc-adt's process pid $pid ($(($(ps -o rss= -p "$pid") / 1024)) MB resident)"
[ "$(wc -w <<<"$pid")" = 1 ] && [ "$(ps -o ppid= -p "$pid" | tr -d ' ')" = "$ENGINE" ] || fail+=" child"
curl -s -H "Authorization: Bearer $DUCTUS_API_TOKEN" "$DUCTUS_API_URL/api/v1/interfaces/proc-adt" |
  grep -q '"isolation":"process"' || fail+=" api"
"$BIN" gen --to 127.0.0.1:6743 --count 5 --patients 5 | tail -1 | sed 's/^/   /'
wait_for 20 '[ "$(files proc-adt)" -ge 5 ]' || fail+=" five"
grep -l "MSH|^~\\\\&|[^|]*|PROCESS|" interfaces/proc-adt/out/* 2>/dev/null | wc -l | sed 's/^/   transformed in the child: /'
grep "transforming 1000" engine.log | head -1 | sed -E 's/^\S+\s+/   log: /'
grep -q "proc-adt.*transforming 100000\|transforming 100000.*proc-adt" engine.log || fail+=" console"

echo "== 2. the child is killed with a message in it: retried in a new one; shared-adt goes on"
"$BIN" gen --to 127.0.0.1:6743 --count 1 --patients 1 --offset 99 | tail -1 | sed 's/^/   /'
for n in 1 2 3; do
  wait_for 20 "[ \$(grep -c 'transforming 100099' engine.log) -ge $n ]" || fail+=" spin$n"
  sleep 0.5
  kill -9 $(child)
  echo "   killed proc-adt's process ($n)"
  if [ $n = 1 ]; then
    "$BIN" gen --to 127.0.0.1:6744 --count 5 --patients 5 | tail -1 | sed 's/^/   shared-adt: /'
    wait_for 20 '[ "$(files shared-adt)" -ge 5 ]' || fail+=" shared"
    echo "   shared-adt delivered $(files shared-adt) meanwhile"
  fi
  wait_for 30 "[ \$(grep -c 'its code.s process runs again' engine.log) -ge $n ]" || fail+=" restart$n"
done
grep "its code's process ended" engine.log | head -1 | sed -E 's/^\S+\s+/   log: /'

echo "== 3. in it three times in a row: quarantined; the next ones go through"
wait_for 20 '[ "$(q "SELECT count(*) FROM deliveries WHERE status = 3")" = 1 ]' || fail+=" quarantined"
q "SELECT last_error FROM deliveries WHERE status = 3" | sed 's/^/   quarantined: /'
"$BIN" gen --to 127.0.0.1:6743 --count 3 --patients 3 --offset 10 | tail -1 | sed 's/^/   /'
wait_for 20 '[ "$(files proc-adt)" -ge 8 ]' || fail+=" after"
echo "   proc-adt delivered $(files proc-adt) in all"

echo "== 4. proc-two has workers: 2: a process each"
two=$(children proc-two)
for c in $two; do
  echo "   proc-two's process pid $c ($(($(ps -o rss= -p "$c") / 1024)) MB resident, parent $(ps -o ppid= -p "$c" | tr -d ' '))"
  [ "$(ps -o ppid= -p "$c" | tr -d ' ')" = "$ENGINE" ] || fail+=" parent"
done
[ "$(wc -w <<<"$two")" = 2 ] || fail+=" two"
"$BIN" gen --to 127.0.0.1:6745 --count 20 --patients 20 | tail -1 | sed 's/^/   /'
wait_for 20 '[ "$(files proc-two)" -ge 20 ]' || fail+=" twenty"
echo "   proc-two delivered $(files proc-two)"

echo "== 5. the engine stops: no child left"
kill -INT $ENGINE
while kill -0 $ENGINE 2>/dev/null; do sleep 0.2; done
ENGINE=""
sleep 0.5
left=$(pgrep -f "isolate --root $P" || true)
echo "   processes left: ${left:-none}"
[ -z "$left" ] || fail+=" left"

if [ -z "$fail" ]; then echo "PASS"; else echo "FAIL:$fail"; echo "log: $P/engine.log"; exit 1; fi
