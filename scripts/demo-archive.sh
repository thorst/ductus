#!/usr/bin/env bash
# v1.3.1 demo: the warm archive. An interface with `archive: true` keeps its messages past its
# retention, compressed, and the hot store's partitions wait for it.
#
#   arch (MLLP, retention 1w, archive: true): one file destination. History 30 days old (finished,
#        in an expired partition), then live traffic.
#
# 1. The archive can't run yet (the demo switch puts its cutoff decades back): the first retention
#    run keeps the expired partition, "not archived yet for arch", instead of dropping messages the
#    archive doesn't have.
# 2. Restarted with the archive on (2 s instead of 5 minutes): the history and the live messages
#    are archived. `ductus retention` and /metrics show it, and a message is read back from the
#    database with nothing but psql, base64 and the plain zstd tool (docs/reference/archive.md).
# 3. Next retention run: the partition, archived now, drops; the archive still has its messages.
#    (1.3.4) Searched by control id and by MRN: the history is found in the archive alone, the
#    live messages in both; an archived one is read back through the API. (1.3.4b) By content
#    (the history's `|H1234|`, read from its segment) and by type (`ADT^*`, the hot store's live
#    messages), and a scan of more than 31 days refused.
# 4. (1.3.3) Windows deployed: `archive: { payloads: 10d, index: 20d }`. They'd delete archived
#    messages, so they wait for `ductus retention confirm arch` and nothing is deleted meanwhile;
#    confirmed, the purge runs at once: the history (30 days old) leaves the archive, the live
#    messages stay.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
DB=$DUCTUS_DATABASE_URL
HISTORY=${HISTORY:-2000}  # messages 30 days old
LIVE=${LIVE:-500}         # messages sent while it runs
P=$(mktemp -d)
export DUCTUS_DATABASE_URL=$DB DUCTUS_API_URL=http://127.0.0.1:7793 PGTZ=UTC
command -v zstd >/dev/null || { echo "FAIL: the zstd tool isn't installed (apt install zstd)"; exit 1; }
q() { psql -tA "$DB" -c "$1"; }
q "TRUNCATE messages, deliveries, dedupe_keys, archive_skipped, archive_index, archive_segments, archive_months" >/dev/null
q "DELETE FROM archive_progress" >/dev/null
q "DELETE FROM retention WHERE interface = 'arch'" >/dev/null

mkdir -p "$P/interfaces/arch"
printf 'api: { listen: 127.0.0.1:7793 }\n' >"$P/ductus.yaml"
cat >"$P/interfaces/arch/interface.yaml" <<'EOF'
name: arch
source: { mllp: { port: 6699 } }
ordering: { key: PID-3.1 }
destinations:
  lab: { file: { dir: out/lab } }
retention: 1w
archive: true
EOF

cd "$P"
ENGINE=""
# On the way out: no archiving row left behind (every engine on this database would run the
# archive's task for it).
trap 'kill -INT $ENGINE 2>/dev/null || true; wait $ENGINE 2>/dev/null || true; forget_tokens "demo-$$" || true; q "DELETE FROM archive_progress WHERE interface = '"'"'arch'"'"'" >/dev/null || true' EXIT
# start_engine <starts seen> <DUCTUS_TEST_ARCHIVE_AFTER>
start_engine() {
  DUCTUS_TEST_ARCHIVE_AFTER=$2 "$BIN" run >>"$P/run.log" 2>&1 &
  ENGINE=$!
  until [ "$(grep -c "started interfaces=" "$P/run.log")" -ge "$1" ]; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.2; done
}
stop_engine() { kill -INT $ENGINE; wait $ENGINE 2>/dev/null || true; }
wait_for() {
  local until=$(( $(date +%s) + $1 ))
  until eval "$2"; do
    if [ "$(date +%s)" -ge $until ] || ! kill -0 $ENGINE 2>/dev/null; then
      echo "FAIL: timed out waiting for: $2"; tail -30 "$P/run.log"; exit 1
    fi
    sleep 0.2
  done
}
exists() { [ "$(q "SELECT to_regclass('$1') IS NOT NULL")" = t ]; }
LEAF=$(q "SELECT 'messages_t7_' || to_char(current_date - 30, 'YYYYMMDD')")
api() { curl -s -H "Authorization: Bearer $TOKEN" "$DUCTUS_API_URL/api/v1/$1"; }
archived() { q "SELECT coalesce((SELECT messages FROM archive_progress WHERE interface = 'arch'), 0)"; }

