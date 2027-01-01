#!/usr/bin/env bash
# 1.1.6 demo: APIs both ways, one engine playing every part.
#   POST /token             respond mode: an OAuth2 token server (client secret, or a signed JWT)
#   GET  /fhir/Patient/{id} respond mode: an EHR's API that wants a bearer token
#   POST /fhir/Observation  respond mode: the same, taking results
#   POST /orders            queue mode, what partners call: named API keys, a limit per caller, a
#                           JSON Schema; each order goes on to the EHR through `api: ehr`
#                           (oauth2 with a client secret)
#   GET  /lookup/{id}       respond mode: the code calls the EHR with api("ehr-key") (oauth2 with
#                           a private key, as SMART Backend Services) and answers who called
# Then `ductus api key` / `jwks`, `ductus api doc` (and the engine's, for the console), the
# per-caller counts in /metrics, and `ductus doctor` fetching a token.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
P=$(mktemp -d)
PORT=8097
BASE=http://127.0.0.1:$PORT
KEY_A=clinic-a-0123456789abcdef
BASIC=$(printf 'ductus:s3cret-value' | base64)

SUFFIX=$$
mkdir -p "$P/environments" "$P/interfaces"/{apis-idp,apis-ehr,apis-ehr-results,apis-orders/fixtures,apis-lookup}
printf 'api: { listen: 127.0.0.1:7798 }\n' >"$P/ductus.yaml"
cat >"$P/environments/dev.yaml" <<EOF
variables:
  PORT: $PORT
EOF
cat >"$P/resources.yaml" <<'EOF'
apis:
  ehr:
    url: "http://127.0.0.1:${PORT}"
    oauth2: { token_url: "http://127.0.0.1:${PORT}/token", client_id: ductus, client_secret: "${secret:EHR_SECRET}" }
  ehr-key:
    url: "http://127.0.0.1:${PORT}"
    oauth2:
      token_url: "http://127.0.0.1:${PORT}/token"
      client_id: ductus
      private_key: "${secret:EHR_KEY}"
      key_id: demo-1
      scope: system/Patient.read
EOF

cat >"$P/interfaces/apis-idp/interface.yaml" <<'EOF'
name: apis-idp
source: { http: { port: ${PORT}, path: /token, mode: respond } }
format: text
output: json
script: token.ts
EOF
cat >"$P/interfaces/apis-idp/token.ts" <<EOF
import { response, type HttpRequest } from "@ductus/sdk";
export function transform(req: HttpRequest) {
  const form: Record<string, string> = {};
  for (const pair of req.text.split("&")) {
    const [k, v = ""] = pair.split("=");
    form[decodeURIComponent(k)] = decodeURIComponent(v.replace(/\+/g, " "));
  }
  if (form.grant_type !== "client_credentials") return response({ status: 400, body: { error: "unsupported_grant_type" } });
  let token = "";
  if (req.headers.authorization === "Basic $BASIC") token = "tok-secret";
  const jwt = form.client_assertion_type === "urn:ietf:params:oauth:client-assertion-type:jwt-bearer";
  if (jwt && form.client_assertion.split(".").length === 3 && form.scope === "system/Patient.read") token = "tok-key";
  if (!token) return response({ status: 401, body: { error: "invalid_client", error_description: "who are you?" } });
  return { access_token: token, token_type: "Bearer", expires_in: 3600 };
}
EOF

for iface in apis-ehr apis-ehr-results; do
  if [ $iface = apis-ehr ]; then route='path: "/fhir/Patient/{id}", method: GET'; else route='path: /fhir/Observation'; fi
  cat >"$P/interfaces/$iface/interface.yaml" <<EOF
name: $iface
source: { http: { port: \${PORT}, $route, mode: respond } }
format: json
script: ehr.ts
EOF
  cat >"$P/interfaces/$iface/ehr.ts" <<'EOF'
import { response, type HttpRequest } from "@ductus/sdk";
export function transform(req: HttpRequest) {
  const auth = req.headers.authorization ?? "";
  if (auth !== "Bearer tok-secret" && auth !== "Bearer tok-key") return response({ status: 401, body: { error: "no token" } });
  if (req.method === "GET") return { resourceType: "Patient", id: req.params.id, token: auth.slice(7) };
  return response({ status: 201, body: { ok: true } });
}
EOF
done

