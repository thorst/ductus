#!/usr/bin/env bash
# The canary (0.9.5): no patient data outside the message store.
#   1. A message whose patient is named ZZCANARY fails in every way that has an error text: code
#      that throws, quarantines and kills with the name, a database that quotes it, a call with it in
#      the URL, receivers that answer AR, AE, HTTP 400 and 503 with it, a key function, a
#      respond-mode interface, a message that isn't HL7.
#   2. Someone with the `payloads` permission reads each text in full (so the canary was there to
#      leak). Then everything else is searched for it: the engine's log, the API as a person
#      without that permission, metrics, live updates, alert mail and webhooks, and the tables
#      monitoring, alerts and the audit log keep. One hit fails the demo.
#   3. `ductus console <interface> debug`: that interface's lines and errors are logged in full, no
#      other's; it needs `payloads`, is audited, and ends.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
P=$(mktemp -d)
export DUCTUS_API_URL=http://127.0.0.1:7787
psql -q "$DB" -c "TRUNCATE messages, deliveries, dedupe_keys"
psql -q "$DB" -c "DELETE FROM alert_events WHERE key LIKE '%canary-%'" -c "DELETE FROM alert_state WHERE key LIKE '%canary-%'"
q() { psql -tA "$DB" -c "$1"; }
fail=""

mkdir -p "$P/interfaces/canary-in" "$P/interfaces/canary-key" "$P/interfaces/canary-ask" "$P/environments"
cat >"$P/ductus.yaml" <<'EOF'
api: { listen: 127.0.0.1:7787 }
alerts:
  smtp: { host: 127.0.0.1, port: 2527, tls: none, from: ductus@hospital.example }
  channels:
    oncall: { email: [interfaces-oncall@hospital.example] }
    chat: { webhook: { url: "http://127.0.0.1:8086/chat" } }
  rules:
    - { when: [error, stalled], severity: critical, to: [oncall, chat] }
EOF
# As production has it: console.log stays out.
printf 'console: warn\n' >"$P/environments/dev.yaml"
python3 - "$DB" >"$P/resources.yaml" <<'EOF'
import json, sys, urllib.parse
u = urllib.parse.urlparse(sys.argv[1])
db = dict(host=u.hostname, port=u.port or 5432, database=u.path.strip("/"), user=u.username,
          password=urllib.parse.unquote(u.password or ""), max_connections=2)
print(json.dumps({"databases": {"adt_db": {"postgres": db}}}))
EOF
cat >"$P/interfaces/canary-in/interface.yaml" <<'EOF'
name: canary-in
source: { mllp: { port: 6716 } }
script: route.ts
ordering: { key: PID-3.1 }
destinations:
  throws: { transform: throws, file: { dir: out } }
  quarantines: { transform: quarantines, file: { dir: out } }
  kills: { transform: kills, file: { dir: out } }
  database: { transform: database, file: { dir: out } }
  calls: { transform: calls, file: { dir: out } }
  ar: { transform: pass, mllp: { host: 127.0.0.1, port: 6717 } }
  ae: { transform: pass, mllp: { host: 127.0.0.1, port: 6718 } }
  http400: { transform: pass, http: { url: "http://127.0.0.1:8087/400" } }
  http503: { transform: pass, http: { url: "http://127.0.0.1:8087/503" } }
EOF
cat >"$P/interfaces/canary-in/route.ts" <<'EOF'
import { db, fetch, kill, quarantine, type Message } from "@ductus/sdk";
const name = (msg: Message) => msg.get("PID-5.1");
export function throws(msg: Message): Message {
  throw new TypeError(`no bed for ${name(msg)}\n    at bed (file:///${name(msg)}.ts:1:1)`);
}
export function quarantines(msg: Message): Message {
  throw quarantine(`unknown patient ${name(msg)}`);
}
export function kills(msg: Message) {
  return kill(`test patient ${name(msg)}`);
}
export async function database(msg: Message) {
  await db("adt_db").query("SELECT $1::text::int AS mrn", [msg.get("PID-3.1")]);
  return msg;
}
export async function calls(msg: Message) {
  await fetch(`http://127.0.0.1:1/patients/${name(msg)}`);
  return msg;
}
export function pass(msg: Message) {
  console.log(`passing ${name(msg)}`);
  return msg;
}
EOF
cat >"$P/interfaces/canary-key/interface.yaml" <<'EOF'
name: canary-key
source: { mllp: { port: 6719 } }
ordering: { key: { script: key.ts } }
destinations: { files: { file: { dir: out } } }
EOF
cat >"$P/interfaces/canary-key/key.ts" <<'EOF'
import type { Message } from "@ductus/sdk";
export function key(msg: Message): string {
  throw new Error(`no key for ${msg.get("PID-5.1")}`);
}
EOF
cat >"$P/interfaces/canary-ask/interface.yaml" <<'EOF'
name: canary-ask
source: { http: { port: 8088, path: "/patients/{name}", method: GET, mode: respond } }
format: json
script: transform.ts
EOF
cat >"$P/interfaces/canary-ask/transform.ts" <<'EOF'
import type { HttpRequest } from "@ductus/sdk";
export function transform(request: HttpRequest): unknown {
  throw new Error(`can't look up ${request.params.name}`);
}
EOF
# Receivers that quote the patient back.
cat >"$P/receivers.py" <<'EOF'
import http.server, socketserver, threading

