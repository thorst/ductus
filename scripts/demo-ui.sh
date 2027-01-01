#!/usr/bin/env bash
# v0.5 demo: the web UI, embedded in the engine, driven by a real browser (Playwright) against
# a real engine and database. Three interfaces give it something to show:
#   adt     two destinations: `lab` (nobody listens: stalled, last error shown) and `archive`
#           (files, all sent)
#   orders  its code quarantines one patient's messages ("unknown patient 100003")
#   billing its only destination is paused, with a reason; configured to keep 1w while 7w is
#           applied, so the shorter window waits for a confirmation
# The browser signs in with a token (wrong one first), finds what needs attention, filters the
# interfaces, reads a destination's state, follows a behind destination to its hotspots, opens a
# quarantined message and its HL7 fields, lists the quarantine, looks up a vendor's impact,
# previews moving an owner's interfaces (a patch), reads retention, drain and the API reference
# (loaded only when opened), checks accessibility (axe) in every theme, and signs out. Then, as
# an operator, it corrects a quarantined message (an edited copy), resends from the quarantine
# screen, pauses and resumes a destination, confirms the shorter retention, runs the connection
# checks, and drains and resumes the engine; as an admin, it creates a token (its secret works),
# then revokes it (it doesn't). Alerts: the open ones (orders' quarantine, the lab's stall) are
# acknowledged and silenced, a channel is tested (one works, one can't be reached), and a viewer
# only looks. Certificates (`cert-server`, an example): five TLS servers whose certificates end in
# 40, 20, 10 and 3 days and two days ago, and one that can't be reached, in the Connections table
# and the Overview card; ours: orders listens over TLS and takes only senders with a client
# certificate (`gen --tls` presents one), shown on its page, in the "Ours" group and the Ports card. The directory (a throwaway OpenLDAP, scripts/dev/slapd.sh): a directory
# person signs in, their account and the Users page show what the directory decides, read-only.
# Owners: that person owns adt's archive, so their Interfaces page opens on "Mine", and the Owners
# page says which owners are people with an account and which reach nobody; another directory
# person owns a resource and never signs in: the engine made her account ("Never signed in").
# Screenshots: ui/test-results/.
#
# Needs Node and the UI's packages (cd ui && npm ci), Playwright's Chromium
# (npx playwright install --with-deps chromium), and slapd (apt-get install slapd).
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
UI=$(realpath "$(dirname "$0")/../ui")
CERTS=${CERT_SERVER:-$(dirname "$BIN")/examples/cert-server}
if [ ! -x "$CERTS" ]; then
  (cd "$(dirname "${BASH_SOURCE[0]}")/.." && cargo build --release -q -p ductus-runtime --example cert-server)
fi
DB=$DUCTUS_DATABASE_URL
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB
export DUCTUS_API_URL=http://127.0.0.1:7794
psql -q "$DB" -c "TRUNCATE messages, deliveries, dedupe_keys"

code=$(curl -s -o /dev/null -w '%{http_code}' "$DUCTUS_API_URL/api/v1/health" || true)
[ "$code" = 000 ] || { echo "FAIL: something already listens on $DUCTUS_API_URL"; exit 1; }

# The company's own documentation fields (0.5.7.5): orders is missing a required one on purpose.
cat >"$P/docs-schema.yaml" <<'EOF'
fields:
  data_classification: { type: enum, values: [PHI, Internal, Public], required: true, label: Data classification }
  baa_signed: { type: enum, values: ["yes", "no", n/a], required: true, applies_to: [interface, resource], label: BAA signed }
  go_live: { type: date, label: Go-live }
  downstream: { type: list, label: Downstream systems }
  runbook: { type: url, applies_to: [interface, destination], label: Runbook }
EOF
# Ours (0.6.3.3): orders listens over TLS and takes only senders with a certificate senders-ca
# issued (`gen` presents `sender`'s below).
"$BIN" cert self-signed "$P/tls/orders" --name localhost --name 127.0.0.1 >/dev/null
"$BIN" cert self-signed "$P/tls/sender" --name orders-sender >/dev/null
# A Ductus link's receiving side (0.8.10.3): site-a-in takes links; nothing sends to it here, its
# page pauses and resumes them.
"$BIN" cert self-signed "$P/tls/link" --name localhost >/dev/null
# Certificates: five servers (cert-server below) and one nobody listens on.
cat >"$P/resources.yaml" <<'EOF'
certificates:
  orders-tls: { certificate_file: tls/orders.pem, key_file: tls/orders.key, owner: Orders team, custom: { baa_signed: n/a } }
  senders-ca: { ca_file: tls/sender.pem, custom: { baa_signed: n/a } }
  link-tls: { certificate_file: tls/link.pem, key_file: tls/link.key, custom: { baa_signed: n/a } }
