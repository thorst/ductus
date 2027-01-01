#!/usr/bin/env bash
# The Ductus link against MLLP across a simulated WAN, measured (0.8.10.4, docs/link-protocol.md
# "Measured before it ships"): for docs/configure/link.md's "When to use it".
#
#   bash scripts/bench-link.sh                       # every shape at 0, 40 and 100 ms, then the faults
#   RTTS=40 SHAPES="mllp1 link" FAULTS= bash scripts/bench-link.sh
#   QUICK=1 bash scripts/bench-link.sh               # a short try of the script itself (noise)
#   SIGN=ec SHAPES=link4 bash scripts/bench-link.sh  # the link signs and B checks (1.4.12): ec or rsa keys
#
# Two engines on the dev database (scripts/dev/db.sh; interface names of their own per run):
# engine A takes `ductus gen`'s ADT over MLLP and sends it to engine B, which stores it. The network
# between them is netem on loopback (`tc`, so it needs sudo), filtered to B's receiving port only:
# a round trip of R adds R/2 each way, nothing else on the machine is touched, and the filter is
# removed at the end (also on Ctrl-C; if a run was killed hard: `sudo tc qdisc del dev lo root`).
#
# Shapes, A's destination to B:
#   mllp1    one MLLP connection (a shared interface: one worker)
#   mllp16   16 MLLP connections (isolation: dedicated, workers: 16)
#   link     one Ductus link (a shared interface: one worker, one connection)
#   link4    one Ductus link, 4 workers sharing it (isolation: dedicated, workers: 4): while one
#            waits for its batch's answers, the others send theirs
# Both sides have `ordering: { key: PID-3.1 }`. B's own destination is paused from its start, so B
# only stores: what's measured is the way from A to B.
#
# Each shape and round trip:
#   1. send to stored: LIGHT messages at LIGHT_RATE a second (below every shape's capacity), each
#      one's time from stored at A to stored at B (p50, max).
#   2. rate: BACKLOG messages (PATIENTS patients) stored at A with its destination paused, then
#      resumed: messages a second at B over the span B stored them in, stopped after CAP seconds
#      (one MLLP connection at 100 ms would take over an hour for 50,000: its rate is steady long
#      before that). Then order per patient and duplicates at B, from MSH-10 (gen's sequence).
# Faults, at FAULT_RTT, each shape in FAULT_SHAPES: B killed (kill -9) halfway through the backlog
# and started again; the connection(s) cut halfway (TCP resets for 3 s, iptables): lost, stored
# twice and out of order at B once A has sent everything.
# Results in $WORK/summary.txt. Not a pass/fail demo: it prints what it measured. Every run takes
# the whole machine: nothing else (check.sh, a build) at the same time.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/dev/db.sh
BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
if [ -n "${QUICK:-}" ]; then
  : "${BACKLOG:=3000}" "${CAP:=20}" "${LIGHT:=20}" "${RTTS:=0 40}" "${FAULT_SHAPES:=link}"