def mllp(port, code):
    class Handler(socketserver.StreamRequestHandler):
        def handle(self):
            buffer = b""
            while data := self.request.recv(65536):
                buffer += data
                while b"\x1c\r" in buffer:
                    _, buffer = buffer.split(b"\x1c\r", 1)
                    self.request.sendall(b"\x0bMSH|^~\\&|R|R|S|S|20261206||ACK|1|P|2.5\rMSA|" + code + b"|1|no patient ZZCANARY\r\x1c\r")
    socketserver.ThreadingTCPServer.allow_reuse_address = True
    server = socketserver.ThreadingTCPServer(("127.0.0.1", port), Handler)
    server.daemon_threads = True
    threading.Thread(target=server.serve_forever, daemon=True).start()

class Web(http.server.BaseHTTPRequestHandler):
    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length", 0)))
        self.send_response(int(self.path[1:]))
        self.end_headers()
        self.wfile.write(b"no patient ZZCANARY")
    def log_message(self, *_):
        pass

mllp(6717, b"AR")
mllp(6718, b"AE")
print("ready", flush=True)
http.server.ThreadingHTTPServer(("127.0.0.1", 8087), Web).serve_forever()
EOF
cd "$P"

pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill -INT "$pid" 2>/dev/null || true; done
  kill "$RECEIVERS" 2>/dev/null || true
  forget_tokens "canary-reader-$$" "canary-viewer-$$" "canary-ops-$$" || true
}
python3 receivers.py >receivers.log 2>&1 &
RECEIVERS=$!
trap cleanup EXIT
"$BIN" sink --smtp 2527 --dir "$P/mail" >"$P/mail.log" 2>&1 &
pids+=($!)
"$BIN" sink --http 8086 --dir "$P/hook" >"$P/hook.log" 2>&1 &
pids+=($!)
wait_for() { # seconds condition
  local end=$((SECONDS + $1))
  until eval "$2"; do
    [ $SECONDS -ge $end ] && return 1
    sleep 0.5
  done
}
wait_for 10 'grep ready receivers.log >/dev/null' || { cat receivers.log; exit 1; }
"$BIN" run >"$P/run.log" 2>&1 &
ENGINE=$!
pids+=("$ENGINE")
until grep "started interfaces=" "$P/run.log" >/dev/null 2>&1; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done
READER=$("$BIN" token create "canary-reader-$$" --role operator --permission payloads 2>/dev/null)
OPS=$("$BIN" token create "canary-ops-$$" --role operator 2>/dev/null)
VIEWER=$("$BIN" token create "canary-viewer-$$" --role viewer 2>/dev/null)
get() { curl -s -m "${3:-20}" -H "Authorization: Bearer $1" "$DUCTUS_API_URL/api/v1$2" || true; }

send() { # port text
  python3 - "$1" "$2" <<'EOF'
import socket, sys
s = socket.create_connection(("127.0.0.1", int(sys.argv[1])), 5)
s.sendall(b"\x0b" + sys.argv[2].encode().decode("unicode_escape").encode() + b"\x1c\r")
s.recv(65536)
EOF
}
ADT='MSH|^~\\\\&|EPIC|HOSP|LAB|HOSP|20261206||ADT^A08|1001|P|2.5\rPID|1||ZZCANARY7^^^MR||ZZCANARY^JOHN\r'

echo "== a patient named ZZCANARY fails in every way"
send 6716 "$ADT"
send 6719 "$ADT"
send 6716 'ZZCANARY is not HL7'
answer=$(curl -s "http://127.0.0.1:8088/patients/ZZCANARY")
[ "$answer" = '{"error":"internal error"}' ] || fail+=" respond($answer)"
wait_for 30 '[ "$(q "SELECT count(*) FROM deliveries WHERE last_error LIKE '"'%ZZCANARY%'"'")" = 10 ]' || fail+=" not-every-way($(q "SELECT count(*) FROM deliveries WHERE last_error LIKE '%ZZCANARY%'"))"
echo "   waiting for the alerts (mail and webhook)..."
wait_for 120 '[ "$(grep -c "^mail " mail.log)" -ge 5 ] && grep "POST /chat" hook.log >/dev/null' || fail+=" no-alerts"
sleep 12 # monitoring saves its state