apis:
  empi: { url: "http://127.0.0.1:7794/api/v1", application: EMPI, custom: { baa_signed: "yes" } }
  pharmacy: { url: "https://localhost:7461/", custom: { baa_signed: n/a } }
  radiology: { url: "https://localhost:7462/", custom: { baa_signed: n/a } }
  # Owners by former names (0.6.7.2): Rita was renamed (renamed); Rex's name is someone else's now (reused).
  payer: { url: "https://localhost:7463/", owner: Rita Lab, custom: { baa_signed: n/a } }
  hie: { url: "https://localhost:7464/", owner: Rex Night, custom: { baa_signed: n/a } }
  # An owner in the directory who never signs in (0.6.7.3): the engine makes her account (Anna Smith).
  legacy-portal: { url: "https://localhost:7465/", owner: anna@example.org, custom: { baa_signed: n/a } }
  fax-gateway: { url: "https://localhost:7469/", custom: { baa_signed: n/a } }
# The directory people sign in with: plain LDAP (a test directory), so no certificate row.
ldap:
  corp-directory:
    url: ldap://127.0.0.1:3392
    plaintext: true
    bind_dn: cn=ductus-svc,ou=service,dc=example,dc=org
    bind_password: svc-password
    owner: Directory Services
    custom: { baa_signed: n/a }
EOF
L=$(mktemp -d /tmp/ductus-ldap.XXXX)
SLAPD_SCRIPT=$(realpath "$(dirname "${BASH_SOURCE[0]}")/dev/slapd.sh")
trap 'bash "$SLAPD_SCRIPT" stop "$L" || true; rm -rf "$L" || true' EXIT
bash "$SLAPD_SCRIPT" start "$L" 3392 6639
DIRECTORY_PEOPLE=(test-user-ada test-user-olaf test-user-anna test-user-nested test-user-nobody)
# Every account this run makes, here and in the browser tests, starts with this.
PEOPLE_PREFIX="test-user-ui-$$-"
# The directory people sign in fresh; accounts a killed run left go too (only one run at a time:
# its port is fixed).
forget_test_users 'test-user-ui-%' "${DIRECTORY_PEOPLE[@]}"

mkdir -p "$P/interfaces/adt" "$P/interfaces/orders" "$P/interfaces/billing" "$P/interfaces/site-a-in"
# Alerts (0.5.8.3): `chat` reaches a sink; `pager` reaches nothing, so its failures show.
cat >"$P/ductus.yaml" <<'EOF'
api: { listen: 127.0.0.1:7794 }
link: { listen: 127.0.0.1:7796, tls: { certificate: link-tls, clients: { ca: senders-ca } } }
alerts:
  channels:
    chat: { webhook: { url: "http://127.0.0.1:8098/chat" } }
    pager: { webhook: { url: "http://127.0.0.1:9/page", format: teams } }
  rules:
    - { when: [error, stalled, stopped, hung], severity: critical, to: [chat, pager] }
    - { when: [behind, silent, missed], severity: warning, to: [chat] }
auth:
  ldap:
    resource: corp-directory
    user_base: ou=people,dc=example,dc=org
    user_filter: (uid={username})
    attributes: { display_name: cn, email: mail }
    groups:
      admin: cn=ductus-admins,ou=groups,dc=example,dc=org
      operator: cn=ductus-operators,ou=groups,dc=example,dc=org
      viewer: cn=ductus-viewers,ou=groups,dc=example,dc=org
EOF
cat >"$P/interfaces/adt/interface.yaml" <<'EOF'
name: adt
source: { mllp: { port: 6721 } }
ordering: { key: PID-3.1 }
monitor: { behind: 10 }
about:
  description: ADT from Epic to the lab and the archive
  owner: ADT team
  from: { application: Epic, vendor: Epic Systems }
  to: { application: Sunquest Lab, vendor: Sunquest }