cat >"$P/interfaces/apis-orders/interface.yaml" <<'EOF'
name: apis-orders
source:
  http:
    port: ${PORT}
    path: /orders
    auth: { keys: { clinic-a: "${secret:CLINIC_A_KEY}" } }
    limit: { per_minute: 60, burst: 3 }
    schema: order.schema.json
format: json
output: json
script: transform.ts
destinations: { ehr: { http: { api: ehr, path: /fhir/Observation } } }
EOF
cat >"$P/interfaces/apis-orders/order.schema.json" <<'EOF'
{
  "$schema": "https://json-schema.org/draft/2020-12/schema",
  "type": "object",
  "required": ["mrn", "test"],
  "properties": { "mrn": { "type": "string" }, "test": { "type": "string" } }
}
EOF
echo '{"mrn": "100001", "test": "GLU"}' >"$P/interfaces/apis-orders/fixtures/glucose.json"
cat >"$P/interfaces/apis-orders/transform.ts" <<'EOF'
interface Order { mrn: string; test: string }
export function transform(order: Order) {
  return { resourceType: "Observation", subject: { reference: `Patient/${order.mrn}` }, code: { text: order.test } };
}
EOF

cat >"$P/interfaces/apis-lookup/interface.yaml" <<'EOF'
name: apis-lookup
source: { http: { port: ${PORT}, path: "/lookup/{id}", method: GET, mode: respond, auth: { keys: { clinic-a: "${secret:CLINIC_A_KEY}" } } } }
format: json
script: lookup.ts
EOF
cat >"$P/interfaces/apis-lookup/lookup.ts" <<'EOF'
import { api, type HttpRequest } from "@ductus/sdk";
export async function transform(req: HttpRequest) {
  const r = await api("ehr-key").get(`/fhir/Patient/${req.params.id}`);
  return { caller: req.caller?.name ?? null, ehr: r.status, patient: r.json() };
}
EOF

check() { # name, expected, actual
  if [ "$2" = "$3" ]; then echo "  ✓ $1"; else echo "  ✗ $1: expected [$2], got [$3]"; FAILED=1; fi
}
contains() { # name, needle, haystack
  if grep -qF -- "$2" <<<"$3"; then echo "  ✓ $1"; else echo "  ✗ $1: no [$2] in [$3]"; FAILED=1; fi
}
FAILED=0

cd "$P"
export DUCTUS_SECRET_KEY=$("$BIN" secret init 2>/dev/null)
echo "s3cret-value" | "$BIN" secret set EHR_SECRET >/dev/null
echo "$KEY_A" | "$BIN" secret set CLINIC_A_KEY >/dev/null
echo "== ductus api key | ductus secret set, then ductus api jwks"
"$BIN" api key | "$BIN" secret set EHR_KEY >/dev/null
JWKS=$("$BIN" api jwks ehr-key)
echo "$JWKS" | head -12
contains "the JWK Set names the key and its algorithm" '"kid": "demo-1"' "$JWKS"
contains "ES384" '"alg": "ES384"' "$JWKS"
check "never the private part" "0" "$(grep -c '"d"' <<<"$JWKS" || true)"

echo "== validate"; "$BIN" validate || { echo "FAIL: validation"; exit 1; }

echo "== ductus api doc"
"$BIN" api doc --port $PORT --out openapi.json
DOC=$(cat openapi.json)
contains "/orders takes an API key" '"apiKey": []' "$DOC"
contains "its body is the schema" '"required": [' "$DOC"
contains "it says 429" '"429"' "$DOC"
contains "/lookup/{id} has its parameter" '"/lookup/{id}"' "$DOC"

# This run's messages only: an earlier run's stay in the database.
SINCE=$(psql -tAq "$DUCTUS_DATABASE_URL" -c "SELECT now()")
"$BIN" run >"$P/run.log" 2>&1 &
ENGINE=$!
cleanup() {
  kill -INT $ENGINE 2>/dev/null || true
  "$BIN" token revoke "apis-demo-$SUFFIX" >/dev/null 2>&1 || true
}
trap cleanup EXIT
until grep -q "started interfaces=" "$P/run.log"; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done

