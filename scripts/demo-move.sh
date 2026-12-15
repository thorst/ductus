#!/usr/bin/env bash
# 1.1.8 demo: moving an engine to a new database without its messages (`ductus export` / `import`).
#   1. An engine runs on database A: a person with a password, a token, a destination paused with
#      a reason, a patient's key paused, ten messages delivered (their MSH-10s kept for dedupe).
#   2. One more message for the paused patient is held: `ductus export` refuses and names it;
#      `--leave-messages` exports anyway. The file is sealed: no patient id or name in it.
#   3. `ductus import --check` reads it whole without a database; a file cut short is refused.
#   4. `ductus import` into new database B; a second import into B is refused.
#   5. The engine starts on B: the person signs in with their password, the token works, the
#      destination is still paused with its reason, the key pause is there, the ten messages sent
#      again are found as repeats (dedupe), and the audit log has the export and the import.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
ADMIN=$DUCTUS_DATABASE_URL
A=ductus_move_a_$$
B=ductus_move_b_$$
url_of() { sed -E "s#/[^/?]*(\?|$)#/$1\1#" <<<"$ADMIN"; }
DB_A=$(url_of $A)
DB_B=$(url_of $B)
P=$(mktemp -d)
I=move-adt
PASSWORD="correct horse battery $$"
export DUCTUS_API_URL=http://127.0.0.1:7797
fail=""
ENGINE=""

PGTZ=UTC psql "$ADMIN" -qc "CREATE DATABASE $A" -c "CREATE DATABASE $B"
cleanup() {
  [ -n "$ENGINE" ] && { kill -INT $ENGINE 2>/dev/null || true; while kill -0 $ENGINE 2>/dev/null; do sleep 0.2; done; }
  PGTZ=UTC psql "$ADMIN" -qc "DROP DATABASE IF EXISTS $A WITH (FORCE)" -c "DROP DATABASE IF EXISTS $B WITH (FORCE)" || true
}
trap cleanup EXIT

mkdir -p "$P/interfaces/$I"
printf 'api: { listen: 127.0.0.1:7797 }\n' >"$P/ductus.yaml"
cat >"$P/interfaces/$I/interface.yaml" <<EOF
name: $I
source: { mllp: { port: 6728 } }
ordering: { key: PID-3.1 }
dedupe: { keys: [MSH-10] }
destinations:
  chart: { file: { dir: out/chart } }
  lab: { file: { dir: out/lab } }
EOF
cd "$P"
export DUCTUS_SECRET_KEY=$("$BIN" secret init 2>/dev/null)
"$BIN" validate >/dev/null || { "$BIN" validate; echo "FAIL: validation"; exit 1; }

start() { # DATABASE_URL LOG
  DUCTUS_DATABASE_URL=$1 "$BIN" run >"$2" 2>&1 &
  ENGINE=$!
  until grep "started interfaces=" "$2" >/dev/null; do kill -0 $ENGINE || { cat "$2"; exit 1; }; sleep 0.2; done
}
stop() { # a clean stop (a drain wouldn't end: the held message waits for its key)
  kill -INT $ENGINE
  while kill -0 $ENGINE 2>/dev/null; do sleep 0.2; done
  ENGINE=""
}
api() { curl -s -H "Authorization: Bearer $DUCTUS_API_TOKEN" "$DUCTUS_API_URL/api/v1$1"; }
signin() {
  curl -s -o /dev/null -w '%{http_code}' -H 'X-Ductus: 1' -H 'Content-Type: application/json' \
    -d "{\"username\": \"test-user-move\", \"password\": \"$1\"}" "$DUCTUS_API_URL/api/v1/session" || true
}

