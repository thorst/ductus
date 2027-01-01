#!/usr/bin/env bash
# Every long list at a thousand interfaces and users (0.8.7.4): an engine with COUNT MLLP
# interfaces (owners, vendors, a documentation field, alerts) and USERS accounts, PAUSED of them
# paused with WARM messages waiting (something for the hotspots, alerts and the overview), on a
# database of its own. It times SCRAPES requests of each list's first page (min / median / p95 /
# max, its size), the `limit=0` count, `/events` (the first update, then what it sends a minute
# while messages flow), then a browser's first visit of each page and axe in every theme
# (ui/bench/pages.bench.ts). BIN may be an older build: its lists come whole (no paging), so the
# same requests show what paging changed.
#
#   bash scripts/bench-pages.sh                 # COUNT=1001 USERS=1000 SCRAPES=20
#   SHARED=1 bash scripts/bench-pages.sh        # every interface also runs code: a shared file and
#                                               # one of twenty APIs (what /assets reads)
#   BROWSER=0 bash scripts/bench-pages.sh       # the API alone
#   BIN=~/old/ductus bash scripts/bench-pages.sh
#
# Needs Node and the UI's packages (cd ui && npm ci) and Playwright's Chromium for the browser part.
# The pages are the binary's own (ui/dist, embedded at build): after a UI change, `npm run build`
# in ui/ before `cargo build` (check.sh does both), or the browser times yesterday's pages.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
UI=$(realpath "$(dirname "$0")/../ui")
COUNT=${COUNT:-1001}
USERS=${USERS:-1000}
PAUSED=${PAUSED:-10}
WARM=${WARM:-100}
SCRAPES=${SCRAPES:-20}
EVENTS_FOR=${EVENTS_FOR:-60}
BROWSER=${BROWSER:-1}
WORK=$(mktemp -d)
P=$WORK/project
DB=bench_pages_$$
URL=${DUCTUS_DATABASE_URL%/*}/$DB
BASE=27000
API=7764
ADMIN_DB=$DUCTUS_DATABASE_URL

echo "== a project with $COUNT interfaces (in $P)"
mkdir -p "$P/environments"
printf 'variables: {}\nconsole: warn\n' >"$P/environments/prod.yaml"
cat >"$P/ductus.yaml" <<EOF
api: { listen: 127.0.0.1:$API }
alerts:
  channels:
    nowhere: { webhook: { url: "http://127.0.0.1:9/alerts" } }
  rules:
    - { when: [stalled, stopped], severity: critical, to: [nowhere] }
EOF
cat >"$P/docs-schema.yaml" <<'EOF'
fields:
  data_classification: { type: enum, values: [PHI, Internal, Public], required: true, label: Data classification }
EOF
if [ "${SHARED:-0}" = 1 ]; then
  mkdir -p "$P/lib"
  printf 'export const code = (c: string) => c.trim().toUpperCase();\n' >"$P/lib/codes.ts"
  {
    echo "apis:"
    for v in $(seq 0 19); do
      printf '  vendor-%d: { url: "https://127.0.0.1:9/v%d", vendor: "Vendor %d", owner: "Team %d" }\n' "$v" "$v" "$v" "$v"
    done
  } >"$P/resources.yaml"
fi
classes=(PHI Internal Public)
for i in $(seq 0 $((COUNT - 1))); do
  n=$(printf 'v-%04d' "$i")
  mkdir -p "$P/interfaces/$n"
  # Owners: 50 teams, and every tenth one a person with an account (Person 0000 …).
  owner="Team $((i % 50))"
  [ $((i % 10)) = 0 ] && owner=$(printf 'Person %04d' $((i / 10)))
  # One in seven lacks its documentation field (the Documentation page's gaps).
  custom=""
  [ $((i % 7)) = 0 ] || custom="custom: { data_classification: ${classes[$((i % 3))]} }"$'\n'
  printf 'name: %s\nsource: { mllp: { host: 127.0.0.1, port: %d } }\nabout: { description: "Feed %d to its archive", owner: "%s", from: { vendor: "Vendor %d" } }\n%sdestinations: { archive: { file: { dir: out/%s } } }\n' \
    "$n" $((BASE + i)) "$i" "$owner" $((i % 20)) "$custom" "$n" >"$P/interfaces/$n/interface.yaml"
  [ "${SHARED:-0}" = 1 ] || continue
  echo "script: transform.ts" >>"$P/interfaces/$n/interface.yaml"
  cat >"$P/interfaces/$n/transform.ts" <<EOF
import { api, type Message } from "@ductus/sdk";
import { code } from "../../lib/codes.ts";
export async function transform(msg: Message) {
  if (code(msg.get("PV1-2") ?? "") === "NEVER") await api("vendor-$((i % 20))").get("/x");
  return msg;
}
EOF
done

PGTZ=UTC psql "$ADMIN_DB" -qc "CREATE DATABASE $DB"
export DUCTUS_DATABASE_URL=$URL
cleanup() {
  set +e
  pkill -INT -f "ductus run --root $P"
  sleep 2
  PGTZ=UTC psql "$ADMIN_DB" -qc "DROP DATABASE IF EXISTS $DB WITH (FORCE)"
  [ "${KEEP:-0}" = 1 ] && echo "kept: $WORK" || rm -rf "$WORK"
}
trap cleanup EXIT

LOG=$WORK/engine.log
started=$(date +%s.%N)
"$BIN" run --root "$P" --env prod --threads 4 >"$LOG" 2>&1 &
ENGINE=$!
until grep "started interfaces=" "$LOG" >/dev/null 2>&1; do
  kill -0 $ENGINE 2>/dev/null || { echo "FAIL: the engine ended:"; tail -5 "$LOG"; exit 1; }
  sleep 0.2
done
echo "   started in $(awk "BEGIN { printf \"%.1f\", $(date +%s.%N) - $started }") s"

echo "== $USERS accounts (one made by the CLI, the rest copies of it in SQL: a password hash each is the CLI's minute, not the lists')"
"$BIN" user create test-user-bench-0000 --display-name "Person 0000" --email p0000@example.org \
  --password-stdin <<<"correct horse staple" >/dev/null
psql -q "$URL" -c "INSERT INTO users (username, display_name, email, role, permissions, source, password_hash)
  SELECT format('test-user-bench-%s', lpad(g::text, 4, '0')), format('Person %s', lpad(g::text, 4, '0')),
         format('p%s@example.org', lpad(g::text, 4, '0')), role, permissions, source, password_hash
  FROM users, generate_series(1, $((USERS - 1))) g WHERE username = 'test-user-bench-0000'"
TOKEN=$("$BIN" token create bench-pages-admin --role admin 2>/dev/null | head -1)
for i in $(seq 1 20); do "$BIN" token create "bench-pages-$i" --role viewer >/dev/null 2>&1; done
export DUCTUS_API_URL=http://127.0.0.1:$API DUCTUS_API_TOKEN=$TOKEN

echo "== $PAUSED interfaces paused with $WARM messages each waiting"
for i in $(seq 0 $((PAUSED - 1))); do
  n=$(printf 'v-%04d' "$i")
  "$BIN" pause "$n" --reason "bench: waiting on purpose" >/dev/null
  timeout 60 "$BIN" gen --to "127.0.0.1:$((BASE + i))" --count "$WARM" --connections 1 --offset $((i * 100000)) >/dev/null
done
memory() { awk '/^VmRSS/ { printf "%.0f MB", $2 / 1024 }' "/proc/$ENGINE/status"; }
echo "   engine: $(memory)"

get() { curl -sf -o "$WORK/body" -w '%{time_total}\n' -H "Authorization: Bearer $TOKEN" "http://127.0.0.1:$API/api/v1$1"; }
times() {
  local all=()
  get "$1" >/dev/null || { echo "FAIL: GET $1"; return 1; }
  for _ in $(seq 1 "$SCRAPES"); do all+=($(get "$1" | awk '{ printf "%.1f", $1 * 1000 }')); done
  printf '%s\n' "${all[@]}" | sort -n | awk '{ a[NR] = $1 } END { printf "%6s / %6s / %6s / %6s ms", a[1], a[int((NR + 1) / 2)], a[int(NR * 0.95 + 0.5)], a[NR] }'
  printf '  %6s KB\n' "$(awk "BEGIN { printf \"%.1f\", $(wc -c <"$WORK/body") / 1024 }")"
}
echo "== each list's first page, $SCRAPES requests: min / median / p95 / max, size"
for path in /interfaces "/interfaces?limit=0" "/interfaces?q=feed+12" /users "/users?q=person+09" /tokens \
  /owners /owners/people "/owners/people?q=person+0" /alerts "/alerts?open=true&limit=5" /certificates /docs \
  "/impact?vendor=Vendor%203" /retention /deployments /hotspots /ports /ports/outbound \
  /assets "/find?q=vendor" "/find?q=mllp" "/find?q=nowhere" ${SHARED:+"/assets/detail?kind=code&name=lib/codes.ts"}; do
  printf '   %-30s %s\n' "$path" "$(times "$path")"
done
echo "   /interfaces?limit=0 says:"
get "/interfaces?limit=0" >/dev/null
sed 's/^/     /' "$WORK/body"
echo
echo "== the CLI's long answers, cut short with --limit (the docs' transcripts)"
(cd "$P" && "$BIN" owners --env prod --limit 5 && "$BIN" impact --env prod --vendor "Vendor 3" --limit 5) 2>&1 |
  sed 's/^/   /' || true

echo "== /events: the first update, then $EVENTS_FOR s while 10 interfaces each take a message a second"
cat >"$WORK/events.py" <<'EOF'
import sys, time, urllib.request

url, token, seconds = sys.argv[1], sys.argv[2], float(sys.argv[3])
start = time.monotonic()
req = urllib.request.Request(url, headers={"Authorization": f"Bearer {token}"})
with urllib.request.urlopen(req) as r:
    events, size, first, buf = 0, 0, None, b""
    while time.monotonic() - start < seconds:
        line = r.readline()
        if not line:
            break
        size += len(line)
        if line.strip() == b"" and buf:
            events += 1
            if first is None:
                first = (time.monotonic() - start, size)
            buf = b""
        elif line.startswith(b"data:"):
            buf += line
print(f"   first update: {first[0] * 1000:.0f} ms, {first[1] / 1024:.1f} KB")
print(f"   then: {events - 1} updates, {(size - first[1]) / 1024:.0f} KB in {seconds:.0f} s, "
      f"{(size - first[1]) / 1024 / seconds * 60:.0f} KB a minute to each open page")
EOF
senders=()
for i in $(seq $PAUSED $((PAUSED + 9))); do
  timeout $((EVENTS_FOR + 30)) "$BIN" gen --to "127.0.0.1:$((BASE + i))" --count "$EVENTS_FOR" --rate 1 --connections 1 \
    --offset $((i * 100000)) >/dev/null 2>&1 &
  senders+=($!)
done
python3 "$WORK/events.py" "http://127.0.0.1:$API/api/v1/events" "$TOKEN" "$EVENTS_FOR"
for s in "${senders[@]}"; do kill "$s" 2>/dev/null || true; done
echo "   engine: $(memory)"

if [ "$BROWSER" = 1 ]; then
  echo "== the browser (Playwright)"
  cd "$UI"
  DUCTUS_URL=http://127.0.0.1:$API DUCTUS_ADMIN_TOKEN=$TOKEN \
    npx playwright test --config playwright.bench.config.ts --reporter=line || { echo "FAIL: the browser's checks"; exit 1; }
fi
echo "   engine: $(memory) at the end"
echo PASS