custom:
  data_classification: PHI
  baa_signed: "yes"
  go_live: 2026-03-02
  downstream: [Sunquest Lab, Archive]
  runbook: https://wiki.example.org/adt
destinations:
  lab: { mllp: { host: 127.0.0.1, port: 6799, timeout: 300ms }, custom: { runbook: "https://wiki.example.org/adt-lab" } }
  # Owned by the directory operator (test-user-olaf, "Olaf Night"): adt is one of their interfaces.
  archive: { file: { dir: out/archive }, owner: Olaf Night }
EOF
cat >"$P/interfaces/orders/interface.yaml" <<'EOF'
name: orders
source: { mllp: { port: 6722, tls: { certificate: orders-tls, clients: { ca: senders-ca, subjects: ["CN=orders-sender"] } } } }
script: transform.ts
about: { description: Orders checked against the order system, owner: Orders team }
custom: { data_classification: Internal }
destinations: { archive: { file: { dir: out/orders } } }
archive: { payloads: 1y, index: 7y }    # the Retention page's Archive column (1.3.1); windows waiting (1.3.3)
EOF
# Shared code: one export orders uses, a deprecated one it also uses, and one nothing does.
mkdir -p "$P/lib"
cat >"$P/lib/patients.ts" <<'EOF'
/** Whether the lab knows the patient. */
export const isKnown = (mrn: string): boolean => mrn !== "100003";
/** @deprecated use isKnown */
export const isUnknown = (mrn: string): boolean => !isKnown(mrn);
export const TEST_PATIENTS: readonly string[] = ["999999"];
EOF
cat >"$P/interfaces/orders/transform.ts" <<'EOF'
import { fetch, quarantine, type Message } from "@ductus/sdk";
import { isKnown, isUnknown } from "../../lib/patients.ts";
export async function transform(msg: Message) {
  const mrn = msg.get("PID-3.1");
  if (!isKnown(mrn) || isUnknown(mrn)) throw quarantine("unknown patient 100003 in the order system");
  // Any answer will do: asked once, then from the lookup cache (1.4.11).
  await fetch("http://127.0.0.1:7794/api/v1/health", { cache: "1h" });
  return msg;
}
EOF
# A fixture for the Try tab (1.1.5): the patient the code quarantines.
mkdir -p "$P/interfaces/orders/fixtures"
printf 'MSH|^~\\&|EPIC|HOSP|ORD|HOSP|20261215080000||ORM^O01|ORD1|P|2.5\rPID|1||100003^^^MRN||DOE^JANE\r' \
  >"$P/interfaces/orders/fixtures/unknown-patient.hl7"
cat >"$P/interfaces/billing/interface.yaml" <<'EOF'
name: billing
source: { mllp: { port: 6723 } }
retention: 1w
about: { owner: Finance }
custom: { data_classification: PHI, baa_signed: "no" }
destinations: { invoices: { file: { dir: out/billing } } }
EOF
cat >"$P/interfaces/site-a-in/interface.yaml" <<'EOF'
name: site-a-in
source: { link: { from: ["CN=orders-sender"] } }
about: { description: "ADT from site A's engine, over the Ductus link" }
custom: { data_classification: PHI, baa_signed: n/a }
destinations: { archive: { file: { dir: out/site-a } } }
EOF
# As if billing had kept 7 weeks until now: its shorter 1w waits for someone to confirm it.
# As if orders had archived 1,200 messages kept forever: its windows would delete sooner, so they wait too.
psql -q "$DB" -c "DELETE FROM retention WHERE interface IN ('adt', 'orders', 'billing')" \
  -c "DELETE FROM archive_progress WHERE interface = 'orders'" \
  -c "INSERT INTO retention (interface, days) VALUES ('billing', 49)" \
  -c "INSERT INTO archive_progress (interface, enabled, messages, raw_bytes, stored_bytes, segments) VALUES ('orders', true, 1200, 600000, 100000, 2)"

