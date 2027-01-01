#!/usr/bin/env bash
# v1.4 demo: signed provenance over the Ductus link (1.4.12, docs/configure/link.md "Prove it").
#   gen → site-a (signs) → hub (its code changes the message, signs) → lab (checks: `signed`)
# The lab's message names both engines, says the hub changed it, and is proven. Then a payload is
# changed in the lab's database: the message page's check says so. Then site-a stops signing: the
# lab, which takes only what began at site-a, refuses the message, and the hub's quarantine has why;
# with `on_failure: warn` the lab takes it, says so and counts it.
# Needs openssl.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
P=$(mktemp -d)
OUT=prov-demo-out HUB=prov-demo-hub LAB=prov-demo-lab
q() { psql -tA "$DB" -c "$1"; }
fail=""
# What an earlier run left waiting would be sent in this one: closed first, as filtered.
psql -q "$DB" -c "UPDATE deliveries d SET status = 2 FROM messages m WHERE m.id = d.message_id AND m.received_at = d.received_at AND m.interface IN ('$OUT', '$HUB', '$LAB') AND d.status = 0" \
  -c "UPDATE messages SET status = 2 WHERE interface IN ('$OUT', '$HUB', '$LAB') AND status = 0"
cd "$P"
mkdir -p ca a/interfaces/$OUT hub/interfaces/$HUB lab/interfaces/$LAB

openssl req -x509 -newkey rsa:2048 -nodes -keyout ca/root.key -out ca/root.pem -days 400 -subj "/CN=Sites Demo CA" 2>/dev/null
for side in a hub lab; do
  openssl req -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -keyout "ca/$side.key" -out "ca/$side.csr" -subj "/CN=$side.demo.org" 2>/dev/null
  printf 'basicConstraints=CA:FALSE\nkeyUsage=digitalSignature\nextendedKeyUsage=serverAuth,clientAuth\nsubjectAltName=DNS:localhost,DNS:%s.demo.org\n' "$side" >"ca/$side.ext"
  openssl x509 -req -in "ca/$side.csr" -CA ca/root.pem -CAkey ca/root.key -CAcreateserial -out "ca/$side.pem" -days 400 -extfile "ca/$side.ext" 2>/dev/null
  cat >$side/resources.yaml <<EOF
certificates:
  us: { certificate_file: ../ca/$side.pem, key_file: ../ca/$side.key }
  sites-ca: { ca_file: ../ca/root.pem }
EOF
done
echo 'api: { listen: 127.0.0.1:7790 }' >a/ductus.yaml
cat >hub/ductus.yaml <<'EOF'
api: { listen: 127.0.0.1:7791 }
link: { listen: 127.0.0.1:7701, tls: { certificate: us, clients: { ca: sites-ca } } }
EOF
cat >lab/ductus.yaml <<'EOF'
api: { listen: 127.0.0.1:7792 }
link: { listen: 127.0.0.1:7702, tls: { certificate: us, clients: { ca: sites-ca } } }
EOF
site_a() { # sign
  cat >a/interfaces/$OUT/interface.yaml <<EOF
name: $OUT
source: { mllp: { port: 6753 } }
ordering: { key: PID-3.1 }
destinations:
  hub: { ductus: { host: localhost, port: 7701, interface: $HUB, tls: { ca: sites-ca, certificate: us }, sign: $1 } }
EOF
}
cat >hub/interfaces/$HUB/interface.yaml <<EOF
name: $HUB
source: { link: { from: ["CN=a.demo.org"] } }
script: transform.ts
ordering: { key: PID-3.1 }
destinations:
  lab: { ductus: { host: localhost, port: 7702, interface: $LAB, tls: { ca: sites-ca, certificate: us }, sign: true } }
EOF
cat >hub/interfaces/$HUB/transform.ts <<'EOF'
import type { Message } from "@ductus/sdk";

export function transform(msg: Message) {
  msg.set("MSH-5", "LAB");
  return msg;
}
EOF
lab_checks() { # on_failure
  cat >lab/interfaces/$LAB/interface.yaml <<EOF
name: $LAB
source:
  link:
    from: ["CN=hub.demo.org"]
    signed: { ca: sites-ca, origins: ["CN=a.demo.org"], on_failure: $1 }
ordering: { key: PID-3.1 }
destinations: { inbox: { file: { dir: $P/inbox } } }
EOF
}
site_a true
lab_checks refuse
for side in a hub lab; do
  (cd $side && "$BIN" validate >validate.txt 2>&1) || { cat $side/validate.txt; fail+=" validate-$side"; }
done