echo "== 1. an engine on database A: a person, a token, ten messages, a destination and a patient paused"
export DUCTUS_DATABASE_URL=$DB_A
start "$DB_A" "$P/a.log"
echo "$PASSWORD" | "$BIN" user create test-user-move --role operator --password-stdin >/dev/null
export DUCTUS_API_TOKEN=$("$BIN" token create move-ops --role admin --permission payloads --permission audit 2>/dev/null)
"$BIN" gen --to 127.0.0.1:6728 --count 10 --patients 5 | tail -1 | sed 's/^/   /'
for _ in $(seq 50); do [ "$(find interfaces/$I/out/lab -type f 2>/dev/null | wc -l)" -ge 10 ] && break; sleep 0.2; done
"$BIN" pause $I chart --reason "chart system upgrade tonight" | sed 's/^/   /'
"$BIN" pause $I lab --key 100020 --reason "merging MRN 100020 at the lab" | sed 's/^/   /'
[ "$(find interfaces/$I/out/lab -type f | wc -l)" -ge 10 ] || fail+=" sent"

echo "== 2. a message for the paused patient waits: export refuses, then leaves it"
"$BIN" gen --to 127.0.0.1:6728 --count 1 --patients 1 --offset 20 | tail -1 | sed 's/^/   /'
for _ in $(seq 50); do [ "$(psql -tA "$DB_A" -c 'SELECT count(*) FROM paused_deliveries')" -ge 1 ] && break; sleep 0.2; done
stop
refused=$("$BIN" export --out move.dex 2>&1 || true)
echo "$refused" | sed 's/^/   /'
grep -q "move-adt → lab: 1 held by a key pause" <<<"$refused" && [ ! -e move.dex ] || fail+=" refused"
"$BIN" export --out move.dex --leave-messages 2>&1 | sed 's/^/   /'
head -1 move.dex | grep -q '"ductus_export":1' || fail+=" header"
gzip -dc <(tail -c +$(($(head -1 move.dex | wc -c) + 1)) move.dex) >/dev/null 2>&1 && fail+=" not-sealed"
for plain in 100020 test-user-move "chart system upgrade"; do grep -aq "$plain" move.dex && fail+=" plain:$plain"; done

echo "== 3. the file read whole without a database; a cut one refused"
"$BIN" import --check move.dex | sed 's/^/   /'
head -c $(($(stat -c %s move.dex) - 100)) move.dex >cut.dex
cut=$("$BIN" import --check cut.dex 2>&1 || true)
echo "   cut: $cut"
grep -q "cut short" <<<"$cut" || fail+=" cut"

echo "== 4. into new database B; a second import refused"
export DUCTUS_DATABASE_URL=$DB_B
"$BIN" import move.dex | sed 's/^/   /'
again=$("$BIN" import move.dex 2>&1 || true)
echo "   again: $again"
grep -q "An import goes into a new database" <<<"$again" || fail+=" again"

echo "== 5. the engine on B"
rm -rf interfaces/$I/out
start "$DB_B" "$P/b.log"
code=$(signin "$PASSWORD")
echo "   the person signs in: $code"
[ "$code" = 200 ] || fail+=" signin"
me=$(api /tokens)
grep -q move-ops <<<"$me" || fail+=" token"
status=$("$BIN" status 2>&1)
grep -E "chart.*paused" <<<"$status" | head -1 | sed 's/^/   /'
grep -q "chart system upgrade tonight" <(api "/interfaces/$I") || fail+=" pause"
grep -q 100020 <(api "/interfaces/$I/destinations/lab/keys") || fail+=" key-pause"
"$BIN" gen --to 127.0.0.1:6728 --count 10 --patients 5 | tail -1 | sed 's/^/   /'
sleep 1
dups=$(psql -tA "$DB_B" -c "SELECT count(*) FROM messages WHERE status = 4")
echo "   the ten sent again: $dups found as repeats"
[ "$dups" = 10 ] || fail+=" dedupe"
audit=$(api "/audit?limit=50")
for action in engine.export engine.import destination.pause_key; do
  grep -q "\"action\":\"$action\"" <<<"$audit" || fail+=" audit:$action"
done
echo "   audit: engine.export, engine.import, and A's own entries"

if [ -z "$fail" ]; then echo "PASS"; else echo "FAIL:$fail"; echo "logs: $P/a.log $P/b.log"; exit 1; fi