cd "$P"
# Validation fails on purpose, for one reason only (orders lacks a required documentation field);
# the engine runs anyway.
validation=$("$BIN" validate || true)
[ "$(grep '^✗' <<<"$validation")" = "✗ orders: custom.baa_signed is required (one of: yes, no, n/a)" ] || {
  echo "$validation"
  echo "FAIL: validation"
  exit 1
}
"$BIN" sink --http 8098 >"$P/hook.log" 2>&1 &
HOOK=$!
"$CERTS" 7461=40 7462=20 7463=10 7464=3 7465=-2 >"$P/certs.log" 2>&1 &
TLS=$!
psql -q "$DB" -c "DELETE FROM certificate_status WHERE resource IN ('pharmacy', 'radiology', 'payer', 'hie', 'legacy-portal', 'fax-gateway', 'orders-tls', 'link-tls')"
# The key a second factor's app key is kept encrypted with (1.0.2; people.spec.ts sets one up).
DUCTUS_SECRET_KEY=$(head -c 32 /dev/urandom | base64) "$BIN" run >"$P/run.log" 2>&1 &
ENGINE=$!
# cert-server has no SIGINT handler (a background job of a script ignores SIGINT): TERM. slapd too.
# The people this run made, also in the browser tests (their audit rows and actions stay, as history).
forget_people() {
  forget_test_users "$PEOPLE_PREFIX%" "${DIRECTORY_PEOPLE[@]}"
}
# This run's alerts: its interfaces' and its certificates'. Their notifications go with the events
# (ON DELETE CASCADE): left behind, the ones for `pager` (nobody listens) would be retried by later
# engines on this database, which no longer have that channel.
RUN_ALERTS="key ~ '^(iface:(adt|orders|billing)|dest:(adt|orders|billing)/.+|cert:(pharmacy|radiology|payer|hie|legacy-portal|fax-gateway|orders-tls):.+)\$'"
forget_alerts() {
  psql -q "$DB" -c "DELETE FROM alert_events WHERE $RUN_ALERTS" -c "DELETE FROM alert_state WHERE $RUN_ALERTS"
}
# The tokens this demo and its browser tests make (any run's: one killed before its cleanup leaves
# its own), revoked. Left behind, they piled up (243 over 81 runs by 2026-11-17) until the Tokens
# page's accessibility checks ran past the browser test's 30 s.
forget_run_tokens() {
  forget_tokens 'ui-demo-%' 'e2e-script-%'
}
# What this run leaves waiting (billing is paused, the lab is down): filtered once the engine has
# stopped, or later demos' interfaces of the same names would send it (or, with fewer lanes, be
# refused for it).
forget_waiting() {
  psql -q "$DB" -c "UPDATE deliveries SET status = 2, last_error = 'demo-ui ended' WHERE status = 0 AND destination_id IN (SELECT id FROM destinations WHERE interface IN ('adt', 'orders', 'billing', 'ui-neighbour'))" \
    -c "UPDATE messages SET status = 2, last_error = 'demo-ui ended' WHERE status = 0 AND interface IN ('adt', 'orders', 'billing', 'ui-neighbour')" \
    -c "DELETE FROM archive_progress WHERE interface = 'orders'"  # other demos' orders mustn't wait for its archive
}
# The engine is stopped before its alerts are deleted, so it can't write more.
trap 'kill -INT $ENGINE $HOOK 2>/dev/null || true; kill $TLS 2>/dev/null || true; wait $ENGINE 2>/dev/null || true; forget_waiting || true; bash "$SLAPD_SCRIPT" stop "$L" || true; rm -rf "$L" || true; forget_people || true; forget_alerts || true; forget_run_tokens || true' EXIT
# Alerts of earlier runs of this demo (one killed before its cleanup): start clean.
psql -q "$DB" -c "DELETE FROM alert_events WHERE $RUN_ALERTS" \
  -c "UPDATE alert_state SET state = 'ok', severity = NULL, since = NULL, ok_since = NULL, ack_by = NULL, ack_at = NULL, silenced_until = NULL, rev = rev + 1 WHERE interface IN ('adt', 'orders', 'billing')"