ID=$(q "SELECT id FROM messages WHERE interface = 'canary-in' ORDER BY id LIMIT 1")
echo "== with the payloads permission: each text in full"
get "$READER" "/messages/$ID" | python3 -c '
import json, sys
hits = 0
for d in json.load(sys.stdin)["deliveries"]:
    print("   {:12} {}".format(d["destination"], (d["last_error"] or "").splitlines()[0]))
    hits += "ZZCANARY" in (d["last_error"] or "")
sys.exit(hits != 9)' || fail+=" reader-sees"

echo "== without it: nothing, anywhere"
mkdir -p seen
for path in /engine /interfaces /interfaces/canary-in /interfaces/canary-key /interfaces/canary-in/history \
  /interfaces/canary-in/messages /interfaces/canary-key/messages "/messages/$ID" /quarantine /hotspots /alerts /metrics; do
  get "$VIEWER" "$path" >"seen/api$(tr / _ <<<"$path")"
done
for id in $(q "SELECT id FROM alert_state WHERE key LIKE '%canary-%'"); do get "$VIEWER" "/alerts/$id" >"seen/api_alert_$id"; done
get "$VIEWER" /events 4 >seen/api_events
DUCTUS_API_TOKEN=$VIEWER "$BIN" status >seen/cli-status 2>&1 || true
DUCTUS_API_TOKEN=$VIEWER "$BIN" hotspots >seen/cli-hotspots 2>&1 || true
for table in alert_state alert_events alert_deliveries destination_activity audit_log; do
  q "SELECT t FROM $table t" >"seen/table-$table"
done
cp run.log seen/engine-log
cp -r mail mail.log hook hook.log seen/
for f in api_quarantine api_hotspots api_metrics api_events table-alert_events engine-log mail.log hook.log; do
  [ -s "seen/$f" ] || fail+=" nothing-in-$f"
done
grep "hidden (needs the payloads permission)" seen/api_quarantine >/dev/null || fail+=" not-said-hidden"
if grep -rilE 'ZZCANARY' seen >hits; then
  fail+=" LEAK"
  while read -r f; do echo "   LEAK in $f: $(grep -ioE '.{0,80}ZZCANARY.{0,40}' "$f" | head -3)"; done <hits
else
  echo "   searched $(find seen -type f | wc -l) outputs: no hit"
fi
grep -E "quarantined|retrying|answering|key function|unparseable" run.log | sed -E 's/^[^ ]+ +/   | /' | cut -c1-210 | head -12 || true
grep "error=transform failed: TypeError at interfaces/canary-in/route.ts:4:" run.log >/dev/null || fail+=" log-says-where"

echo "== ductus console canary-in debug: its lines in full, for a while"
if DUCTUS_API_TOKEN=$OPS "$BIN" console canary-in debug >refused.log 2>&1; then fail+=" console-without-payloads"; fi
grep "payloads" refused.log >/dev/null || fail+=" console-refusal"
export DUCTUS_API_TOKEN=$READER
"$BIN" console canary-in debug --for 5m --reason "INC0042" | sed 's/^/   /'
"$BIN" status | grep -A1 '^canary-in' | sed 's/^/   /'
"$BIN" status | grep "! console *debug until" >/dev/null || fail+=" status-says"
send 6716 "${ADT/1001/1002}"
send 6719 "${ADT/1001/1002}"
# The same key waits behind the first message at destinations that retry: the quarantining ones log it.
wait_for 20 'grep "INFO script: passing ZZCANARY" run.log >/dev/null && grep "unknown patient ZZCANARY" run.log >/dev/null' || fail+=" console-debug"
sleep 1
grep "no key for ZZCANARY" run.log >/dev/null && fail+=" another-interface-logged"
"$BIN" console canary-in --end | sed 's/^/   /'
# A retry under way may be writing its line.
sleep 2
before=$(grep -c ZZCANARY run.log)
send 6716 "${ADT/1001/1003}"
sleep 3
[ "$(grep -c ZZCANARY run.log)" = "$before" ] || fail+=" console-went-on"
logged=$(q "SELECT string_agg(action, ',' ORDER BY id) FROM audit_log WHERE actor_name = 'canary-reader-$$' AND action LIKE 'interface.%'")
[ "$logged" = "interface.console,interface.console_end" ] || fail+=" audit($logged)"

echo "   engine log: $P/run.log"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; exit 1; fi
