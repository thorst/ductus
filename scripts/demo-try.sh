#!/usr/bin/env bash
# v0.7 demo (0.7.2.2): `ductus try` on a stored message. An engine receives an ADT; then, with the
# engine still running and nothing sent again:
#   1. `ductus try --message ID` reads it from the database: each destination decides as it did,
#      and says so beside what it recorded then;
#   2. the code changed (billing now drops patient updates): the same message, decided by the new
#      code, with the record beside it;
#   3. through the running engine's API (`--from`): a token with `payloads` reads it (the read is in
#      the engine's audit log); a token without is refused in words;
#   4. `--destination billing`: only billing's code runs;
#   5. nothing was sent: the receiver got the one message, once.
# 1.1.5, the same in the engine (`POST /interfaces/{name}/try`, the console's Try tab):
#   6. a pasted message and the stored one, through the folder's code as it is now; a token without
#      `payloads` refused; both tries in the audit log (`message.try`); the fixtures listed.
# Each destination's code is a file of its own (0.7.4.1).
# Each record names the code version that decided it (0.7.3.2): the same as the code tried at first
# (nothing said), another once the code changed (said under each `then:`, from the database and
# through the API alike).
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"
BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB
q() { psql -tA "$DB" -c "$1"; }
SUFFIX=$$
NAME=try-demo
fail=""

mkdir -p "$P/interfaces/adt"
printf 'api: { listen: 127.0.0.1:7796 }\n' >"$P/ductus.yaml"
cat >"$P/interfaces/adt/interface.yaml" <<EOF
name: $NAME
source: { mllp: { port: 6726 } }
destinations:
  lab:
    mllp: { host: 127.0.0.1, port: 6727 }
    script: lab.ts
    save_output: true
  billing:
    file: { dir: out }
    script: billing.ts
EOF
cat >"$P/interfaces/adt/lab.ts" <<'EOF'
import type { Message } from "@ductus/sdk";
export function transform(msg: Message) {
  msg.set("MSH-5", "LAB");
  return msg;
}
EOF
cat >"$P/interfaces/adt/billing.ts" <<'EOF'
import type { Message } from "@ductus/sdk";
export function transform(msg: Message) {
  return msg;
}
EOF
cd "$P"
"$BIN" sink --port 6727 >"$P/sink.log" 2>&1 &
SINK=$!
"$BIN" run >"$P/run.log" 2>&1 &
ENGINE=$!
cleanup() {
  kill -INT $ENGINE $SINK 2>/dev/null || true
  for t in "try-demo-reader-$SUFFIX" "try-demo-viewer-$SUFFIX"; do "$BIN" token revoke "$t" >/dev/null 2>&1 || true; done
}
trap cleanup EXIT
until grep "started interfaces=" "$P/run.log" >/dev/null 2>&1; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done
"$BIN" gen --to 127.0.0.1:6726 --count 1 >/dev/null
before=$(q "SELECT count(*) FROM messages WHERE interface = '$NAME' AND status = 1")
for _ in $(seq 1 50); do
  [ "$(q "SELECT count(*) FROM messages WHERE interface = '$NAME' AND status = 1")" -gt "$before" ] && break
  sleep 0.2
done
ID=$(q "SELECT max(id) FROM messages WHERE interface = '$NAME'")
echo "== the engine took message $ID; ductus try --message $ID (from the database)"
"$BIN" try interfaces/adt --message "$ID" | tee "$P/1.txt"

echo "== the code changed: billing drops patient updates (A08) now"
sed -i 's|^export function transform(msg: Message) {$|export function transform(msg: Message) {\n  if (msg.MSH[9][2] === "A08") return null;|' interfaces/adt/billing.ts
"$BIN" try interfaces/adt --message "$ID" | tee "$P/2.txt"

echo "== only billing's code (--destination billing)"
"$BIN" try interfaces/adt --message "$ID" --destination billing | tee "$P/5.txt"

echo "== through the engine's API (--from), with a token that may read payloads"
READER=$("$BIN" token create "try-demo-reader-$SUFFIX" --role viewer --permission payloads 2>/dev/null)
VIEWER=$("$BIN" token create "try-demo-viewer-$SUFFIX" --role viewer 2>/dev/null)
DUCTUS_API_TOKEN=$READER "$BIN" try interfaces/adt --message "$ID" --from http://127.0.0.1:7796 | tee "$P/3.txt"
echo "== and one that may not"
DUCTUS_API_TOKEN=$VIEWER "$BIN" try interfaces/adt --message "$ID" --from http://127.0.0.1:7796 >"$P/4.txt" 2>&1 || true
cat "$P/4.txt"