fi
RTTS=${RTTS:-0 40 100}
SHAPES=${SHAPES:-mllp1 mllp16 link link4}
FAULTS=${FAULTS-kill cut}
FAULT_RTT=${FAULT_RTT:-40}
FAULT_SHAPES=${FAULT_SHAPES:-mllp16 link link4}
BACKLOG=${BACKLOG:-50000}
PATIENTS=${PATIENTS:-2000}
CAP=${CAP:-240}
LIGHT=${LIGHT:-60}
LIGHT_RATE=${LIGHT_RATE:-2}
SIGN=${SIGN:-}
KEY=(rsa:2048)
[ "$SIGN" = ec ] && KEY=(ec -pkeyopt ec_paramgen_curve:prime256v1)
WORK=${WORK:-$HOME/ductus-linkbench}
command -v openssl >/dev/null || { echo "needs openssl" >&2; exit 2; }
sudo -n tc qdisc show dev lo >/dev/null || { echo "needs sudo for tc (netem on loopback)" >&2; exit 2; }
sudo -n iptables -L -n >/dev/null || { echo "needs sudo for iptables (the cut)" >&2; exit 2; }
rm -rf "$WORK"
mkdir -p "$WORK"
RUN="lb$$"
TOKEN_NAME="bench-link-$$"
A="" B="" PORT_B="" CUT=""
q() { psql -tA "$DB" -c "$1"; }
say() { echo "$*" | tee -a "$WORK/summary.txt"; }
unshape() { sudo -n tc qdisc del dev lo root 2>/dev/null || true; }
uncut() {
  [ -n "$CUT" ] || return 0
  sudo -n iptables -D INPUT -p tcp --dport "$CUT" -j REJECT --reject-with tcp-reset 2>/dev/null || true
  sudo -n iptables -D INPUT -p tcp --sport "$CUT" -j REJECT --reject-with tcp-reset 2>/dev/null || true
  CUT=""
}
stop() { # pid
  [ -n "$1" ] || return 0
  kill -INT "$1" 2>/dev/null || true
  wait "$1" 2>/dev/null || true
}
# What a capped run left waiting at A is closed (as filtered): no engine runs these names again,
# and pending deliveries left behind would be counted by the console's totals forever.
close_leftovers() {
  psql -q "$DB" -c "UPDATE deliveries d SET status = 2 FROM messages m WHERE m.id = d.message_id AND m.received_at = d.received_at AND m.interface LIKE '$RUN-%' AND d.status = 0" \
    -c "UPDATE messages SET status = 2 WHERE interface LIKE '$RUN-%' AND status = 0" >/dev/null
}
cleanup() {
  uncut
  unshape
  stop "$A"
  stop "$B"
  close_leftovers || true
  forget_tokens "$TOKEN_NAME" || true
}
trap cleanup EXIT
free_port() { python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }

# netem on loopback for B's receiving port only, both directions, half the round trip each way.
shape() { # rtt_ms port
  unshape
  [ "$1" = 0 ] && return 0
  local half
  half=$(awk -v r="$1" 'BEGIN { print r / 2 }')
  sudo -n tc qdisc add dev lo root handle 1: prio bands 4
  sudo -n tc qdisc add dev lo parent 1:4 handle 40: netem delay "${half}ms" limit 100000
  sudo -n tc filter add dev lo parent 1: protocol ip prio 1 u32 match ip dport "$2" 0xffff flowid 1:4
  sudo -n tc filter add dev lo parent 1: protocol ip prio 1 u32 match ip sport "$2" 0xffff flowid 1:4
}

# A CA and a certificate for each engine (the link needs TLS both ways).
(
  cd "$WORK"
  mkdir ca
  openssl req -x509 -newkey rsa:2048 -nodes -keyout ca/root.key -out ca/root.pem -days 30 -subj "/CN=Link Bench CA" 2>/dev/null
  for side in a b; do
    openssl req -newkey "${KEY[@]}" -nodes -keyout "ca/$side.key" -out "ca/$side.csr" -subj "/CN=engine-$side.bench" 2>/dev/null
    printf 'basicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:localhost,IP:127.0.0.1\n' >"ca/$side.ext"
    openssl x509 -req -in "ca/$side.csr" -CA ca/root.pem -CAkey ca/root.key -CAcreateserial -out "ca/$side.pem" -days 30 -extfile "ca/$side.ext" 2>/dev/null
  done
)
TOKEN=$("$BIN" token create "$TOKEN_NAME" --role operator 2>/dev/null | sed -n 1p)
api() { curl -sf -H "Authorization: Bearer $TOKEN" "$@"; }

start() { # root api_port: waits for this start's "started" line, prints the pid
  local seen
  seen=$(grep -c "started interfaces=" "$1/run.log" 2>/dev/null || true)
  "$BIN" run --root "$1" --api-listen "127.0.0.1:$2" >>"$1/run.log" 2>&1 &
  local pid=$!
  until [ "$(grep -c "started interfaces=" "$1/run.log" 2>/dev/null || true)" -gt "${seen:-0}" ]; do
    kill -0 $pid 2>/dev/null || { tail -n 30 "$1/run.log" >&2; exit 1; }
    sleep 0.2
  done
  echo $pid
}