NEVER=1000000000  # ~32 years: nothing is old enough to archive
echo "== first start registers the interface"
start_engine 1 $NEVER
"$BIN" token revoke "demo-$$" >/dev/null 2>&1 || true
TOKEN=$("$BIN" token create "demo-$$" --role operator --permission payloads 2>/dev/null)
export DUCTUS_API_TOKEN=$TOKEN
stop_engine
# History: HL7 ADT 30 days old, finished (sent to lab), in the 1w tier: its partition has expired.
q "SELECT ductus_create_tier_partition('messages', 7, current_date - 30)" >/dev/null
q "SELECT ductus_ensure_delivery_partitions(7)" >/dev/null
q "WITH m AS (
     INSERT INTO messages (received_at, interface, partition_key, payload, status, tier, ordering_key, control_id)
     SELECT current_date - 30 + interval '8 hours' + g * interval '1 second', 'arch', 0,
            convert_to('MSH|^~\\&|EPIC|EAST|DUCTUS|EAST|' || to_char(current_date - 30, 'YYYYMMDD') || '0800||ADT^A08^ADT_A01|H' || g
                       || '|P|2.5.1' || chr(13) || 'EVN|A08|' || to_char(current_date - 30, 'YYYYMMDD') || '0800' || chr(13)
                       || 'PID|1||' || (1000000 + g % 300) || '^^^EAST^MR||' || upper(substr(md5('l' || g % 300), 1, 7)) || '^'
                       || upper(substr(md5('f' || g % 300), 1, 6)) || '^Q||19' || (40 + g % 60) || '0' || (1 + g % 9) || '1' || (g % 10)
                       || '|' || (CASE WHEN g % 2 = 0 THEN 'F' ELSE 'M' END) || '|||' || (100 + g % 9000) || ' '
                       || upper(substr(md5('s' || g % 300), 1, 8)) || ' ST^^EAST^PA^19' || lpad((g % 1000)::text, 3, '0')
                       || '||555-' || lpad((g % 10000)::text, 4, '0') || chr(13)
                       || 'PV1|1|I|' || (1 + g % 9) || 'W^' || (100 + g % 50) || '^A|||||' || (1000 + g % 40) || '^'
                       || upper(substr(md5('d' || g % 40), 1, 6)) || '^MARCUS|||MED' || chr(13)
                       || 'NTE|1||' || md5(g::text) || ' ' || md5((g * 7)::text) || chr(13), 'UTF8'),
            1, 7, (1000000 + g % 300)::text, 'H' || g
     FROM generate_series(1, $HISTORY) g RETURNING id, received_at)
   INSERT INTO deliveries (message_id, received_at, destination_id, partition_key, status, tier)
   SELECT m.id, m.received_at, t.id, 0, 1, 7 FROM m, destinations t WHERE t.interface = 'arch'" >/dev/null
echo "   history: $HISTORY ADT messages 30 days old, finished (retention 1w: $LEAF has expired)"

echo "== 1. the archive can't run yet: the first retention run keeps the expired partition"
start_engine 2 $NEVER
wait_for 30 'api retention | grep "\"last_drop_at\":\"" >/dev/null'
grep -o 'expired partition kept.*' run.log | head -1 | sed 's/^/   log: /' || true
echo "   \$ ductus retention"
"$BIN" retention | sed 's/^/     /'
kept=no; exists "$LEAF" && kept=yes
kept_why=$("$BIN" retention | grep -c "not archived yet for arch" || true)
stop_engine

echo "== 2. the archive on (2 s here, 5 minutes in production): history and live traffic archived"
start_engine 3 2
"$BIN" gen --to 127.0.0.1:6699 --count $LIVE --patients 50 | tail -1 | sed 's/^/   /'
wait_for 120 '[ "$(archived)" -ge $((HISTORY + LIVE)) ]'
echo "   \$ ductus retention"
"$BIN" retention | sed 's/^/     /'
api metrics | grep '^ductus_archive' | sed 's/^/   metrics: /'
indexed=$(q "SELECT count(*) || ' ' || count(DISTINCT message_id) FROM archive_index WHERE interface = 'arch'")
typed=$(q "SELECT count(*) FROM archive_index WHERE interface = 'arch' AND message_type = 'ADT^A08' AND status = 1")
segments=$(q "SELECT count(*) FROM archive_segments WHERE interface = 'arch'")
ratio=$(q "SELECT round(raw_bytes::numeric / stored_bytes, 1) FROM archive_progress WHERE interface = 'arch'")
echo "   $(archived) messages in $segments segments (${ratio}x); indexed: $indexed (rows, distinct)"

