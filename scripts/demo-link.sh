#!/usr/bin/env bash
# v0.8 demo: the Ductus link (0.8.10, docs/link-protocol.md) between two engines.
#   gen → engine A: MLLP in, a `ductus:` destination → the link (TLS 1.3, a certificate on each
#   side) → engine B: `source: { link }` → MLLP → sink
# Then, while messages flow, engine B is killed (kill -9) and started again, then engine A: each
# message is stored at B exactly once, and each patient's messages arrive at the sink in order.
# B's operator pauses its links, then B drains: each time A holds its messages, says why on its
# destination, and counts no failure; it sends them once B takes messages again. A's doctor
# checks B's link port. The two sides' contracts are compared at connect: what differs is said
# (warn) or refuses the stream (on_mismatch: refuse). A sender whose certificate B's interface
# doesn't list is refused, with why on its destination.
# Needs openssl.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB
OUT=link-demo-out IN=link-demo-in
q() { psql -tA "$DB" -c "$1"; }
fail=""
# What an earlier run left waiting (its last part leaves a message A can't send) would reach B
# in this run and be counted: closed first, as filtered.
psql -q "$DB" -c "UPDATE deliveries d SET status = 2 FROM messages m WHERE m.id = d.message_id AND m.received_at = d.received_at AND m.interface IN ('link-demo-out', 'link-demo-in') AND d.status = 0" \
  -c "UPDATE messages SET status = 2 WHERE interface IN ('link-demo-out', 'link-demo-in') AND status = 0"
cd "$P"
mkdir -p ca a/interfaces/$OUT b/interfaces/$IN

echo "== a CA, and a certificate for each engine"
openssl req -x509 -newkey rsa:2048 -nodes -keyout ca/root.key -out ca/root.pem -days 400 -subj "/CN=Link Demo CA" 2>/dev/null
issue() { # name CN SAN
  openssl req -newkey rsa:2048 -nodes -keyout "ca/$1.key" -out "ca/$1.csr" -subj "/CN=$2" 2>/dev/null
  printf 'basicConstraints=CA:FALSE\nkeyUsage=digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=%s\n' "$3" >"ca/$1.ext"
  openssl x509 -req -in "ca/$1.csr" -CA ca/root.pem -CAkey ca/root.key -CAcreateserial -out "ca/$1.pem" -days 400 -extfile "ca/$1.ext" 2>/dev/null
}
issue engine-a engine-a.demo.org DNS:engine-a.demo.org
issue engine-b engine-b.demo.org DNS:localhost,IP:127.0.0.1
issue stranger stranger.demo.org DNS:stranger.demo.org
for side in a b; do
  cat >$side/resources.yaml <<EOF
certificates:
  engine-$side: { certificate_file: ../ca/engine-$side.pem, key_file: ../ca/engine-$side.key }
  stranger: { certificate_file: ../ca/stranger.pem, key_file: ../ca/stranger.key }
  demo-ca: { ca_file: ../ca/root.pem }
EOF
done
echo "   engine-a.demo.org (A presents it), engine-b.demo.org for localhost (B's link listener)"

cat >a/ductus.yaml <<'EOF'
api: { listen: 127.0.0.1:7790 }
EOF
cat >a/interfaces/$OUT/interface.yaml <<EOF
name: $OUT
source: { mllp: { port: 6751 } }
ordering: { key: PID-3.1 }
retry: { initial_backoff: 200ms, max_backoff: 1s }
destinations:
  site-b: { ductus: { host: localhost, port: 7701, interface: $IN, tls: { ca: demo-ca, certificate: engine-a } } }
EOF
cat >b/ductus.yaml <<'EOF'
api: { listen: 127.0.0.1:7791 }
link: { listen: 127.0.0.1:7701, tls: { certificate: engine-b, clients: { ca: demo-ca } } }
EOF
cat >b/interfaces/$IN/interface.yaml <<EOF
name: $IN
source: { link: { from: ["CN=engine-a.demo.org"] } }
ordering: { key: PID-3.1 }
retry: { initial_backoff: 200ms, max_backoff: 1s }
destinations: { lab: { mllp: { host: 127.0.0.1, port: 6752 } } }
EOF
(cd a && "$BIN" validate >validate.txt) || { cat a/validate.txt; fail+=" validate-a"; }
(cd b && "$BIN" validate >validate.txt) || { cat b/validate.txt; fail+=" validate-b"; }

