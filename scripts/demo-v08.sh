#!/usr/bin/env bash
# The v0.8 demo: sizing with numbers. One machine stands in for two sizes of server, and an
# interface's own code names what limits it:
#   1. `ductus bench --quick --json` with the engine on 1 core, then on 4 (`taskset`: the bench
#      reads the cores it may use, as it would a container's limit), against the same database;
#   2. `ductus bench compare` puts the two side by side: the machine's row says 1 core and 4, and
#      the transforms on every core grow with them (a single connection's ACKs don't where each
#      waits for the disk's commit; CI's Postgres runs without fsync, so there they grow too);
#   3. `ductus bench interface` on an interface that looks a provider up in a database for every
#      message, the lookup mocked at 5 ms: it names the lookup as the limit, and for a peak of
#      500/s says the config it would take (`workers: N`, `--threads N` to check);
#   4. run with those threads, it does the peak; given rows and no wait, the code alone is the
#      limit, at thousands a second.
# Nothing here needs more than one machine: the cores are pinned, the database is the same.
# `TRANSCRIPT=file` keeps what each step printed.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
source scripts/dev/db.sh
began=$SECONDS
export BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
REPO=$(pwd)
W=$(mktemp -d)
P=$W/integrations
OUT=${TRANSCRIPT:-$W/transcript.txt}
: >"$OUT"
fail=""
trap 'rm -rf "$W"' EXIT
mkdir "$W/bin" && ln -s "$BIN" "$W/bin/ductus"
export PATH="$W/bin:$PATH"
# A step: its command as written, run by bash in the project, then what it printed (also into
# the transcript), the temporary folder shown as a home folder.
step() {
  local name=$1 command=$2
  echo "\$ $command" | tee -a "$OUT"
  set +e
  (cd "$P" && bash -o pipefail -c "$command") >"$W/$name.txt" 2>"$W/$name.err"
  echo $? >"$W/$name.code"
  set -e
  sed "s|$W|/home/ann|g" "$W/$name.txt" | tee -a "$OUT"
  echo >>"$OUT"
}
code() { cat "$W/$1.code"; }
has() { grep -q -- "$2" "$W/$1.txt"; }
# A number from a bench's JSON: json <file> <scenario id> <number> (its median pass), or a
# machine field: json <file> machine <field>.
json() {
  python3 - "$@" <<'EOF'
import json, sys
f, scenario, key = sys.argv[1:4]
r = json.load(open(f))
if scenario == "machine":
    print(r["machine"][key])
else:
    s = next(s for s in r["scenarios"] if s["id"] == scenario)
    p = sorted(s["numbers"][key]["passes"])
    print(round(p[len(p) // 2]))
EOF
}

# The project: the guides' (its resources and fixtures), and an interface to the lab that asks the
# provider database for the attending's NPI on every message, nothing kept between them.
mkdir -p "$P"
cp -r "$REPO/examples/guides/." "$P/"
L=$P/interfaces/adt-to-lab
mkdir -p "$L/fixtures"
cp "$P"/interfaces/adt-to-billing/fixtures/*.hl7 "$L/fixtures/"
cat >"$L/interface.yaml" <<'EOF'
name: adt-to-lab
about:
  description: Admissions to the lab system, the attending as the lab knows them (their NPI)
  owner: lab-team
source: internal
ordering: { key: PID-3.1 }
destinations:
  lab: { mllp: { host: 127.0.0.1, port: 7999 }, script: lab.ts }
EOF
cat >"$L/lab.ts" <<'EOF'
import { db, type Message } from "@ductus/sdk";

/** The lab names the attending by NPI, as the provider table has it at this moment. */
export async function transform(msg: Message) {
  const row = await db("provider_db").one<{ npi: string }>("SELECT npi FROM providers WHERE ehr_id = $1", [
    msg.get("PV1-7.1"),
  ]);
  msg.set("PV1-7.1", row?.npi ?? "");
  msg.set("MSH-5", "LAB");
  return msg;
}
EOF
echo '[{ "npi": "1497758544" }]' >"$P/providers.json"

echo "== 1. ductus bench on a server of 1 core, then of 4 (the same machine, the engine pinned)"
have=$(nproc)
N=$((have < 4 ? have : 4))
[ "$N" -ge 2 ] || { echo "FAIL: this machine has $have core: two sizes need two cores or more"; exit 1; }
step bench-1 'taskset -c 0 ductus bench --quick --json > 1-core.json && echo "1-core.json: $(wc -c < 1-core.json) bytes"'
step bench-n "taskset -c 0-$((N - 1)) ductus bench --quick --json > $N-cores.json"' && echo "'"$N"'-cores.json: $(wc -c < '"$N"'-cores.json) bytes"'
[ "$(code bench-1)" = 0 ] && [ "$(code bench-n)" = 0 ] || { fail+=" bench"; cat "$W"/bench-*.err; }
if [ -z "$fail" ]; then
  [ "$(json "$P/1-core.json" machine cores)" = 1 ] || fail+=" one-core"
  [ "$(json "$P/$N-cores.json" machine cores)" = "$N" ] || fail+=" n-cores"
fi

echo "== 2. ductus bench compare: what the cores bought, and what they didn't"
step compare "ductus bench compare 1-core.json $N-cores.json"
[ "$(code compare)" = 0 ] || fail+=" compare"
grep -E "^Machine +1 core, .* $N cores, " "$W/compare.txt" >/dev/null || fail+=" compare-machine"
if [ -z "$fail" ]; then
  one=$(json "$P/1-core.json" transforms-1 transforms_per_second)
  all=$(json "$P/$N-cores.json" transforms-all transforms_per_second)
  echo "transforms on every core: $one a second on 1 core, $all on $N" | tee -a "$OUT"
  # More cores, more transforms; not N times as many: a cloud VM's vCPUs are often hyperthreads,
  # two to a core (CI's 4-vCPU runner gave 1.9× on 4, a workstation's 4 real cores 3.3×).
  python3 -c "import sys; sys.exit(0 if $all >= $one * 1.4 else 1)" || fail+=" transforms-not-grown"
fi

echo "== 3. ductus bench interface: what limits adt-to-lab, and what a peak of 500/s takes"
step lab 'ductus bench interface adt-to-lab --seconds 3 --rows provider_db=providers.json --peak 500'
[ "$(code lab)" = 0 ] || { fail+=" lab"; cat "$W/lab.err"; }
has lab "100% sent" || fail+=" lab-not-sent"
has lab "→ The lookups are the limit: .*, most on database \`provider_db\`" || fail+=" lab-limit"
threads=$(sed -n 's/.*At your peak of 500\/s it needs about \([0-9]*\) threads .*`isolation: dedicated` and `workers: \1`; check it with `--threads \1`\./\1/p' "$W/lab.txt")
[ -n "$threads" ] || fail+=" lab-config"

echo "== 4. with the threads it said, it does the peak; with no wait, the code is the limit"
if [ -n "$threads" ]; then
  step lab-threads "ductus bench interface adt-to-lab --seconds 3 --rows provider_db=providers.json --peak 500 --threads $threads"
  [ "$(code lab-threads)" = 0 ] || fail+=" lab-threads"
  has lab-threads "→ At your peak of 500/s it uses [0-9.]*% of what it does here" || fail+=" lab-threads-not-enough"
fi
step lab-code 'ductus bench interface adt-to-lab --seconds 3 --rows provider_db=providers.json --mock provider_db=0ms'
[ "$(code lab-code)" = 0 ] || fail+=" lab-code"
has lab-code "→ The code is the limit: " || fail+=" lab-code-limit"

echo "transcript: $OUT"
echo "demo-v08 took $((SECONDS - began)) s"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; exit 1; fi