echo "== a message read back without Ductus: psql, base64 and zstd (the format: docs/reference/archive.md)"
read -r ID SEG OFF LEN < <(q "SELECT message_id, segment_id, seg_offset, length FROM archive_index
                              WHERE interface = 'arch' AND control_id = 'H1234'" | tr '|' ' ')
psql -tA "$DB" -c "SELECT encode(data, 'base64') FROM archive_segments WHERE id = $SEG" | base64 -d | zstd -dc >"$P/segment"
tail -c +$((OFF + 1)) "$P/segment" | head -c "$LEN" >"$P/from-archive"
psql -tA "$DB" -c "SELECT encode(payload, 'base64') FROM messages WHERE id = $ID" | base64 -d >"$P/from-hot"
echo "   message H1234: segment $SEG, $LEN bytes at $OFF of $(wc -c <"$P/segment") uncompressed"
tr '\r' '\n' <"$P/from-archive" | head -3 | sed 's/^/     /'
same=no; cmp -s "$P/from-archive" "$P/from-hot" && same=yes
stop_engine

echo "== 3. next retention run (a restart runs one at once): the partition, archived now, drops"
start_engine 4 2
wait_for 30 '! exists "$LEAF"'
grep -o 'expired partitions dropped.*' run.log | tail -1 | sed 's/^/   log: /' || true
old_archived=$(q "SELECT count(*) FROM archive_index WHERE interface = 'arch' AND received_at < current_date - 29")
echo "   $LEAF dropped; the archive still has $old_archived of its messages"
echo "== search (1.3.4): by control id and by MRN, the hot store and the archive in one"
echo "   \$ ductus search --control-id H1234"
"$BIN" search --control-id H1234 | sed 's/^/     /'
by_control=$("$BIN" search --control-id H1234 --json)
found_control=$(grep -c '"archived": true' <<<"$by_control" || true)
hot_control=$(grep -c '"hot": true' <<<"$by_control" || true)
echo "   \$ ductus search 1000034 --limit 3"
"$BIN" search 1000034 --limit 3 | sed 's/^/     /'
by_key=$("$BIN" search 1000034 --limit 500 --json | grep -c '"id":' || true)
expected_key=$(q "SELECT count(*) FROM archive_index WHERE interface = 'arch' AND ordering_key = '1000034'")
SEARCH_AT=$(q "SELECT to_char(received_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS.US\"Z\"') || ' ' || message_id FROM archive_index WHERE interface = 'arch' AND control_id = 'H1234'")
read -r AT MID <<<"$SEARCH_AT"
read_back=$(api "archive/arch/$MID?received_at=$AT" | grep -c 'H1234' || true)
searched=$(q "SELECT count(*) FROM audit_log WHERE action = 'message.search' AND at > now() - interval '10 minutes' AND detail->>'control_id' = 'H1234'")
echo "== search by content and type (1.3.4b): a scan of at most 31 days, the archive a segment at a time"
FROM=$(date -u -d '35 days ago' +%F); TO=$(date -u -d '25 days ago' +%F)
echo "   \$ ductus search --text '|H1234|' --interface arch --from <35 days ago> --to <25 days ago>"
"$BIN" search --text '|H1234|' --interface arch --from "$FROM" --to "$TO" 2>&1 | sed 's/^/     /'
by_text=$("$BIN" search --text '|H1234|' --interface arch --from "$FROM" --to "$TO" --json)
text_found=$(grep -c '"archived": true' <<<"$by_text" || true)
echo "   \$ ductus search --type 'ADT^*' --interface arch --limit 3"
"$BIN" search --type 'ADT^*' --interface arch --limit 3 2>&1 | sed 's/^/     /'
typed_hot=$("$BIN" search --type 'ADT^*' --interface arch --limit 3 | grep -c 'ADT^A08' || true)
too_long=$("$BIN" search --text H1 --from "$(date -u -d '40 days ago' +%F)" 2>&1 | grep -c "at most 31 days" || true)
stop_engine

echo "== 4. windows deployed (1.3.3): shorter than forever, so they wait for a confirmation"
sed -i 's/^archive: true$/archive: { payloads: 10d, index: 20d }/' "$P/interfaces/arch/interface.yaml"
grep '^archive' "$P/interfaces/arch/interface.yaml" | sed 's/^/   interface.yaml: /'
echo "   \$ ductus validate --database-url ...   (before the deploy: it says they'll wait)"
"$BIN" validate --database-url "$DB" 2>&1 | grep "archive windows" | sed 's/^/     /' || true
told=$("$BIN" validate --database-url "$DB" 2>&1 | grep -c "archive windows payloads 10d, index 20d would delete sooner" || true)
start_engine 5 2
wait_for 30 'grep -q "shorter windows not applied" run.log'
wait_for 30 '[ "$(grep -c "\"last_drop_at\"" <<<"$(api retention)")" -ge 1 ]'
grep -o 'archive: shorter windows not applied.*' run.log | head -1 | cut -c1-160 | sed 's/^/   log: /'
echo "   \$ ductus retention"
"$BIN" retention | sed 's/^/     /'
waited=$(archived)
shown_waiting=$("$BIN" retention | grep -c "needs \`ductus retention confirm\`" || true)
echo "   \$ ductus retention confirm arch"
"$BIN" retention confirm arch | sed 's/^/     /'
wait_for 60 '[ "$(archived)" -eq $LIVE ]'
# Said once the whole purge is done, a moment after its last batch is counted.
wait_for 30 'grep -q "archive: what passed its windows deleted" run.log'
grep -o 'archive: what passed its windows deleted.*' run.log | tail -1 | cut -c1-200 | sed 's/^/   log: /'
echo "   \$ ductus retention"
"$BIN" retention | sed 's/^/     /'
purged_old=$(q "SELECT count(*) FROM archive_index WHERE interface = 'arch' AND received_at < now() - interval '20 days'")
live_read=$(q "SELECT count(*) FROM archive_index WHERE interface = 'arch' AND received_at > now() - interval '1 day' AND segment_id IS NOT NULL")
# The history's month drops whole once it's 20 days (its longest index window) past its end.
OLD_MONTH=$(q "SELECT to_char(current_date - 30, 'YYYYMM')")
month_due=$(q "SELECT date_trunc('month', current_date - 30) + interval '1 month 20 days' <= now()")
month_gone=yes; exists "archive_index_$OLD_MONTH" && month_gone=no
echo "   archive_index_$OLD_MONTH: dropped whole $month_gone (due: $month_due)"
audited=$(q "SELECT count(*) FROM audit_log WHERE action = 'retention.change' AND interface = 'arch' AND detail ? 'archive' AND at > now() - interval '10 minutes'")
stop_engine
"$BIN" token revoke "demo-$$" >/dev/null

fail=""
[ "$kept" = yes ] || fail+=" partition-not-kept"
[ "$kept_why" -ge 1 ] || fail+=" kept-reason-not-shown"
[ "$indexed" = "$((HISTORY + LIVE)) $((HISTORY + LIVE))" ] || fail+=" indexed($indexed)"
[ "$typed" -ge "$HISTORY" ] || fail+=" types-or-status($typed)"
[ "$same" = yes ] || fail+=" read-back-differs"
[ "$old_archived" = "$HISTORY" ] || fail+=" old-archived($old_archived)"
[ "$found_control" = 1 ] && [ "$hot_control" = 0 ] || fail+=" search-control($found_control/$hot_control)"
[ "$by_key" = "$expected_key" ] && [ "$by_key" -gt 0 ] || fail+=" search-key($by_key/$expected_key)"
[ "$read_back" -ge 1 ] || fail+=" archived-read-back"
[ "$searched" -ge 1 ] || fail+=" search-not-audited"
[ "$text_found" = 1 ] || fail+=" search-text($text_found)"
[ "$typed_hot" = 3 ] || fail+=" search-type($typed_hot)"
[ "$too_long" = 1 ] || fail+=" search-31-days($too_long)"
[ "$waited" = "$((HISTORY + LIVE))" ] || fail+=" deleted-while-waiting($waited)"
[ "$shown_waiting" -ge 1 ] || fail+=" waiting-not-shown"
[ "$told" -ge 1 ] || fail+=" validate-didnt-tell"
[ "$purged_old" = 0 ] || fail+=" history-not-purged($purged_old)"
[ "$live_read" = "$LIVE" ] || fail+=" live-payloads($live_read)"
{ [ "$month_due" = f ] || [ "$month_gone" = yes ]; } || fail+=" month-not-dropped"
[ "$audited" -ge 1 ] || fail+=" not-audited($audited)"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; tail -30 "$P/run.log"; exit 1; fi