# One case's two engines: projects in $P/a and $P/b, names $OUT and $IN, ports in globals.
setup() { # shape case
  P=$WORK/$2
  OUT="$RUN-$2-out" IN="$RUN-$2-in"
  PORT_IN=$(free_port) PORT_B=$(free_port) API_A=$(free_port) API_B=$(free_port)
  mkdir -p "$P/a/interfaces/$OUT" "$P/b/interfaces/$IN"
  for side in a b; do
    cat >"$P/$side/resources.yaml" <<EOF
certificates:
  engine-$side: { certificate_file: $WORK/ca/$side.pem, key_file: $WORK/ca/$side.key }
  bench-ca: { ca_file: $WORK/ca/root.pem }
EOF
  done
  local iso="" dest source_b
  case $1 in
    mllp1) dest="{ mllp: { host: 127.0.0.1, port: $PORT_B } }" ;;
    mllp16)
      iso=$'isolation: dedicated\nworkers: 16'
      dest="{ mllp: { host: 127.0.0.1, port: $PORT_B } }"
      ;;
    link | link4)
      [ "$1" = link4 ] && iso=$'isolation: dedicated\nworkers: 4'
      dest="{ ductus: { host: localhost, port: $PORT_B, interface: $IN, tls: { ca: bench-ca, certificate: engine-a }${SIGN:+, sign: true} } }"
      ;;
  esac
  cat >"$P/a/interfaces/$OUT/interface.yaml" <<EOF
name: $OUT
source: { mllp: { host: 127.0.0.1, port: $PORT_IN } }
ordering: { key: PID-3.1 }
$iso
retry: { initial_backoff: 200ms, max_backoff: 1s }
destinations: { site-b: $dest }
EOF
  if [[ $1 == link* ]]; then
    printf 'link: { listen: 127.0.0.1:%s, tls: { certificate: engine-b, clients: { ca: bench-ca } } }\n' "$PORT_B" >"$P/b/ductus.yaml"
    source_b="{ link: { from: [\"CN=engine-a.bench\"]${SIGN:+, signed: { ca: bench-ca, on_failure: refuse \}} } }"
  else
    source_b="{ mllp: { host: 127.0.0.1, port: $PORT_B } }"
  fi
  cat >"$P/b/interfaces/$IN/interface.yaml" <<EOF
name: $IN
source: $source_b
ordering: { key: PID-3.1 }
destinations: { onward: { mllp: { host: 127.0.0.1, port: 9 } } }
EOF
}
# B's own destination stays paused: B only stores, so what's measured is the way to B.
start_b() {
  B=$(start "$P/b" "$API_B")
  api -X POST "http://127.0.0.1:$API_B/api/v1/interfaces/$IN/destinations/onward/pause" >/dev/null
}
pause_a() { api -X POST "http://127.0.0.1:$API_A/api/v1/interfaces/$OUT/destinations/site-b/pause" >/dev/null; }
resume_a() { api -X DELETE "http://127.0.0.1:$API_A/api/v1/interfaces/$OUT/destinations/site-b/pause" >/dev/null; }
# gen's sequence (MSH-10): the light messages from 1, the backlog from 1,000,000.
at_b() { q "SELECT count(*) FROM messages WHERE interface = '$IN' AND received_at >= '$SINCE' AND control_id::bigint >= $1"; }
sent_at_a() { q "SELECT count(*) FROM deliveries d JOIN messages m ON m.id = d.message_id AND m.received_at = d.received_at WHERE m.interface = '$OUT' AND m.received_at >= '$SINCE' AND m.control_id::bigint >= 1000000 AND d.status = 1"; }
wait_for() { # seconds condition
  local end=$((SECONDS + $1))
  until eval "$2"; do
    [ $SECONDS -ge $end ] && return 1
    sleep 0.5
  done
}
# Rate at B over the span it stored them in; lost, twice and out of order per patient.
measure() { # → "stored rate twice disorder"
  q "WITH b AS (SELECT id, received_at, ordering_key, control_id::bigint AS seq FROM messages
       WHERE interface = '$IN' AND received_at >= '$SINCE' AND control_id::bigint >= 1000000),
     o AS (SELECT seq < lag(seq) OVER (PARTITION BY ordering_key ORDER BY id) AS back FROM b)
     SELECT count(DISTINCT seq) || ' ' ||
       round((count(*) - 1) / greatest(extract(epoch FROM max(received_at) - min(received_at)), 0.001)) || ' ' ||
       (count(*) - count(DISTINCT seq)) || ' ' || (SELECT count(*) FROM o WHERE back) FROM b" | tr -s ' '
}
latency() { # → "p50 max" in ms, stored at A to stored at B
  q "SELECT round(percentile_cont(0.5) WITHIN GROUP (ORDER BY ms)::numeric, 1) || ' ' || round(max(ms)::numeric, 1)
     FROM (SELECT extract(epoch FROM b.received_at - a.received_at) * 1000 AS ms
           FROM messages a JOIN messages b ON b.control_id = a.control_id
           WHERE a.interface = '$OUT' AND b.interface = '$IN' AND a.received_at >= '$SINCE'
             AND b.received_at >= '$SINCE' AND a.control_id::bigint < 1000000) x"
}
backlog() { # stored at A with the destination paused
  pause_a
  "$BIN" gen --to "127.0.0.1:$PORT_IN" --count "$BACKLOG" --patients "$PATIENTS" --connections 8 --offset 1000000 >"$P/gen.log" 2>&1
}
finish() {
  stop "$A"
  stop "$B"
  A="" B=""
  unshape
  close_leftovers
}

