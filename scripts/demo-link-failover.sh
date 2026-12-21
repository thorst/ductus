#!/usr/bin/env bash
# 1.2.9 demo: Ductus link failover, a `ductus:` destination with a `standby` receiver.
#   gen → engine A: MLLP in, `ductus: { host: localhost, port: 7703, standby: [{ host: 127.0.0.1,
#   port: 7704 }] }` → engine B1 (link port 7703) or engine B2 (7704), one at a time, on one
#   database (a receiving site's active and its standby) → MLLP → sink
# A's doctor: B2 not started yet, refused, a warning (a waiting standby doesn't listen). While A
# sends, B1 is killed (kill -9) and B2 started in its place: A moves to B2 by itself, says so on
# its destination and in its metrics, and each message is stored once and arrives in order per
# patient. Then B2 stops and B1 starts again: A moves back. Needs openssl.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB
OUT=failover-out IN=failover-in
q() { psql -tA "$DB" -c "$1"; }
fail=""
# What an earlier run left waiting would reach B in this run and be counted: closed first.
psql -q "$DB" -c "UPDATE deliveries d SET status = 2 FROM messages m WHERE m.id = d.message_id AND m.received_at = d.received_at AND m.interface IN ('$OUT', '$IN') AND d.status = 0" \
  -c "UPDATE messages SET status = 2 WHERE interface IN ('$OUT', '$IN') AND status = 0"
cd "$P"
mkdir -p ca a/interfaces/$OUT b1/interfaces/$IN b2/interfaces/$IN

echo "== a CA, and a certificate for each engine"
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca/root.key -out ca/root.pem -days 400 -subj "/CN=Failover Demo CA" 2>/dev/null
issue() { # name CN SAN
  openssl req -newkey rsa:2048 -nodes -keyout "ca/$1.key" -out "ca/$1.csr" -subj "/CN=$2" 2>/dev/null
  printf 'basicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=%s\n' "$3" >"ca/$1.ext"
  openssl x509 -req -in "ca/$1.csr" -CA ca/root.pem -CAkey ca/root.key -CAcreateserial -out "ca/$1.pem" -days 400 -extfile "ca/$1.ext" 2>/dev/null
}
issue engine-a engine-a.demo.org DNS:engine-a.demo.org
issue engine-b engine-b.demo.org DNS:localhost,IP:127.0.0.1
for side in a b1 b2; do
  cert=engine-${side:0:1}
  cat >$side/resources.yaml <<EOF
certificates:
  $cert: { certificate_file: ../ca/$cert.pem, key_file: ../ca/$cert.key }
  demo-ca: { ca_file: ../ca/root.pem }
EOF
done

cat >a/ductus.yaml <<'EOF'
api: { listen: 127.0.0.1:7781 }
EOF
cat >a/interfaces/$OUT/interface.yaml <<EOF
name: $OUT
source: { mllp: { port: 6755 } }
ordering: { key: PID-3.1 }
retry: { initial_backoff: 200ms, max_backoff: 1s }
destinations:
  site-b:
    ductus:
      host: localhost
      port: 7703
      interface: $IN
      tls: { ca: demo-ca, certificate: engine-a }
      timeout: 2s
      standby: [{ host: 127.0.0.1, port: 7704 }]
EOF
# B1 and B2: the same interface, on the same database, never running at once (B2 is B1's
# standby: started when B1 is gone, as `ductus run --standby` would).
for b in b1 b2; do
  port=$([ $b = b1 ] && echo 7703 || echo 7704)
  api=$([ $b = b1 ] && echo 7782 || echo 7783)
  cat >$b/ductus.yaml <<EOF
api: { listen: 127.0.0.1:$api }
link: { listen: 127.0.0.1:$port, tls: { certificate: engine-b, clients: { ca: demo-ca } } }
EOF
  cat >$b/interfaces/$IN/interface.yaml <<EOF
name: $IN
source: { link: { from: ["CN=engine-a.demo.org"] } }
ordering: { key: PID-3.1 }
retry: { initial_backoff: 200ms, max_backoff: 1s }
destinations: { lab: { mllp: { host: 127.0.0.1, port: 6756 } } }
EOF
done
for side in a b1 b2; do
  (cd $side && "$BIN" validate >validate.txt) || { cat $side/validate.txt; fail+=" validate-$side"; }
done