until grep "started interfaces=" "$P/run.log" >/dev/null; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done
echo "engine log: $P/run.log"
# Tokens left by an earlier run (one of this name, as process ids repeat after a reboot, would refuse the new one).
forget_run_tokens
export DUCTUS_API_TOKEN=$("$BIN" token create "ui-demo-operator-$$" --role operator --permission payloads 2>/dev/null)
VIEWER=$("$BIN" token create "ui-demo-viewer-$$" --role viewer --permission payloads 2>/dev/null)
ADMIN=$("$BIN" token create "ui-demo-admin-$$" --role admin 2>/dev/null)
# People with passwords (deleted at exit by forget_people). The operator may read payloads; the
# viewer may not.
PASSWORD="correct horse staple"
"$BIN" user create "${PEOPLE_PREFIX}admin" --role admin --password-stdin <<<"$PASSWORD" >/dev/null
"$BIN" user create "${PEOPLE_PREFIX}operator" --role operator --permission payloads --password-stdin <<<"$PASSWORD" >/dev/null
"$BIN" user create "${PEOPLE_PREFIX}viewer" --role viewer --password-stdin <<<"$PASSWORD" >/dev/null
# May read the audit log, and nothing else beyond a viewer (no payloads).
"$BIN" user create "${PEOPLE_PREFIX}auditor" --role viewer --permission audit --password-stdin <<<"$PASSWORD" >/dev/null
# Renamed and reused owners (0.6.7.2): an admin renames Rita and the first Rex (the API keeps
# their old names); a second Rex is then given "Rex Night".
rename() {
  local id
  id=$(psql -tA "$DB" -c "SELECT id FROM users WHERE username = '$1'")
  curl -sf -X PATCH -H "Authorization: Bearer $ADMIN" -H 'X-Ductus: 1' -H 'Content-Type: application/json' \
    -d "{\"display_name\": \"$2\"}" "$DUCTUS_API_URL/api/v1/users/$id" >/dev/null
}
"$BIN" user create "${PEOPLE_PREFIX}rita" --display-name "Rita Lab" --email rita@example.org --password-stdin <<<"$PASSWORD" >/dev/null
rename "${PEOPLE_PREFIX}rita" "Rita Lab-Jones"
"$BIN" user create "${PEOPLE_PREFIX}rex-old" --display-name "Rex Night" --email rex.old@example.org --password-stdin <<<"$PASSWORD" >/dev/null
rename "${PEOPLE_PREFIX}rex-old" "Rex Knight"
"$BIN" user create "${PEOPLE_PREFIX}rex" --display-name "Rex Night" --email rex@example.org --password-stdin <<<"$PASSWORD" >/dev/null

echo "== another engine on this database, and this project started twice"
# A second project (another server's interfaces, say) shares the database: fine, and each engine
# lists the other. The same project started again is refused (exit 3): the audit log says why.
N=$P/neighbour
mkdir -p "$N/interfaces/ui-neighbour"
printf 'name: ui-neighbour\nsource: { mllp: { port: 6726 } }\ndestinations: { archive: { file: { dir: out } } }\n' \
  >"$N/interfaces/ui-neighbour/interface.yaml"
"$BIN" run --root "$N" --api-listen off >"$N/run.log" 2>&1 &
NEIGHBOUR=$!
trap 'kill -INT $ENGINE $HOOK $NEIGHBOUR 2>/dev/null || true; kill $TLS 2>/dev/null || true; wait $ENGINE $NEIGHBOUR 2>/dev/null || true; forget_waiting || true; bash "$SLAPD_SCRIPT" stop "$L" || true; rm -rf "$L" || true; forget_people || true; forget_alerts || true; forget_run_tokens || true' EXIT
until grep "started interfaces=" "$N/run.log" >/dev/null; do kill -0 $NEIGHBOUR || { cat "$N/run.log"; exit 1; }; sleep 0.2; done
code=0
refused=$("$BIN" run --api-listen off 2>&1) || code=$?
[ "$code" = 3 ] && grep "another engine is running 4 of this engine's interfaces" <<<"$refused" >/dev/null || {
  echo "$refused"
  echo "FAIL: the second start of this project wasn't refused (exit $code)"
  exit 1
}
echo "   ui-neighbour runs alongside; this project again: refused (exit 3), the other engine named"