A="" B="" C=""
OPS="prov-demo-ops-$$"
cleanup() {
  for pid in $A $B $C; do kill -INT "$pid" 2>/dev/null || true; done
  for pid in $A $B $C; do while kill -0 "$pid" 2>/dev/null; do sleep 0.1; done; done
  forget_tokens "$OPS" || true
}
trap cleanup EXIT
wait_for() { # seconds condition
  local end=$((SECONDS + $1))
  until eval "$2"; do
    [ $SECONDS -ge $end ] && return 1
    sleep 0.3
  done
}
start() { # folder
  local seen
  seen=$(grep -c "started interfaces=" "$1/run.log" 2>/dev/null || true)
  (cd "$1" && exec "$BIN" run >>run.log 2>&1) &
  local pid=$!
  until [ "$(grep -c "started interfaces=" "$1/run.log" 2>/dev/null || true)" -gt "${seen:-0}" ]; do
    kill -0 $pid 2>/dev/null || { cat "$1/run.log" >&2; exit 1; }
    sleep 0.2
  done
  echo $pid
}
stop() { # pid
  kill -INT "$1"
  while kill -0 "$1" 2>/dev/null; do sleep 0.1; done
}
SINCE=$(q "SELECT now()")
C=$(start lab)
B=$(start hub)
A=$(start a)
TOKEN=$("$BIN" token create "$OPS" --role operator 2>/dev/null)
stored() { q "SELECT count(*) FROM messages WHERE interface = '$1' AND received_at >= '$SINCE'"; }
send() { "$BIN" gen --to 127.0.0.1:6753 --count "$1" --patients 5 --offset "$2" >>gen.log 2>&1 || fail+=" gen"; }
at_lab() { # the API's view of the lab's latest message, in msg.json
  local id
  id=$(q "SELECT id FROM messages WHERE interface = '$LAB' AND received_at >= '$SINCE' ORDER BY id DESC LIMIT 1")
  curl -sf -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:7792/api/v1/messages/$id" >msg.json || fail+=" message-api"
}

echo "== 200 messages: site A signs, the hub changes each and signs, the lab checks"
send 200 800000
wait_for 30 '[ "$(stored $LAB)" = 200 ]' || fail+=" stored($(stored $LAB) of 200)"
at_lab
python3 - msg.json <<'PY' || fail+=" not-proven"
import json, sys
s = json.load(open(sys.argv[1]))["link"]["signed"]
assert s["proven"] is True and not s.get("problem"), s
assert [(x["engine"], x["changed"]) for x in s["steps"]] == [("a.demo.org", False), ("hub.demo.org", True)], s
for x in s["steps"]:
    print(f"   {x['engine']} ({x['interface']}, message {x['id']}): {'changed it' if x['changed'] else 'sent it as it came'}")
print("   the lab: proven")
PY
kept=$(q "SELECT count(DISTINCT s->>'cert') FROM link_received r, json_array_elements(r.provenance::json) s WHERE r.received_at >= '$SINCE'")
[ "$kept" = 2 ] || fail+=" signers($kept)"

echo "== that message's payload changed in the lab's database: its page says so"
q "UPDATE messages SET payload = payload || ' '::bytea WHERE interface = '$LAB' AND received_at >= '$SINCE'" >/dev/null
at_lab
python3 - msg.json <<'PY' || fail+=" change-not-seen"
import json, sys
s = json.load(open(sys.argv[1]))["link"]["signed"]
assert s["proven"] is False and s["problem"] == "it isn't what `hub.demo.org` signed for", s
print("   the lab: not proven:", s["problem"])
PY

echo "== site A stops signing: the lab refuses what it can't trace to site A"
stop $A
site_a false
A=$(start a)
send 1 810000
refused() { q "SELECT coalesce(max(d.last_error), '') FROM deliveries d JOIN messages m ON m.id = d.message_id AND m.received_at = d.received_at WHERE m.interface = '$HUB' AND m.received_at >= '$SINCE' AND d.last_error IS NOT NULL"; }
wait_for 20 '[ -n "$(refused)" ]' || true
echo "   the hub: $(refused)"
case "$(refused)" in *"comes first from \`hub.demo.org\`, which \`signed.origins\` doesn't list"*) ;; *) fail+=" not-refused" ;; esac
[ "$(stored $LAB)" = 200 ] || fail+=" stored-though-refused"

echo "== the same with on_failure: warn: taken, said and counted"
stop $C
lab_checks warn
C=$(start lab)
send 1 820000
wait_for 30 '[ "$(stored $LAB)" = 201 ]' || fail+=" warn-not-taken($(stored $LAB))"
grep "isn't proven" lab/run.log | tail -1 | sed 's/^.*WARN /   the lab: /'
grep -q "isn't proven.*refused=false" lab/run.log || fail+=" not-logged"
curl -s -H "Authorization: Bearer $TOKEN" http://127.0.0.1:7792/api/v1/metrics | grep "^ductus_link_unproven_total.*$LAB.* 1$" >counted.txt || fail+=" not-counted"
sed 's/^/   /' counted.txt
grep " ERROR " a/run.log hub/run.log lab/run.log && fail+=" errors-in-the-log"

if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; tail -n 15 a/run.log hub/run.log lab/run.log; exit 1; fi
