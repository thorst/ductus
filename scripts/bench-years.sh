#!/usr/bin/env bash
# Seven years of archive (1.3.10): what finding a message, purging and everything else cost with
# YEARS years of them. In a database of its own, `ductus_years`, that `drop` deletes.
#
#   bash scripts/bench-years.sh load      # a month through the real engine, then copied back in time
#   bash scripts/bench-years.sh search    # by MRN, by MRN and dates, by control id
#   bash scripts/bench-years.sh text      # by content: a scan of 31 days
#   bash scripts/bench-years.sh idle      # the start, the pages that read the archive, the hourly run
#   bash scripts/bench-years.sh purge     # six years of one interface's rows, then whole months
#   bash scripts/bench-years.sh drop
#
# The load: MONTHLY messages a month (600,000: 20,000 a day), three in four of them `years-adt`'s, the rest
# `years-lab`'s. They go in over MLLP and are archived by the engine's own task, so segments and
# index rows are real; each earlier month is a copy with its times spread over that month, ids of
# its own, control ids of its own, and four in five of its patients its own (one in five comes back
# every month). `search` and `text` take COLD='<a command that drops the system's file cache>'. Not
# a pass/fail demo. Needs about 20 GB where Postgres keeps its data; psql, curl.
set -euo pipefail
source "$(dirname "${BASH_SOURCE[0]}")/dev/db.sh"

