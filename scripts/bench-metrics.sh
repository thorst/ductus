#!/usr/bin/env bash
# What a scrape costs at a thousand interfaces (0.8.3.1): an engine with COUNT MLLP interfaces,
# each with a transform, on 4 pool threads, DEDICATED of them `isolation: dedicated` (each worker
# its own thread and isolate: 4 workers by default, so the isolates' registry holds 4 + 4 ×
# DEDICATED). After WARM messages to each of
# the first 10 (so their series have values and their isolates have collected), it times SCRAPES
# requests each of `/metrics` (every family, the heap's included), `GET /engine` (every isolate)
# and `GET /interfaces/v-0000` (its isolate found among all), and reports min / median / p95 / max,
# the sizes, how many heap lines `/metrics` held, and the engine's memory.
#
#
# With OTLP=1 (0.8.3.3) the engine also pushes the same metrics every OTLP_INTERVAL seconds to a
# throwaway collector (python3's http.server, answering 200 to every POST), and the bench reports
# each push's time (reading the metrics, encoding, gzip, the POST), data points and size, gzipped
# and not, over OTLP_PUSHES pushes.
#
#   bash scripts/bench-metrics.sh                  # COUNT=1001 DEDICATED=100 SCRAPES=30
#   DEDICATED=0 bash scripts/bench-metrics.sh      # the shared pool alone
#   OTLP=1 bash scripts/bench-metrics.sh           # and OTLP pushes (OTLP_INTERVAL=2 OTLP_PUSHES=20)
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
COUNT=${COUNT:-1001}
DEDICATED=${DEDICATED:-100}
SCRAPES=${SCRAPES:-30}
WARM=${WARM:-200}
WORK=$(mktemp -d)
P=$WORK/project
DB=bench_metrics_$$
URL=${DUCTUS_DATABASE_URL%/*}/$DB
SINK=19996
BASE=25000
API=7796
OTLP=${OTLP:-0}
OTLP_PORT=19997
OTLP_INTERVAL=${OTLP_INTERVAL:-2}
OTLP_PUSHES=${OTLP_PUSHES:-20}

echo "== a project with $COUNT interfaces, $DEDICATED of them dedicated (in $P)"
mkdir -p "$P/environments"
printf 'variables: {}\nconsole: warn\n' >"$P/environments/prod.yaml"
for i in $(seq 0 $((COUNT - 1))); do
  n=$(printf 'v-%04d' "$i")
  d="$P/interfaces/$n"
  mkdir -p "$d"
  isolation=""
  # The dedicated ones are the last DEDICATED, so v-0000 (the one asked for) is on a pool thread.
  [ "$i" -ge $((COUNT - DEDICATED)) ] && isolation="isolation: dedicated"$'\n'
  printf 'name: %s\n%ssource: { mllp: { host: 127.0.0.1, port: %d } }\ndestinations: { receiver: { mllp: { host: 127.0.0.1, port: %d }, script: transform.ts } }\n' \
    "$n" "$isolation" $((BASE + i)) "$SINK" >"$d/interface.yaml"
  cat >"$d/transform.ts" <<'EOF'
import type { Message } from "@ductus/sdk";

export function transform(msg: Message) {
  msg.PID[5][1] = msg.PID[5][1].trim().toUpperCase();
  return msg;
}
EOF
done
"$BIN" types --root "$P" >/dev/null
if [ "$OTLP" = 1 ]; then
  printf 'telemetry:\n  otlp: { endpoint: "http://127.0.0.1:%d", interval: %ss }\n' "$OTLP_PORT" "$OTLP_INTERVAL" >"$P/ductus.yaml"
  cat >"$WORK/collector.py" <<'EOF'
import http.server, sys

class Collector(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        self.send_response(200)
        self.send_header("content-length", "0")
        self.end_headers()
    def log_message(self, *args):
        pass

http.server.ThreadingHTTPServer(("127.0.0.1", int(sys.argv[1])), Collector).serve_forever()
EOF
fi

ADMIN=$DUCTUS_DATABASE_URL
PGTZ=UTC psql "$ADMIN" -qc "CREATE DATABASE $DB"
export DUCTUS_DATABASE_URL=$URL
cleanup() {
  set +e
  pkill -INT -f "ductus run --root $P"
  pkill -INT -f "ductus sink --port $SINK"
  pkill -f "collector.py $OTLP_PORT"
  sleep 2
  PGTZ=UTC psql "$ADMIN" -qc "DROP DATABASE IF EXISTS $DB WITH (FORCE)"
  [ "${KEEP:-0}" = 1 ] && echo "kept: $WORK" || rm -rf "$WORK"
}
trap cleanup EXIT

"$BIN" sink --port $SINK >"$WORK/sink.log" 2>&1 &
[ "$OTLP" = 1 ] && { python3 "$WORK/collector.py" $OTLP_PORT >"$WORK/collector.log" 2>&1 & }
LOG=$WORK/engine.log
started=$(date +%s.%N)
# Each push at debug (its time and size); everything else as usual.
RUST_LOG=${RUST_LOG:-info,ductus_runtime::otlp=debug} \
  "$BIN" run --root "$P" --env prod --threads 4 --api-listen "127.0.0.1:$API" >"$LOG" 2>&1 &
ENGINE=$!
until grep "deployed:" "$LOG" >/dev/null 2>&1; do
  kill -0 $ENGINE 2>/dev/null || { echo "FAIL: the engine ended:"; tail -5 "$LOG"; exit 1; }
  sleep 0.2
done
echo "   started in $(awk "BEGIN { printf \"%.1f\", $(date +%s.%N) - $started }") s"
memory() { awk '/^VmRSS/ { printf "%.0f MB", $2 / 1024 }' "/proc/$ENGINE/status"; }

gens=()
for i in $(seq 0 9); do
  "$BIN" gen --to "127.0.0.1:$((BASE + i))" --count "$WARM" --connections 1 --offset $((i * 100000)) >"$WORK/gen-$i.log" 2>&1 &
  gens+=($!)
done
for g in "${gens[@]}"; do wait "$g" || { echo "FAIL: a sender failed:"; cat "$WORK"/gen-*.log | tail -5; exit 1; }; done
for _ in $(seq 1 120); do
  [ "$(psql -tA "$URL" -c "SELECT count(*) FROM deliveries WHERE status = 0")" = 0 ] && break
  sleep 0.5
done
echo "   engine: $(memory) after $((WARM * 10)) messages to 10 interfaces"

TOKEN=$("$BIN" token create bench-metrics --role viewer 2>/dev/null | head -1)
get() { curl -sf -o "$WORK/body" -w '%{time_total}\n' -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:$API/api/v1$1"; }
times() {
  local all=()
  get "$1" >/dev/null # the first, apart: connections and caches warm
  for _ in $(seq 1 "$SCRAPES"); do all+=($(get "$1" | awk '{ printf "%.1f", $1 * 1000 }')); done
  printf '%s\n' "${all[@]}" | sort -n | awk '{ a[NR] = $1 } END { printf "%s / %s / %s / %s ms", a[1], a[int((NR + 1) / 2)], a[int(NR * 0.95 + 0.5)], a[NR] }'
  printf '  (%s KB)\n' "$(($(wc -c <"$WORK/body") / 1024))"
}
echo "== $SCRAPES requests each: min / median / p95 / max"
echo "   /metrics:              $(times /metrics)"
echo "     heap lines: $(grep -c '^ductus_heap_used_bytes{' "$WORK/body") isolates, $(grep -c '^ductus_\(heap\|gc\)_' "$WORK/body") samples of $(grep -vc '^#' "$WORK/body")"
echo "   GET /engine:           $(times /engine)"
echo "   GET /interfaces/v-0000: $(times /interfaces/v-0000)"
grep -o '"isolates":\[[^]]*\]' "$WORK/body" | cut -c1-200 | sed 's/^/     /'
if [ "$OTLP" = 1 ]; then
  echo "== $OTLP_PUSHES OTLP pushes, every ${OTLP_INTERVAL}s: min / median / p95 / max"
  for _ in $(seq 1 $((OTLP_PUSHES * OTLP_INTERVAL * 3))); do
    [ "$(grep -c 'OTLP push sent' "$LOG" || true)" -ge "$OTLP_PUSHES" ] && break
    sleep 1
  done
  grep 'OTLP push failed' "$LOG" | head -3 || true
  pushes=$(grep 'OTLP push sent' "$LOG" | tail -n "$OTLP_PUSHES" || true)
  [ -n "$pushes" ] || { echo "FAIL: no push sent"; tail -5 "$LOG"; exit 1; }
  # took=12.3ms (or µs, s): in ms.
  echo "$pushes" | grep -o 'took=[0-9.]*[µm]*s' | sed 's/took=//' | awk '
    /µs$/ { sub(/µs/, ""); print $1 / 1000; next } /ms$/ { sub(/ms/, ""); print $1; next } { sub(/s/, ""); print $1 * 1000 }' |
    sort -n | awk '{ a[NR] = $1 } END { printf "   took: %.1f / %.1f / %.1f / %.1f ms (%d pushes)\n", a[1], a[int((NR + 1) / 2)], a[int(NR * 0.95 + 0.5)], a[NR], NR }'
  last=$(echo "$pushes" | tail -1)
  echo "   last: $(echo "$last" | grep -o 'points=[0-9]*') data points, $(echo "$last" | grep -o ' bytes=[0-9]*' | tr -d ' ') gzipped, $(echo "$last" | grep -o 'raw_bytes=[0-9]*')"
fi
echo "   engine: $(memory) at the end"
echo "PASS"