post() { curl -s -o /tmp/apis-body.$$ -w '%{http_code}' -X POST $BASE/orders -H 'content-type: application/json' "$@"; }
echo "== being called: auth, schema, limit"
check "no key -> 401" "401" "$(post -d '{"mrn":"1","test":"GLU"}')"
contains "  ...saying what it needs" "this endpoint needs an API key" "$(cat /tmp/apis-body.$$)"
check "a wrong key -> 401" "401" "$(post -H 'x-api-key: nope' -d '{"mrn":"1","test":"GLU"}')"
check "a body the schema refuses -> 400" "400" "$(post -H "x-api-key: $KEY_A" -d '{"mrn":1}')"
cat /tmp/apis-body.$$; echo
contains "  ...listing what's wrong" '"test\" is a required property' "$(cat /tmp/apis-body.$$)"
check "a good order -> 202" "202" "$(post -H "x-api-key: $KEY_A" -d '{"mrn":"100001","test":"GLU"}')"
check "another -> 202" "202" "$(post -H "authorization: ApiKey $KEY_A" -d '{"mrn":"100002","test":"NA"}')"
CODE=$(curl -s -D /tmp/apis-head.$$ -o /tmp/apis-body.$$ -w '%{http_code}' -X POST $BASE/orders -H "x-api-key: $KEY_A" -d '{"mrn":"100003","test":"K"}')
check "past the burst -> 429" "429" "$CODE"
contains "  ...with Retry-After" "retry-after: 1" "$(tr -d '\r' </tmp/apis-head.$$)"
cat /tmp/apis-body.$$; echo

echo "== calling out: oauth2 with a client secret (the orders' destination)"
SENT=0
for _ in $(seq 1 40); do
  SENT=$(psql -tAq "$DUCTUS_DATABASE_URL" -c "SELECT count(*) FROM messages WHERE interface = 'apis-orders' AND status = 1 AND received_at >= '$SINCE'")
  [ "$SENT" = 2 ] && break
  sleep 0.25
done
check "both orders delivered to the EHR with its token" "2" "$SENT"

echo "== calling out: oauth2 with a private key (api() in code), and req.caller"
LOOKUP=$(curl -s -H "x-api-key: $KEY_A" $BASE/lookup/100001)
echo "  $LOOKUP"
check "the code's call carried the key's token" '{"caller":"clinic-a","ehr":200,"patient":{"resourceType":"Patient","id":"100001","token":"tok-key"}}' "$LOOKUP"

echo "== the engine's own: the console's OpenAPI download, and the counts by caller"
VIEWER=$("$BIN" token create "apis-demo-$SUFFIX" --role viewer 2>/dev/null)
ENGINE_DOC=$(curl -s -H "Authorization: Bearer $VIEWER" http://127.0.0.1:7798/api/v1/interfaces/apis-orders/openapi)
contains "GET /interfaces/apis-orders/openapi describes /orders" '"/orders":{"post"' "$ENGINE_DOC"
check "an unknown interface -> 404" "404" "$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $VIEWER" http://127.0.0.1:7798/api/v1/interfaces/nope/openapi)"
METRICS=$(curl -s -H "Authorization: Bearer $VIEWER" http://127.0.0.1:7798/api/v1/metrics | grep '^ductus_http_calls_total')
echo "$METRICS" | sed 's/^/  /'
contains "clinic-a's accepted orders" 'ductus_http_calls_total{interface="apis-orders",caller="clinic-a",answer="accepted"} 2' "$METRICS"
contains "the strangers" 'ductus_http_calls_total{interface="apis-orders",caller="",answer="unauthorized"} 2' "$METRICS"
contains "the burst" 'ductus_http_calls_total{interface="apis-orders",caller="clinic-a",answer="limited"} 1' "$METRICS"

echo "== ductus doctor gets a token for each oauth2 API"
DOCTOR=$("$BIN" doctor 2>&1 || true)
grep -E "OAuth2" <<<"$DOCTOR" | head -4
check "two tokens" "2" "$(grep -c 'OAuth2.*a token from' <<<"$DOCTOR" || true)"

cleanup; trap - EXIT; wait 2>/dev/null || true
rm -f /tmp/apis-body.$$ /tmp/apis-head.$$
[ "$FAILED" = 0 ] && echo PASS || { echo FAIL; tail -20 "$P/run.log"; exit 1; }
