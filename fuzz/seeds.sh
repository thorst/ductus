#!/usr/bin/env bash
# The seed corpus: one folder per target, made from the repository's own messages (the examples'
# fixtures, the key-path table the SDK and intake share, the interfaces' YAML) plus a few frames
# written here. A fuzzer starts from these and mutates; it finds far more from real messages than
# from nothing.
#
#   bash fuzz/seeds.sh [out]      # default: fuzz/corpus (cargo fuzz's folder; not in Git)
#
# ClusterFuzzLite's build (.clusterfuzzlite/build.sh) runs it and zips each folder as the target's
# seed corpus. Needs bash, find and python3 (no Rust).
set -euo pipefail
repo=$(cd "$(dirname "$0")/.." && pwd)
out=${1:-$repo/fuzz/corpus}
targets=(mllp_frames hl7_message link_frames keys_xml keys_json keys_csv file_records key_paths interface_yaml)
for t in "${targets[@]}"; do mkdir -p "$out/$t"; done
# A seed from stdin, named by its content (a counter wouldn't survive `... | seed`'s subshell).
seed() {
  local tmp
  tmp=$(mktemp "$out/$1/.new-XXXXXX")
  cat >"$tmp"
  mv "$tmp" "$out/$1/seed-$(sha1sum "$tmp" | cut -c1-16)"
}
fixtures() { find "$repo/examples" -path '*/fixtures/*' -name "$1" -type f; }

# HL7: as messages, in MLLP frames (two bytes first: reads of 6 bytes, a limit of 16 KB; then of
# 1 byte, a limit of 65 bytes, so the fixture is over it), as files (the first byte picks HL7 and
# a 4-byte buffer), and its segments as one file of several messages.
while read -r f; do
  seed hl7_message <"$f"
  { printf '\x05\xff\x0b'; cat "$f"; printf '\x1c\x0d'; } | seed mllp_frames
  { printf '\x00\x01\x0b'; cat "$f"; printf '\x1c\x0d'; } | seed mllp_frames
  { printf '\x0f'; cat "$f"; cat "$f"; } | seed file_records
done < <(fixtures '*.hl7')
printf '\x00\x02MSH|^~\\&|A|B\r\x0bMSH|^~\\&|A|1\rPID|1||9\x1c\x0d\x0bMSH|^~\\&|A|2\x1c' | seed mllp_frames
printf '\x03FHS|^~\\&\rBHS|^~\\&\rMSH|^~\\&|A|1\rPID|1||100\r\nBTS|1\rFTS|1\r' | seed file_records

# XML, JSON, CSV: the fixtures, and the key-path table's messages.
while read -r f; do seed keys_xml <"$f"; done < <(fixtures '*.xml')
while read -r f; do seed keys_json <"$f"; done < <(fixtures '*.json')
while read -r f; do
  seed keys_csv <"$f"
  { printf '\x01'; cat "$f"; } | seed file_records
  { printf '\x02'; cat "$f"; } | seed file_records
done < <(fixtures '*.csv')
printf '<?xml version="1.0"?><Order id="A1"><Patient><MRN>123</MRN></Patient><Item code="NA"><Qty>2</Qty></Item><![CDATA[x]]><!-- c --></Order>' | seed keys_xml
printf '\x00one\r\ntwo\rthree\n\n  \nfour' | seed file_records
python3 - "$repo/sdk/tests/key-paths.json" "$out" <<'PY'
import json, os, sys
table = json.load(open(sys.argv[1], encoding="utf-8"))
out = sys.argv[2]
for name, message in table["messages"].items():
    if isinstance(message, str):
        target = "hl7_message" if message.startswith("MSH") else "keys_xml"
        text = message
    else:
        target, text = "keys_json", json.dumps(message)
    open(os.path.join(out, target, f"table-{name}"), "w", encoding="utf-8", newline="").write(text)
for i, case in enumerate(table["cases"]):
    open(os.path.join(out, "key_paths", f"table-{i}"), "w", encoding="utf-8", newline="").write(case["path"])
PY

# The interfaces' YAML, every one in the repository.
while read -r f; do seed interface_yaml <"$f"; done < <(find "$repo/examples" -name interface.yaml -type f)

# Link frames (docs/link-protocol.md): a 4-byte big-endian length, the type, the body.
be() { # an unsigned number as $2 big-endian bytes
  local v=$1 i
  for ((i = $2 - 1; i >= 0; i--)); do printf "\\$(printf %03o $(((v >> (8 * i)) & 255)))"; done
}
frame() { be $((${#2} + 1)) 4; be "$1" 1; printf '%s' "$2"; }
{
  frame 1 '{"versions":[1],"interface":"adt-in","stream":"0123456789abcdef","engine":"east","resume":true}'
  frame 2 '{"version":1,"window":256,"engine":"west","pause":{"until":null,"reason":"drain"}}'
  frame 4 '{"stored":[[0,1],[3,2]],"duplicate":[[1,7]]}'
  frame 5 '{"lane":0,"id":9,"error":"no","retry":"transient"}'
  frame 6 '{"window":16}'
  frame 9 '{}'
  frame 11 '{"reason":"stop"}'
} | seed link_frames
{
  meta='{"key":"123","interface":"adt-in"}'
  payload=$'MSH|^~\\&|A|B\rPID|1||123'
  be $((1 + 26 + ${#meta} + ${#payload})) 4; be 3 1
  be 42 8; be 0 4; be 0 4; be 1764850000000000 8; be ${#meta} 2
  printf '%s%s' "$meta" "$payload"
} | seed link_frames
frame 2 '{"refused":"not this stream"}' | seed link_frames

for t in "${targets[@]}"; do printf '%-15s %s seeds\n' "$t" "$(find "$out/$t" -type f | wc -l)"; done