echo "== traffic"
"$BIN" pause billing --reason "invoice system upgrade tonight" | sed 's/^/   /'
"$BIN" gen --to 127.0.0.1:6721 --count 30 --patients 5 | tail -1 | sed 's/^/   adt: /'
# Orders only takes TLS with a client certificate senders-ca issued.
"$BIN" gen --to 127.0.0.1:6722 --count 20 --patients 5 --ca "$P/tls/orders.pem" --certificate "$P/tls/sender.pem" --key "$P/tls/sender.key" \
  | tail -1 | sed 's/^/   orders (over TLS, with a client certificate): /'
"$BIN" gen --to 127.0.0.1:6723 --count 10 --patients 5 | tail -1 | sed 's/^/   billing: /'
# The engine calls a destination stalled after a minute without progress; until then, the lab
# shows as behind with its last error. Wait for the error and for orders' quarantines.
for _ in $(seq 1 150); do
  status=$(curl -s -H "Authorization: Bearer $VIEWER" "$DUCTUS_API_URL/api/v1/interfaces")
  grep '"last_error":{' <<<"$status" >/dev/null && grep '"quarantined":4' <<<"$status" >/dev/null && break
  sleep 0.2
done
grep '"quarantined":4' <<<"$status" >/dev/null || { echo "FAIL: orders' traffic didn't arrive over TLS"; tail -20 "$P/run.log"; exit 1; }

echo "== certificates (the engine's own check would run a minute or two after start: asked for now)"
checks=$(curl -s -X POST -H "Authorization: Bearer $DUCTUS_API_TOKEN" -H 'Content-Type: application/json'   -d '{"mode": "certificates", "timeout_ms": 2000}' "$DUCTUS_API_URL/api/v1/doctor")
python3 -c "import json, sys; d = json.loads(sys.argv[1]); print('   %d checked, %d certificates read' % (len(d['checks']), sum(1 for c in d['checks'] if c['certificate']['fingerprint'])))" "$checks"

echo "== the UI is in the binary"
head=$(curl -s -D - -o /dev/null -H 'Accept-Encoding: gzip' "$DUCTUS_API_URL/interfaces/adt")
grep -i '^content-type: text/html' <<<"$head" >/dev/null || { echo "FAIL: no UI page: $head"; exit 1; }
grep -i '^content-encoding: gzip' <<<"$head" >/dev/null || { echo "FAIL: not compressed: $head"; exit 1; }
grep -i "^content-security-policy: default-src 'self'" <<<"$head" >/dev/null || { echo "FAIL: no CSP: $head"; exit 1; }
echo "   /interfaces/adt → index.html, gzip, CSP"

echo "== releases: an engine in release mode beside this one (the Releases page)"
# Project `ui-releases`, environment `staging`, only releases made on main, pulling from this demo's
# engine (folder mode, `dev`: same database, so what it lists is stored here already). Release 1 is
# deployed now; release 2 the browser uploads and deploys; release 3 (a feature branch) is stored
# for the browser to see refused; then a rollback; release 4 (adds an interface) is stored for the
# browser to deploy in place, then rolled back (the interface removed in place); release 5 (its
# port moved) is deployed in place after that, then release 6 (the port moved by its variable's
# value alone), then release 7 (dedupe added: the interface restarts alone). The interface is named for this run
# (`ui-release-<pid>`): what earlier runs deployed of it, from commits this run's git doesn't have,
# would make the "replaces" check refuse. This project's releases are forgotten before and after.
R=$P/ui-releases
IFACE=ui-release-$$
forget_releases() {
  local of="SELECT id FROM releases WHERE project = 'ui-releases'"
  psql -q "$DB" -c "DELETE FROM release_checks WHERE release_id IN ($of)" \
    -c "DELETE FROM release_places WHERE release_id IN ($of)" -c "DELETE FROM releases WHERE project = 'ui-releases'"
}
forget_releases
mkdir -p "$R/interfaces/$IFACE" "$R/environments"
echo "{}" >"$R/ductus.yaml"
printf 'out/\n*.key\n' >"$R/.gitignore"
printf 'variables: {}\n' >"$R/environments/staging.yaml"
printf 'variables: {}\n' >"$R/environments/dev.yaml" # `ductus release` loads the code in dev
printf 'name: %s\nsource: { mllp: { host: 127.0.0.1, port: 6727 } }\ndestinations: { archive: { file: { dir: out }, script: archive.ts } }\n' \
  "$IFACE" >"$R/interfaces/$IFACE/interface.yaml"