grep -q "^$NAME: message $ID, received " "$P/1.txt" || fail+=" header"
grep -q "^  lab: sent$" "$P/1.txt" || fail+=" lab-sent"
grep -q "^    then: sent, the same output$" "$P/1.txt" || fail+=" lab-same-output"
grep -q "^  billing: sent$" "$P/1.txt" || fail+=" billing-sent"
grep -q "^    then: sent (the same decision)$" "$P/1.txt" || fail+=" billing-same"
grep -q "^  billing: filtered$" "$P/2.txt" || fail+=" changed-filtered"
grep -q "^    then: sent$" "$P/2.txt" || fail+=" changed-then-sent"
grep -q "^$NAME: message $ID from http://127.0.0.1:7796, received " "$P/3.txt" || fail+=" api-header"
grep -q "^    then: sent, the same output$" "$P/3.txt" || fail+=" api-recorded"
grep -q "the token may not read payloads" "$P/4.txt" || fail+=" viewer-not-refused"
grep -q "^  billing: filtered$" "$P/5.txt" || fail+=" one-destination-billing"
grep "^  lab:" "$P/5.txt" >/dev/null && fail+=" one-destination-ran-lab"
OTHER='^          decided by code version [0-9a-f]\{12\}, not this one ([0-9a-f]\{12\})$'
grep -q "through the code as it is now (code version [0-9a-f]\{12\}); nothing sent$" "$P/1.txt" || fail+=" no-version"
grep "decided by code version" "$P/1.txt" >/dev/null && fail+=" same-code-said-other"
[ "$(grep -c "$OTHER" "$P/2.txt")" = 2 ] || fail+=" changed-code-not-said"
[ "$(grep -c "$OTHER" "$P/3.txt")" = 2 ] || fail+=" api-code-not-said"
[ "$(q "SELECT count(*) FROM audit_log WHERE action = 'message.payload.read' AND message_id = $ID AND actor_name = 'try-demo-reader-$SUFFIX'")" = 1 ] || fail+=" read-not-audited"

echo "== in the engine: POST /interfaces/$NAME/try (the console's Try tab)"
TRY=http://127.0.0.1:7796/api/v1/interfaces/$NAME/try
A08='MSH|^~\\&|EPIC|HOSP|LAB|HOSP|20261215080000||ADT^A08|T1|P|2.5\rPID|1||100001^^^MRN||JOHNSON^JAMES\r'
curl -sS -X POST -H "Authorization: Bearer $READER" -H "Content-Type: application/json" \
  -d "{\"payload\": \"$A08\"}" "$TRY" | tee "$P/6.json"; echo
curl -sS -X POST -H "Authorization: Bearer $READER" -H "Content-Type: application/json" \
  -d "{\"message\": $ID}" "$TRY" | tee "$P/7.json"; echo
curl -sS -X POST -H "Authorization: Bearer $VIEWER" -H "Content-Type: application/json" \
  -d "{\"message\": $ID}" "$TRY" | tee "$P/8.json"; echo
curl -sS -X POST -H "Authorization: Bearer $READER" -H "Content-Type: application/json" \
  -d "{\"message\": $ID, \"payload\": \"x\"}" "$TRY" >"$P/9.json"
curl -sS -H "Authorization: Bearer $VIEWER" "http://127.0.0.1:7796/api/v1/interfaces/$NAME/fixtures" >"$P/10.json"
# The pasted A08: lab sends it to LAB; billing (its file changed on disk above) drops it.
grep -q '"destination":"lab","decision":"sent","output":"MSH|^~\\\\&|EPIC|HOSP|LAB|' "$P/6.json" || fail+=" api-pasted-lab"
grep -q '"destination":"billing","decision":"filtered"' "$P/6.json" || fail+=" api-pasted-billing"
grep -q '"function":{"file":"billing.ts","name":"transform"}' "$P/6.json" || fail+=" api-function"
grep -q "\"message\":$ID," "$P/7.json" && grep -q '"then":{"status":"sent"' "$P/7.json" || fail+=" api-stored"
grep -q "doesn't have the \`payloads\` permission" "$P/8.json" || fail+=" api-viewer-not-refused"
grep -q "not both" "$P/9.json" || fail+=" api-both"
grep -q '^{"fixtures":\[\]}$' "$P/10.json" || fail+=" api-fixtures"
[ "$(q "SELECT count(*) FROM audit_log WHERE action = 'message.try' AND actor_name = 'try-demo-reader-$SUFFIX'")" = 2 ] || fail+=" try-not-audited"
[ "$(q "SELECT count(*) FROM audit_log WHERE action = 'message.try' AND message_id = $ID")" = 1 ] || fail+=" try-stored-not-audited"
kill -INT $SINK && wait $SINK 2>/dev/null || true
grep -q "final: received 1 | unique 1 " "$P/sink.log" || fail+=" sent-again($(tail -1 "$P/sink.log"))"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; tail -20 "$P/run.log"; exit 1; fi
