#!/usr/bin/env bash
# Workers against a receiver's round trip, measured (0.8.6.1): how many messages a second one
# destination delivers to an MLLP receiver that takes DELAY per message, with the interface shared
# (one worker) and `isolation: dedicated` with 1, 2, 4 and 8 workers, and what each costs in
# memory. The numbers that decide whether `concurrency: N` inside a worker is worth building
# (v0.8-design.md F, decisions.md).
#
#   bash scripts/bench-workers.sh                 # every shape at DELAYS (default 0ms 5ms 40ms)
#   DELAYS=40ms SHAPES="shared d4" bash scripts/bench-workers.sh
#
# Each run: a project of its own in a temp folder (an MLLP source, `ordering.key`
# PID-3.1 so its 64 lanes spread over the workers, a small transform, one MLLP destination), an
# engine on the dev database (scripts/dev/db.sh, its own interface name per run), `ductus sink
# --delay` as the receiver. The destination is paused while BACKLOG messages are stored, then
# resumed; the rate is what the sink received between two of its 5 s counts after the first, and
# memory is the engine's resident set at the end. Not a pass/fail demo: it prints a table.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/dev/db.sh
BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DELAYS=${DELAYS:-0ms 5ms 40ms}
SHAPES=${SHAPES:-shared d1 d2 d4 d8}
# Messages stored before delivery resumes: enough to last past the sink's third count (15 s) at
# the fastest shape for that delay. BACKLOG overrides it.
backlog_for() {
  [ -n "${BACKLOG:-}" ] && { echo "$BACKLOG"; return; }
  case $1 in 0ms) echo 60000 ;; 5ms) echo 15000 ;; *) echo 6000 ;; esac
}
PATIENTS=${PATIENTS:-2000}
WORK=$(mktemp -d)
ENGINE=
SINK=
TOKEN_NAME="bench-workers-$$"
cleanup() {
  [ -n "$SINK" ] && kill -INT "$SINK" 2>/dev/null && wait "$SINK" 2>/dev/null || true
  [ -n "$ENGINE" ] && kill -INT "$ENGINE" 2>/dev/null && wait "$ENGINE" 2>/dev/null || true
  "$BIN" token revoke "$TOKEN_NAME" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }
# Pausing and resuming the destination (operator), one token for the run.
TOKEN=$("$BIN" token create "$TOKEN_NAME" --role operator 2>/dev/null | sed -n 1p)
api() { curl -sf -H "Authorization: Bearer $TOKEN" "$@"; }

printf "%-8s %-7s %12s %10s\n" delay shape "delivered/s" "RSS MB"
for delay in $DELAYS; do
  for shape in $SHAPES; do
    P=$WORK/$shape-$delay
    name="workers-$$-$shape-${delay}"
    backlog=$(backlog_for "$delay")
    in=$(free_port)
    out=$(free_port)
    apiport=$(free_port)
    mkdir -p "$P/interfaces/$name"
    case $shape in
      shared) iso="" ;;
      d*) iso="isolation: dedicated
workers: ${shape#d}" ;;
    esac
    cat >"$P/interfaces/$name/interface.yaml" <<EOF
name: $name
source: { mllp: { host: 127.0.0.1, port: $in } }
ordering: { key: PID-3.1 }
script: transform.ts
$iso
destinations: { lab: { mllp: { host: 127.0.0.1, port: $out } } }
EOF
    cat >"$P/interfaces/$name/transform.ts" <<'EOF'
import type { Message } from "@ductus/sdk";

export function transform(msg: Message) {
  msg.PV1[2] = String(msg.PV1[2]).toUpperCase();
  return msg;
}
EOF
    "$BIN" sink --port "$out" --delay "$delay" >"$P/sink.log" 2>&1 &
    SINK=$!
    "$BIN" run --root "$P" --api-listen "127.0.0.1:$apiport" >"$P/run.log" 2>&1 &
    ENGINE=$!
    until grep "started interfaces=" "$P/run.log" >/dev/null 2>&1; do
      kill -0 "$ENGINE" || { cat "$P/run.log" >&2; exit 1; }
      sleep 0.2
    done
    # The backlog first, delivery paused, so the rate is delivery's alone.
    base="http://127.0.0.1:$apiport/api/v1/interfaces/$name/destinations/lab"
    api -X POST "$base/pause" >/dev/null
    "$BIN" gen --to "127.0.0.1:$in" --count "$backlog" --patients "$PATIENTS" --connections 8 >"$P/gen.log" 2>&1
    api -X DELETE "$base/pause" >/dev/null
    # Two of the sink's 5 s counts after its first: the rate between them.
    until [ "$(grep -c '^received' "$P/sink.log")" -ge 3 ] || grep -q "received $backlog " "$P/sink.log"; do sleep 1; done
    counts=$(grep '^received' "$P/sink.log" | sed -n '1,3p' | awk '{print $2}' | tr '\n' ' ')
    read -r c1 c2 c3 <<<"$counts"
    if [ -n "${c3:-}" ] && [ "$c3" -lt "$backlog" ]; then rate=$(( (c3 - c2) / 5 )); else rate="(backlog too small)"; fi
    rss=$(awk '/VmRSS/ {printf "%.0f", $2 / 1024}' "/proc/$ENGINE/status")
    printf "%-8s %-7s %12s %10s\n" "$delay" "$shape" "$rate" "$rss"
    kill -INT "$ENGINE"; wait "$ENGINE" || true; ENGINE=
    kill -INT "$SINK"; wait "$SINK" || true; SINK=
  done
done