archive_code() {
  printf 'import type { Message } from "@ductus/sdk";\n\nexport function transform(m: Message) {\n  m.set("MSH-5", "%s");\n  return m;\n}\n' "$1" \
    >"$R/interfaces/$IFACE/archive.ts"
}
rgit() { git -C "$R" -c core.autocrlf=false -c user.name="Ann Example" -c user.email=ann@example.org "$@"; }
release_of() { # release_of <why>: makes a release of HEAD, prints its file
  (cd "$R" && env -u DUCTUS_DATABASE_URL "$BIN" release --no-tests -m "$1" >/dev/null)
  ls -t "$R"/.ductus/releases/*.tar.gz | head -1
}
short_of() { basename "$1" .tar.gz | sed 's/.*-//'; }
archive_code ONE && rgit init -q -b main && rgit add . && rgit commit -qm "the archive"
R1=$(release_of "the archive")
archive_code TWO && rgit commit -qam "archive: TWO"
R2=$(release_of "archive: TWO")
rgit checkout -qb feature/x && archive_code THREE && rgit commit -qam "not reviewed"
R3=$(release_of "trying THREE")
rgit checkout -q main
# Release 4 (0.7.5.2.1) adds an interface, fed by a route from the first: in place on the page.
mkdir -p "$R/interfaces/$IFACE-copies"
printf 'name: %s-copies\nsource: internal\ndestinations: { files: { file: { dir: out/copies } } }\n' "$IFACE" \
  >"$R/interfaces/$IFACE-copies/interface.yaml"
printf 'name: %s\nsource: { mllp: { host: 127.0.0.1, port: 6727 } }\ndestinations: { archive: { file: { dir: out }, script: archive.ts }, copies: { interface: %s-copies } }\n' \
  "$IFACE" "$IFACE" >"$R/interfaces/$IFACE/interface.yaml"
rgit add . && rgit commit -qm "copies of the archive"
R4=$(release_of "copies")
# Release 5 (0.7.5.2.2): release 1's files with only the port moved (6727 → 6728, written as a
# variable from here on), deployed after the rollback to release 1: its source changes, in place.
rgit rm -rq "interfaces/$IFACE-copies" && archive_code ONE
printf 'name: %s\nsource: { mllp: { host: 127.0.0.1, port: ${ARCHIVE_PORT} } }\ndestinations: { archive: { file: { dir: out }, script: archive.ts } }\n' \
  "$IFACE" >"$R/interfaces/$IFACE/interface.yaml"
printf 'variables: { ARCHIVE_PORT: 6728 }\n' >"$R/environments/staging.yaml"
printf 'variables: { ARCHIVE_PORT: 6728 }\n' >"$R/environments/dev.yaml"
rgit add . && rgit commit -qm "the archive on 6728"
R5=$(release_of "port 6728")
# Release 6 (0.7.5.2.3): only staging's ARCHIVE_PORT changes (6728 → 6729): the interface's
# version is the same, its source moves in place by the variable.
printf 'variables: { ARCHIVE_PORT: 6729 }\n' >"$R/environments/staging.yaml"
rgit commit -qam "the archive on 6729 in staging"
R6=$(release_of "port 6729")
# Release 7 (0.7.5.2.4): dedupe added, what a start sets up: the interface restarts alone, in place.
printf 'dedupe: { keys: [MSH-10], window: 1h }\n' >>"$R/interfaces/$IFACE/interface.yaml"
rgit commit -qam "no repeats"
R7=$(release_of "dedupe")
DEPLOYER=$("$BIN" token create "ui-demo-deployer-$$" --role operator --permission deploy 2>/dev/null)
PULL=$("$BIN" token create "ui-demo-pull-$$" --role viewer --permission download 2>/dev/null)
RELEASES_URL=http://127.0.0.1:7795
env -u DUCTUS_PROJECT -u DUCTUS_CONTROL "$BIN" run --releases "$P/releases" --release-project ui-releases --env staging \
  --threads 1 --api-listen 127.0.0.1:7795 --deploy-branches main --promote-from "$DUCTUS_API_URL" \
  --promote-from-token "$PULL" >"$P/releases.log" 2>&1 &
RELEASE_ENGINE=$!
trap 'kill -INT $ENGINE $HOOK $NEIGHBOUR $RELEASE_ENGINE 2>/dev/null || true; kill $TLS 2>/dev/null || true; wait $ENGINE $NEIGHBOUR $RELEASE_ENGINE 2>/dev/null || true; forget_waiting || true; forget_releases || true; bash "$SLAPD_SCRIPT" stop "$L" || true; rm -rf "$L" || true; forget_people || true; forget_alerts || true; forget_run_tokens || true' EXIT
until grep "started interfaces=" "$P/releases.log" >/dev/null; do kill -0 $RELEASE_ENGINE || { cat "$P/releases.log"; exit 1; }; sleep 0.2; done
DUCTUS_API_TOKEN=$DEPLOYER "$BIN" deploy "$R1" --to "$RELEASES_URL" -m "the archive" | tail -1 | sed 's/^/   release 1: /'
curl -sf -o /dev/null -H "Authorization: Bearer $DEPLOYER" -H "Content-Type: application/gzip" --data-binary "@$R3" \
  "$RELEASES_URL/api/v1/releases" || { echo "FAIL: release 3 wasn't stored"; exit 1; }
curl -sf -o /dev/null -H "Authorization: Bearer $DEPLOYER" -H "Content-Type: application/gzip" --data-binary "@$R4" \
  "$RELEASES_URL/api/v1/releases" || { echo "FAIL: release 4 wasn't stored"; exit 1; }
curl -sf -o /dev/null -H "Authorization: Bearer $DEPLOYER" -H "Content-Type: application/gzip" --data-binary "@$R5" \
  "$RELEASES_URL/api/v1/releases" || { echo "FAIL: release 5 wasn't stored"; exit 1; }
curl -sf -o /dev/null -H "Authorization: Bearer $DEPLOYER" -H "Content-Type: application/gzip" --data-binary "@$R6" \
  "$RELEASES_URL/api/v1/releases" || { echo "FAIL: release 6 wasn't stored"; exit 1; }
curl -sf -o /dev/null -H "Authorization: Bearer $DEPLOYER" -H "Content-Type: application/gzip" --data-binary "@$R7" \
  "$RELEASES_URL/api/v1/releases" || { echo "FAIL: release 7 wasn't stored"; exit 1; }
echo "   releases 3 (feature/x), 4 (adds an interface), 5 (moves its port), 6 (moves it by its variable) and 7 (restarts it alone) stored; release 2 is for the browser to upload"

echo "== the browser (Playwright)"
cd "$UI"
export DUCTUS_RELEASES_URL=$RELEASES_URL DUCTUS_DEPLOYER_TOKEN=$DEPLOYER DUCTUS_RELEASE_FILE=$R2 \
  DUCTUS_RELEASES="$(short_of "$R1") $(short_of "$R2") $(short_of "$R3") $(short_of "$R4") $(short_of "$R5") $(short_of "$R6") $(short_of "$R7")" DUCTUS_RELEASE_INTERFACE=$IFACE
export DUCTUS_URL=$DUCTUS_API_URL DUCTUS_VIEWER_TOKEN=$VIEWER DUCTUS_OPERATOR_TOKEN=$DUCTUS_API_TOKEN \
  DUCTUS_OPERATOR_NAME="ui-demo-operator-$$" DUCTUS_ADMIN_TOKEN=$ADMIN DUCTUS_PEOPLE_PREFIX=$PEOPLE_PREFIX DUCTUS_PERSON_ADMIN="${PEOPLE_PREFIX}admin:$PASSWORD" \
  DUCTUS_PERSON_OPERATOR="${PEOPLE_PREFIX}operator:$PASSWORD" DUCTUS_PERSON_VIEWER="${PEOPLE_PREFIX}viewer:$PASSWORD" \
  DUCTUS_PERSON_AUDITOR="${PEOPLE_PREFIX}auditor:$PASSWORD" \
  DUCTUS_DIRECTORY_OPERATOR="test-user-olaf:test-user-olaf-password" \
  DUCTUS_DIRECTORY_NOBODY="test-user-nobody:test-user-nobody-password"
if npx playwright test --reporter=line; then
  echo PASS
else
  echo "FAIL: browser tests (report: $UI/playwright-report, screenshots: $UI/test-results)"
  tail -20 "$P/run.log"
  exit 1
fi