A="" B1="" B2="" SINK="" GEN=""
cleanup() {
  for pid in $A $B1 $B2 $SINK $GEN; do kill -INT "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  forget_tokens "failover-demo-$$" || true
}
trap cleanup EXIT
wait_for() { # seconds condition
  local end=$((SECONDS + $1))
  until eval "$2"; do
    [ $SECONDS -ge $end ] && return 1
    sleep 0.5
  done
}
start() { # a|b1|b2
  (cd "$1" && exec "$BIN" run >>run.log 2>&1) &
  local pid=$!
  local seen=$(grep -c "started interfaces=" "$1/run.log" 2>/dev/null || true)
  until [ "$(grep -c "started interfaces=" "$1/run.log" 2>/dev/null || true)" -gt "${seen:-0}" ]; do
    kill -0 $pid 2>/dev/null || { cat "$1/run.log"; exit 1; }
    sleep 0.2
  done
  echo $pid
}
SINCE=$(q "SELECT now()")
"$BIN" sink --port 6756 >sink.log 2>&1 &
SINK=$!
B1=$(start b1)
A=$(start a)
echo "   engine logs: $P/a/run.log, $P/b1/run.log, $P/b2/run.log"
stored_at_b() { q "SELECT count(*) FROM messages WHERE interface = '$IN' AND received_at >= '$SINCE'"; }
unique_at_b() { q "SELECT count(DISTINCT payload) FROM messages WHERE interface = '$IN' AND received_at >= '$SINCE'"; }
sent_at_a() { q "SELECT count(*) FROM deliveries d JOIN messages m ON m.id = d.message_id AND m.received_at = d.received_at WHERE m.interface = '$OUT' AND m.received_at >= '$SINCE' AND d.status = 1"; }
TOKEN=$("$BIN" token create "failover-demo-$$" --role viewer 2>/dev/null)
on_a=(--api http://127.0.0.1:7781 --token "$TOKEN")
# Never fails (a failing substitution in `|| fail+="...$(site_b)"` would end the script).
site_b() { "$BIN" status "${on_a[@]}" 2>/dev/null | grep -- "→ site-b" | sed 's/^ *//' || true; }
metric() { curl -s -H "Authorization: Bearer $TOKEN" http://127.0.0.1:7781/api/v1/metrics | grep "^$1{" | grep -o '[0-9]*$' || true; }

echo "== doctor on A: B1 speaks the link; B2, not started, refuses: a warning"
(cd a && "$BIN" doctor --interface $OUT >doctor.txt 2>&1) || true
grep -A3 "Ductus link" a/doctor.txt | sed 's/^/   /'
grep -q "(standby)" a/doctor.txt || fail+=" doctor-standby"
grep -q "doesn't listen until it takes over" a/doctor.txt || fail+=" doctor-standby-advice"

echo "== 1,000 messages, 50 patients: A to B1"
"$BIN" gen --to 127.0.0.1:6755 --count 1000 --connections 4 --patients 50 >gen1.log 2>&1 || fail+=" gen1"
wait_for 60 '[ "$(sent_at_a)" = 1000 ]' || fail+=" sent($(sent_at_a))"
echo "   A: $(sent_at_a) sent; B: $(stored_at_b) stored"
echo "   A says: $(site_b)"
[ "$(metric ductus_link_standby)" = 0 ] || fail+=" metric-host($(metric ductus_link_standby))"

echo "== B1 killed (kill -9) while A sends; B2, its standby, started in its place"
"$BIN" gen --to 127.0.0.1:6755 --count 2000 --rate 400 --connections 4 --patients 50 --offset 100000 >gen2.log 2>&1 &
GEN=$!
sleep 2
kill -9 $B1
wait $B1 2>/dev/null || true
B1=""
echo "   B1 killed at $(stored_at_b) stored"
started=$SECONDS
B2=$(start b2)
echo "   B2 started in $((SECONDS - started)) s"
wait $GEN || fail+=" gen2"
GEN=""
wait_for 90 '[ "$(sent_at_a)" = 3000 ]' || fail+=" sent2($(sent_at_a))"
echo "   A: $(sent_at_a) sent; B: $(stored_at_b) stored, $(unique_at_b) different"
[ "$(stored_at_b)" = 3000 ] || fail+=" stored-once($(stored_at_b))"
[ "$(unique_at_b)" = 3000 ] || fail+=" unique($(unique_at_b))"
grep "switched to another receiver" a/run.log | tail -1 | sed 's/^.*WARN /   A: /'
echo "   A says: $(site_b)"
site_b | grep -q "sending to its standby 127.0.0.1:7704 since" || fail+=" status-standby($(site_b))"
echo "   metrics: ductus_link_standby $(metric ductus_link_standby), ductus_link_switches_total $(metric ductus_link_switches_total)"
[ "$(metric ductus_link_standby)" = 1 ] || fail+=" metric-standby"
[ "$(metric ductus_link_switches_total)" = 1 ] || fail+=" metric-switches"

echo "== order per patient at the sink"
wait_for 60 'grep "received .* | unique 3000 |" sink.log >/dev/null' || fail+=" sink-all($(tail -1 sink.log))"
echo "   sink: $(tail -1 sink.log)"
grep "out of order 0" <(tail -1 sink.log) >/dev/null || fail+=" order($(tail -1 sink.log))"

echo "== B2 stops, B1 starts again: A moves back"
kill -INT $B2
wait $B2 2>/dev/null || true
B2=""
B1=$(start b1)
"$BIN" gen --to 127.0.0.1:6755 --count 500 --connections 2 --patients 50 --offset 200000 >gen3.log 2>&1 || fail+=" gen3"
wait_for 60 '[ "$(sent_at_a)" = 3500 ]' || fail+=" sent3($(sent_at_a))"
echo "   A: $(sent_at_a) sent; B: $(stored_at_b) stored, $(unique_at_b) different"
[ "$(stored_at_b)" = 3500 ] || fail+=" back-stored-once($(stored_at_b))"
echo "   A says: $(site_b)"
site_b | grep -q "standby" && fail+=" still-standby($(site_b))"
[ "$(metric ductus_link_switches_total)" = 2 ] || fail+=" metric-switches-back($(metric ductus_link_switches_total))"
wait_for 60 'grep "received .* | unique 3500 |" sink.log >/dev/null' || fail+=" sink-back($(tail -1 sink.log))"
grep "out of order 0" <(tail -1 sink.log) >/dev/null || fail+=" order-back($(tail -1 sink.log))"

if [ -z "$fail" ]; then
  echo "PASS"
else
  echo "FAIL:$fail"
  exit 1
fi