A="" B="" SINK="" GEN=""
cleanup() {
  for pid in $A $B $SINK $GEN; do kill -INT "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  forget_tokens "link-demo-ops-$$" || true
}
trap cleanup EXIT
wait_for() { # seconds condition
  local end=$((SECONDS + $1))
  until eval "$2"; do
    [ $SECONDS -ge $end ] && return 1
    sleep 0.5
  done
}
start() { # a|b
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
"$BIN" sink --port 6752 >sink.log 2>&1 &
SINK=$!
B=$(start b)
A=$(start a)
echo "   engine logs: $P/a/run.log, $P/b/run.log"
stored_at_b() { q "SELECT count(*) FROM messages WHERE interface = '$IN' AND received_at >= '$SINCE'"; }
unique_at_b() { q "SELECT count(DISTINCT payload) FROM messages WHERE interface = '$IN' AND received_at >= '$SINCE'"; }
sent_at_a() { q "SELECT count(*) FROM deliveries d JOIN messages m ON m.id = d.message_id AND m.received_at = d.received_at WHERE m.interface = '$OUT' AND m.received_at >= '$SINCE' AND d.status = 1"; }

echo "== 2,000 messages, 50 patients: A to B over the link"
"$BIN" gen --to 127.0.0.1:6751 --count 2000 --connections 4 --patients 50 >gen1.log 2>&1 || fail+=" gen1"
wait_for 60 '[ "$(sent_at_a)" = 2000 ]' || fail+=" sent($(sent_at_a))"
echo "   A: $(sent_at_a) sent; B: $(stored_at_b) stored"
[ "$(stored_at_b)" = 2000 ] || fail+=" stored-once($(stored_at_b))"
wait_for 30 'grep "received 2000 | unique 2000" sink.log >/dev/null' || fail+=" sink1($(tail -1 sink.log))"
echo "   sink: $(tail -1 sink.log)"
grep "link connected" b/run.log | sed -n 1p | sed 's/^.*INFO /   B: /'

echo "== B killed (kill -9) while A sends, then started again"
"$BIN" gen --to 127.0.0.1:6751 --count 2000 --rate 400 --connections 4 --patients 50 --offset 100000 >gen2.log 2>&1 &
GEN=$!
sleep 2
kill -9 $B
wait $B 2>/dev/null || true
echo "   B killed at $(stored_at_b) stored"
sleep 2
B=$(start b)
wait $GEN || fail+=" gen2"
GEN=""
wait_for 90 '[ "$(sent_at_a)" = 4000 ]' || fail+=" sent2($(sent_at_a))"
echo "   A: $(sent_at_a) sent; B: $(stored_at_b) stored, $(unique_at_b) different"
[ "$(stored_at_b)" = 4000 ] || fail+=" b-crash-stored-once($(stored_at_b))"

echo "== A killed (kill -9) while it sends, then started again"
timeout 20 "$BIN" gen --to 127.0.0.1:6751 --count 2000 --rate 400 --connections 4 --patients 50 --offset 200000 >gen3.log 2>&1 &
GEN=$!
sleep 2
kill -9 $A
wait $A 2>/dev/null || true
wait $GEN 2>/dev/null || true # its sender loses A too, and gives up
GEN=""
# Whatever A stored is what must reach B once (A ACKed those, or would have).
want=$(q "SELECT count(*) FROM messages WHERE interface = '$OUT' AND received_at >= '$SINCE'")
echo "   A killed with $want stored, $(sent_at_a) of them sent"
A=$(start a)
wait_for 90 '[ "$(sent_at_a)" = "$want" ]' || fail+=" sent3($(sent_at_a) of $want)"
echo "   A: $want stored, $(sent_at_a) sent; B: $(stored_at_b) stored, $(unique_at_b) different"
[ "$(stored_at_b)" = "$want" ] || fail+=" a-crash-stored-once($(stored_at_b) of $want)"
[ "$(unique_at_b)" = "$want" ] || fail+=" a-crash-unique($(unique_at_b))"

echo "== order per patient at the sink"
wait_for 60 'grep "received .* | unique $want |" sink.log >/dev/null' || fail+=" sink-all($(tail -1 sink.log))"
echo "   sink: $(tail -1 sink.log)"
grep "out of order 0" <(tail -1 sink.log) >/dev/null || fail+=" order($(tail -1 sink.log))"

# 0.8.10.3: a receiver that can't take messages says so, and for how long.
OPS=$("$BIN" token create "link-demo-ops-$$" --role operator 2>/dev/null)
on_a=(--api http://127.0.0.1:7790 --token "$OPS")
on_b=(--api http://127.0.0.1:7791 --token "$OPS")
# Never fails (a failing substitution in `|| fail+="...$(site_b)"` would end the script).
site_b() { "$BIN" status "${on_a[@]}" 2>/dev/null | grep -- "→ site-b" | sed 's/^ *//' || true; }
failed_since() { q "SELECT count(*) FROM deliveries d JOIN messages m ON m.id = d.message_id AND m.received_at = d.received_at WHERE m.interface = '$OUT' AND m.received_at >= '$1' AND d.attempts > 0"; }

echo "== B's operator pauses its links (planned maintenance): A holds, says why, counts no failure"
"$BIN" pause $IN --link --until 10m --reason "planned maintenance" "${on_b[@]}" | sed 's/^/   B: /' || fail+=" pause-link"
T=$(q "SELECT now()")
before=$(stored_at_b)
"$BIN" gen --to 127.0.0.1:6751 --count 200 --patients 20 --offset 400000 >gen5.log 2>&1 || fail+=" gen5"
# `until` is a time, or a date and a time when it ends tomorrow (a run near midnight UTC).
wait_for 20 'site_b | grep -q "paused by .engine-b. until [0-9: -]*: planned maintenance, 200 waiting"' || fail+=" pause-not-said($(site_b))"
echo "   A: $(site_b)"
sleep 2
[ "$(stored_at_b)" = "$before" ] || fail+=" stored-while-paused($(stored_at_b) of $before)"
"$BIN" resume $IN --link "${on_b[@]}" | sed 's/^/   B: /' || fail+=" resume-link"
wait_for 30 '[ "$(stored_at_b)" = $((before + 200)) ]' || fail+=" after-resume($(stored_at_b))"
echo "   B: $(($(stored_at_b) - before)) stored after the resume; A: $(failed_since "$T") failed attempts"
[ "$(failed_since "$T")" = 0 ] || fail+=" pause-counted-failures($(failed_since "$T"))"

echo "== B drains: said to A as a pause; A sends once B takes messages again"
T=$(q "SELECT now()")
before=$(stored_at_b)
"$BIN" drain "${on_b[@]}" >/dev/null || fail+=" drain"
"$BIN" gen --to 127.0.0.1:6751 --count 200 --patients 20 --offset 500000 >gen6.log 2>&1 || fail+=" gen6"
wait_for 20 'site_b | grep -q "paused by .engine-b.: the receiving engine is draining"' || fail+=" drain-not-said($(site_b))"
echo "   A: $(site_b)"
[ "$(stored_at_b)" = "$before" ] || fail+=" stored-while-draining($(stored_at_b) of $before)"
"$BIN" resume "${on_b[@]}" >/dev/null || fail+=" resume"
wait_for 30 '[ "$(stored_at_b)" = $((before + 200)) ]' || fail+=" after-drain($(stored_at_b))"
echo "   B: $(($(stored_at_b) - before)) stored after the drain ended; A: $(failed_since "$T") failed attempts"
[ "$(failed_since "$T")" = 0 ] || fail+=" drain-counted-failures($(failed_since "$T"))"

# 1.1.7: each side says what it sends or takes when it connects; what differs is named.
restart() { # a|b: after its interface.yaml changed
  local pid; [ "$1" = a ] && pid=$A || pid=$B
  kill -INT "$pid"
  # Started in a command substitution, so not this shell's child: `wait` can't wait for it.
  while kill -0 "$pid" 2>/dev/null; do sleep 0.1; done
  if [ "$1" = a ]; then A=$(start a); else B=$(start b); fi
}
b_takes() { # contract
  cat >b/interfaces/$IN/interface.yaml <<EOF
name: $IN
source: { link: { from: ["CN=engine-a.demo.org"], contract: $1 } }
ordering: { key: PID-3.1 }
retry: { initial_backoff: 200ms, max_backoff: 1s }
destinations: { lab: { mllp: { host: 127.0.0.1, port: 6752 } } }
EOF
}
cat >a/interfaces/$OUT/interface.yaml <<EOF
name: $OUT
source: { mllp: { port: 6751 } }
ordering: { key: PID-3.1 }
retry: { initial_backoff: 200ms, max_backoff: 1s }
destinations:
  site-b:
    ductus:
      host: localhost
      port: 7701
      interface: $IN
      tls: { ca: demo-ca, certificate: engine-a }
      contract: { types: [ADT^A01, ORU^R01], version: "2.5.1" }
EOF
echo "== the contract: A may send ORU^R01, B's interface takes only ADT (warn): taken, said on both sides"
b_takes "{ types: [ADT], version: '2.5.1' }"
restart b
restart a
before=$(stored_at_b)
"$BIN" gen --to 127.0.0.1:6751 --count 5 --patients 5 --offset 600000 >gen7.log 2>&1 || fail+=" gen7"
wait_for 20 '[ "$(stored_at_b)" = $((before + 5)) ]' || fail+=" contract-warn-not-taken($(stored_at_b))"
wait_for 10 'site_b | grep -q "contract differs: types: the sender may send ORU^R01"' || fail+=" contract-not-shown($(site_b))"
echo "   A: $(site_b)"
grep -q "link contract differs.*ORU^R01" b/run.log || fail+=" contract-not-logged-at-b"
grep "link contract differs" b/run.log | tail -1 | sed 's/^.*WARN /   B: /'

echo "== the same with on_mismatch: refuse: B refuses the stream, A says why and waits"
b_takes "{ types: [ADT], on_mismatch: refuse }"
restart b
before=$(stored_at_b)
"$BIN" gen --to 127.0.0.1:6751 --count 1 --patients 1 --offset 700000 >gen8.log 2>&1 || fail+=" gen8"
wait_for 20 'grep -q "refused: interface .$IN..s contract differs: types: the sender may send ORU^R01" a/run.log' || fail+=" contract-not-refused"
grep "contract differs" a/run.log | grep refused | tail -1 | sed 's/^.*WARN /   A: /'
[ "$(stored_at_b)" = "$before" ] || fail+=" stored-though-refused"
b_takes "{ types: [ADT, ORU] }"
restart b
wait_for 30 '[ "$(stored_at_b)" = $((before + 1)) ]' || fail+=" after-contract-fixed($(stored_at_b))"
echo "   B takes ORU too: the waiting message is stored; A: $(site_b)"
site_b | grep -q "contract differs" && fail+=" contract-still-shown"

echo "== where a message came from: B's message says A's engine, interface, id and the hop's time"
last_b=$(q "SELECT id FROM messages WHERE interface = '$IN' AND received_at >= '$SINCE' ORDER BY id DESC LIMIT 1")
curl -sf -H "Authorization: Bearer $OPS" "http://127.0.0.1:7791/api/v1/messages/$last_b" >msg.json || fail+=" message-api"
python3 - msg.json <<'PY' || fail+=" no-link-origin"
import json, sys
m = json.load(open(sys.argv[1]))
l = m["link"]
assert l["engine"] == "engine-a.demo.org" and l["interface"] == "link-demo-out", l
assert l["first"]["engine"] == l["engine"] and l["first"]["id"] == l["id"], l
print(f"   B: message {m['id']} came from {l['engine']} ({l['interface']}, message {l['id']}), received there at {l['received_at']}")
PY

"$BIN" token revoke "link-demo-ops-$$" >/dev/null 2>&1 || true

echo "== doctor on A: B's link port speaks the link"
(cd a && "$BIN" doctor --interface $OUT >doctor.txt 2>&1) || true
grep -q "speaks .ductus-link/1." a/doctor.txt || fail+=" doctor($(grep -A6 'Ductus link' a/doctor.txt | tr '\n' ' '))"
grep -A6 "Ductus link" a/doctor.txt | sed 's/^/   /'

echo "== an engine B's interface doesn't list: refused, with why"
cat >a/interfaces/$OUT/interface.yaml <<EOF
name: $OUT
source: { mllp: { port: 6751 } }
ordering: { key: PID-3.1 }
retry: { initial_backoff: 200ms, max_backoff: 1s }
destinations:
  site-b: { ductus: { host: localhost, port: 7701, interface: $IN, tls: { ca: demo-ca, certificate: stranger } } }
EOF
kill -INT $A
wait $A 2>/dev/null || true
A=$(start a)
"$BIN" gen --to 127.0.0.1:6751 --count 1 --patients 1 --offset 300000 >gen4.log 2>&1 || fail+=" gen4"
wait_for 20 'grep -q "refused.*from:. doesn.t list this engine.s certificate (stranger.demo.org)" a/run.log' || fail+=" not-refused"
grep "refused" a/run.log | tail -1 | sed 's/^.*WARN /   A: /'
grep " ERROR " a/run.log b/run.log >/dev/null && fail+=" errors-in-the-log"

if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; tail -n 20 a/run.log b/run.log; exit 1; fi