BIN=$(realpath "${BIN:-${CARGO_TARGET_DIR:-target}/release/ductus}")
ADMIN=$DUCTUS_DATABASE_URL
export DUCTUS_DATABASE_URL=${DUCTUS_DATABASE_URL%/*}/ductus_years DUCTUS_API_URL=http://127.0.0.1:7798 PGTZ=UTC
MONTHLY=${MONTHLY:-600000}
YEARS=${YEARS:-7}
MONTHS=$((YEARS * 12))
P=${YEARS_DIR:-$HOME/ductus-years}
q() { psql -v ON_ERROR_STOP=1 -qtA "$DUCTUS_DATABASE_URL" -c "$1"; }
ENGINE=""
start_engine() { # start_engine [VAR=value...]
  : >"$P/run.log"
  (cd "$P" && exec env "$@" "$BIN" run >>"$P/run.log" 2>&1) &
  ENGINE=$!
  until grep -q "started interfaces=" "$P/run.log"; do kill -0 $ENGINE || { cat "$P/run.log"; exit 1; }; sleep 0.1; done
}
stop_engine() { [ -z "$ENGINE" ] || { kill -INT $ENGINE 2>/dev/null || true; wait $ENGINE 2>/dev/null || true; ENGINE=""; }; }
trap stop_engine EXIT
project() { # project <the archive's windows, both interfaces> <years-lab's own, or "">
  mkdir -p "$P/interfaces/years-adt" "$P/interfaces/years-lab"
  printf 'retention: 7w\napi: { listen: 127.0.0.1:7798 }\n' >"$P/ductus.yaml"
  local n=0 name
  for name in years-adt years-lab; do
    local windows=$1
    [ $name = years-lab ] && [ -n "${2:-}" ] && windows=$2
    cat >"$P/interfaces/$name/interface.yaml" <<YAML
name: $name
source: { mllp: { port: $((6780 + n)) } }
ordering: { key: PID-3.1 }
durability: relaxed
destinations: { out: { file: { dir: out/$name, flush: false } } }
archive: $windows
YAML
    n=$((n + 1))
  done
}

load() {
  psql -q "$ADMIN" -c "CREATE DATABASE ductus_years"
  project true
  start_engine
  stop_engine
  # Room below for the copies' ids: they came earlier, so theirs are lower.
  q "SELECT setval(pg_get_serial_sequence('messages', 'id'), $((MONTHLY * (MONTHS + 2))))" >/dev/null
  q "SELECT setval('archive_segments_id_seq', 10000000)" >/dev/null
  start_engine DUCTUS_TEST_ARCHIVE_AFTER=2
  echo "== a month through the engine: $MONTHLY messages"
  "$BIN" gen --to 127.0.0.1:6780 --count $((MONTHLY * 3 / 4)) --patients 30000 --connections 16 | tail -1 &
  "$BIN" gen --to 127.0.0.1:6781 --count $((MONTHLY / 4)) --patients 10000 --connections 8 --offset 5000000 | tail -1 &
  wait %2 %3
  until [ "$(q "SELECT coalesce(sum(messages), 0) FROM archive_progress")" -ge "$MONTHLY" ]; do kill -0 $ENGINE; sleep 1; done
  stop_engine
  q "CREATE UNLOGGED TABLE t_index AS
       SELECT (row_number() OVER (PARTITION BY interface ORDER BY message_id) - 1)::float8
              / count(*) OVER (PARTITION BY interface) AS f, * FROM archive_index"
  q "CREATE UNLOGGED TABLE t_segments AS
       SELECT i.f0, i.f1, s.* FROM archive_segments s
       JOIN (SELECT segment_id, min(f) f0, max(f) f1 FROM t_index GROUP BY 1) i ON i.segment_id = s.id"
  echo "== copied into the $MONTHS months before it"
  export -f q copy_month 2>/dev/null
  export MONTHLY MONTHS
  seq 1 $MONTHS | xargs -P 4 -I{} bash -c 'copy_month {}'
  q "INSERT INTO archive_months (month, interface, messages, segments, raw_bytes, stored_bytes)
     SELECT date_trunc('month', s.received_from AT TIME ZONE 'UTC')::date, s.interface, sum(s.messages), count(*),
            sum(s.raw_bytes), sum(octet_length(s.data)) FROM archive_segments s GROUP BY 1, 2
     ON CONFLICT (month, interface) DO NOTHING"
  q "UPDATE archive_progress p SET messages = m.n, segments = m.s, raw_bytes = m.r, stored_bytes = m.b
     FROM (SELECT interface, sum(messages) n, sum(segments) s, sum(raw_bytes) r, sum(stored_bytes) b
           FROM archive_months GROUP BY 1) m WHERE m.interface = p.interface"
  q "DROP TABLE t_index; "; q "DROP TABLE t_segments"
  q "VACUUM (ANALYZE) archive_index"; q "VACUUM (ANALYZE) archive_segments"
  size
}
# Month <k> before the real one.
copy_month() {
  q "SET synchronous_commit = off;
     SELECT ductus_create_archive_partition('archive_segments', (date_trunc('month', now()) - interval '$1 months')::date);
     SELECT ductus_create_archive_partition('archive_index', (date_trunc('month', now()) - interval '$1 months')::date);
     WITH m AS (SELECT date_trunc('month', now()) - interval '$1 months' AS a, date_trunc('month', now()) - interval '$1 months' + interval '1 month' AS b)
     INSERT INTO archive_segments (id, interface, received_from, received_to, messages, raw_bytes, format, data, kinds)
     SELECT id - $1 * 100000, interface, a + f0 * (b - a), a + f1 * (b - a), messages, raw_bytes, format, data, kinds
     FROM t_segments, m ORDER BY id;
     WITH m AS (SELECT date_trunc('month', now()) - interval '$1 months' AS a, date_trunc('month', now()) - interval '$1 months' + interval '1 month' AS b)
     INSERT INTO archive_index (received_at, interface, message_id, ordering_key, control_id, status, message_type,
                                segment_id, seg_offset, length)
     SELECT a + f * (b - a), interface, message_id - $1::bigint * $MONTHLY,
            CASE WHEN right(ordering_key, 1) IN ('0', '5') THEN ordering_key
                 ELSE (ordering_key::bigint + $1 * 10000000::bigint)::text END,
            control_id || '-' || $1, status, message_type, segment_id - $1 * 100000, seg_offset, length
     FROM t_index, m ORDER BY f" >/dev/null
}
size() {
  q "SELECT 'archive: ' || to_char(sum(messages), 'FM999,999,999') || ' messages in ' || count(DISTINCT month) || ' months, '
            || sum(segments) || ' segments, ' || pg_size_pretty(sum(raw_bytes)) || ' as received, '
            || pg_size_pretty(sum(stored_bytes)) || ' stored' FROM archive_months"
  q "SELECT p || ': ' || pg_size_pretty(sum(pg_total_relation_size(i.inhrelid)))
     FROM (VALUES ('archive_index'), ('archive_segments')) v(p) JOIN pg_inherits i ON i.inhparent = p::regclass GROUP BY p"
}

api_time() { # api_time <path?query>: milliseconds
  curl -s -o "$P/answer.json" -w '%{time_total} %{http_code}\n' -H "Authorization: Bearer $TOKEN" "$DUCTUS_API_URL/api/v1/$1" |
    awk '$2 != 200 { print "HTTP " $2 > "/dev/stderr"; exit 1 } { printf "%.1f\n", $1 * 1000 }'
}
spread() { sort -n | awk '{ v[NR] = $1 } END { printf "p50 %.0f ms, p95 %.0f ms, worst %.0f ms (%d requests)\n", v[int((NR + 1) / 2)], v[int(NR * 0.95 + 0.5)], v[NR], NR }'; }
with_token() {
  TOKEN=$("$BIN" token create "bench-years-$$" --role operator --permission payloads 2>/dev/null)
  export DUCTUS_API_TOKEN=$TOKEN
  trap 'stop_engine; "$BIN" token revoke "bench-years-$$" >/dev/null 2>&1 || true' EXIT
}
searches() { # searches <what> <query with KEY, ID, FROM, TO> <the sample>
  local key id from to
  while IFS='|' read -r key id from to; do
    api_time "search?$(sed "s/KEY/$key/; s/ID/$id/; s/FROM/$from/; s/TO/$to/" <<<"$2")"
  done <"$3" | spread | sed "s/^/   $1: /"
}
search() {
  with_token
  # 100 archived messages from all over the years: each one's patient, control id, and a month around it.
  q "SELECT ordering_key, control_id, to_char(received_at - interval '15 days', 'YYYY-MM-DD\"T00:00:00Z\"'),
            to_char(received_at + interval '15 days', 'YYYY-MM-DD\"T00:00:00Z\"')
     FROM archive_index TABLESAMPLE SYSTEM (0.02) WHERE received_at < now() - interval '40 days' ORDER BY random() LIMIT 300" >"$P/sample.all"
  head -100 "$P/sample.all" >"$P/a"; sed -n 101,200p "$P/sample.all" >"$P/b"; sed -n 201,300p "$P/sample.all" >"$P/c"
  # Postgres's own cache is small here; the operating system's is dropped when it may be.
  if [ -n "${COLD:-}" ]; then sync; eval "$COLD"; echo "== from disk (the system's cache dropped)"; else echo "== searches, each patient's first"; fi
  start_engine
  searches "MRN and a month's dates" "key=KEY&from=FROM&to=TO&limit=50" "$P/a"
  searches "MRN, any date" "key=KEY&limit=50" "$P/b"
  searches "control id" "control_id=ID&limit=50" "$P/c"
  echo "== the same again, in memory"
  searches "MRN and a month's dates" "key=KEY&from=FROM&to=TO&limit=50" "$P/a"
  searches "MRN, any date" "key=KEY&limit=50" "$P/b"
  searches "control id" "control_id=ID&limit=50" "$P/c"
  stop_engine
}
text() { # a text no message has, so every message of the 31 days is read
  with_token
  start_engine
  if [ -n "${COLD:-}" ]; then sync; eval "$COLD"; fi
  local t0 pass; for pass in first again; do
    t0=$(date +%s%N)
    "$BIN" search --text NOSUCHTEXT --from "$(date -u -d '80 days ago' +%F)" --to "$(date -u -d '49 days ago' +%F)" >"$P/text.out"
    echo "   a text over 31 days, $pass: $((($(date +%s%N) - t0) / 1000000)) ms ($(tail -1 "$P/text.out"))"
  done
  stop_engine
}
idle() {
  with_token
  local n; for n in 1 2 3; do
    local t0; t0=$(date +%s%N); start_engine; echo "   start $n, to 'started': $((($(date +%s%N) - t0) / 1000000)) ms"
    [ $n = 3 ] || stop_engine
  done
  for path in retention retention/upcoming storage database interfaces; do
    echo "   GET /$path: $(for _ in 1 2 3 4 5; do api_time $path; done | spread)"
  done
  stop_engine; sleep 2
  # What the engine asks the database by itself in its first minute, its first hourly run (5 s after
  # the start) in it, and in the minute after.
  local a b c; a=$(asked); start_engine; sleep 60; b=$(asked); sleep 60; c=$(asked)
  echo "   its first minute: $(differ "$a" "$b")"; echo "   the next: $(differ "$b" "$c")"
  stop_engine
}
asked() { q "SELECT xact_commit, tup_returned + tup_fetched, blks_read + blks_hit, round(active_time) FROM pg_stat_database WHERE datname = current_database()"; }
differ() { awk -F'|' 'NR == 1 { split($0, a, "|") } NR == 2 { printf "%d transactions, %d rows read, %d pages, %.1f s busy\n", $1 - a[1], $2 - a[2], $3 - a[3], ($4 - a[4]) / 1000 }' <<<"$1"$'\n'"$2"; }
dead() { q "SELECT 'live ' || sum(n_live_tup) || ', dead ' || sum(n_dead_tup) || ', autovacuums ' || sum(autovacuum_count) FROM pg_stat_user_tables WHERE relname ~ '^archive_(index|segments)_'"; }
purge() {
  with_token
  echo "== years-lab keeps a year: six years of its rows go, one at a time beside years-adt's"
  echo "   before: $(dead)"
  project true "{ payloads: 1y, index: 1y }"
  start_engine
  "$BIN" retention confirm years-lab | sed 's/^/   /'
  watch_purge years-lab
  stop_engine
  echo "== years-adt keeps two years: months whole"
  project "{ payloads: 2y, index: 2y }" "{ payloads: 1y, index: 1y }"
  start_engine
  "$BIN" retention confirm years-adt | sed 's/^/   /'
  watch_purge years-adt
  size
  stop_engine
}
watch_purge() { # until <interface>'s purge is done, live messages beside it
  local t0; t0=$(date +%s)
  "$BIN" gen --to 127.0.0.1:6780 --count $((${PURGE_LIVE:-60} * 50)) --rate 50 --patients 500 --connections 4 | tail -1 | sed 's/^/   beside it, /' &
  local gen=$!
  until [ -n "$(q "SELECT purged_at FROM archive_progress WHERE interface = '$1'")" ]; do kill -0 $ENGINE; sleep 1; done
  echo "   purged in $(($(date +%s) - t0)) s"
  grep -o 'archive: what passed its windows deleted.*' "$P/run.log" | sed 's/months=\(.\{60\}\)[^ ].*index_rows/months=\1... index_rows/; s/^/   log: /'
  echo "   after: $(dead)"
  wait $gen
}

case ${1:-} in
  load) load ;;
  size) size ;;
  search) search ;;
  text) text ;;
  idle) idle ;;
  purge) purge ;;
  drop) psql -q "$ADMIN" -c "DROP DATABASE ductus_years"; rm -rf "$P" ;;
  *) sed -n 2,20p "$0"; exit 1 ;;
esac