say "The Ductus link against MLLP, measured with ductus $("$BIN" --version | awk '{print $2}'), $(date -u +%Y-%m-%dT%H:%MZ); $(nproc) cores; netem on loopback; both engines and their database on this machine"
say "backlog $BACKLOG ADT, $PATIENTS patients${SIGN:+, signed and checked ($SIGN)}; rate stopped after ${CAP}s; send to stored at $LIGHT_RATE msg/s"
say ""
printf -v line "%-6s %-7s %10s %16s %9s %6s %10s %12s" rtt shape "msg/s" "stored" "twice" "order" "p50 ms" "max ms"
say "$line"
for rtt in $RTTS; do
  for s in $SHAPES; do
    setup "$s" "$s-${rtt}ms"
    SINCE=$(q "SELECT now()")
    start_b
    A=$(start "$P/a" "$API_A")
    shape "$rtt" "$PORT_B"
    "$BIN" gen --to "127.0.0.1:$PORT_IN" --count "$LIGHT" --rate "$LIGHT_RATE" --patients 20 >"$P/light.log" 2>&1
    wait_for 60 '[ "$(at_b 0)" -ge "$LIGHT" ]' || true
    read -r p50 max <<<"$(latency)"
    backlog
    resume_a
    wait_for "$CAP" '[ "$(at_b 1000000)" -ge "$BACKLOG" ]' || true
    read -r stored rate twice disorder <<<"$(measure)"
    printf -v line "%-6s %-7s %10s %16s %9s %6s %10s %12s" "${rtt}ms" "$s" "$rate" "$stored/$BACKLOG" "$twice" "$disorder" "$p50" "$max"
    say "$line"
    finish
  done
done

[ -n "$FAULTS" ] && { say ""; say "Faults at ${FAULT_RTT} ms, halfway through $BACKLOG: at B once A has sent every one"; }
for fault in $FAULTS; do
  for s in $FAULT_SHAPES; do
    setup "$s" "$s-$fault"
    SINCE=$(q "SELECT now()")
    start_b
    A=$(start "$P/a" "$API_A")
    shape "$FAULT_RTT" "$PORT_B"
    backlog
    resume_a
    T0=$SECONDS
    wait_for 900 '[ "$(at_b 1000000)" -ge $((BACKLOG / 2)) ]' || true
    case $fault in
      kill)
        kill -9 "$B"
        wait "$B" 2>/dev/null || true
        sleep 2
        start_b
        ;;
      cut)
        CUT=$PORT_B
        sudo -n iptables -I INPUT -p tcp --dport "$CUT" -j REJECT --reject-with tcp-reset
        sudo -n iptables -I INPUT -p tcp --sport "$CUT" -j REJECT --reject-with tcp-reset
        sleep 3
        uncut
        ;;
    esac
    wait_for 900 '[ "$(sent_at_a)" -ge "$BACKLOG" ]' || true
    took=$((SECONDS - T0))
    read -r stored rate twice disorder <<<"$(measure)"
    say "   $s, $fault: $((BACKLOG - stored)) lost, $twice stored twice, $disorder out of order; $(sent_at_a) sent by A in ${took}s"
    finish
  done
done
echo "results in $WORK/summary.txt; engine logs under $WORK" >&2
