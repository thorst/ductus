#!/usr/bin/env bash
# Postgres with Ductus on Linux (packaging/postgres/ductus-postgres-setup.sh), under real systemd,
# a container per server:
#   Ubuntu 24.04: the setup with backups -> run again: nothing changed (and --check says so)
#     -> the engine's package installed -> the setup again fills in its database URL
#     -> the engine on the socket (peer, no password), messages through it
#     -> doctor names the Postgres and its support's end
#     -> a restore of the base backup and the archived log, in a scratch folder: every message there
#   Rocky Linux 9: the setup with --remote (TLS of its own CA, a password), twice
#     -> from the Ubuntu server: verify-full against that CA (psql and the engine's doctor), a
#        wrong password refused, and the plain connection refused (hostssl only).
# BUILD=0 reuses the packages in dist/ (demo-packages.sh's, as CI's packaging job runs it first).
set -euo pipefail

cd "$(dirname "$0")/.."
source scripts/dev/systemd-box.sh
DIST=$PWD/dist
NET=ductus-pgsetup
WORK=$(mktemp -d)
cleanup() {
  docker rm -f ductus-pgsetup-ubuntu ductus-pgsetup-rocky >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
  # The backups are the box's postgres user's (mode 700): removed as root, in a container.
  [ -d "$WORK/backup" ] && docker run --rm -v "$WORK:/w" ubuntu:24.04 rm -rf /w/backup >/dev/null 2>&1
  rm -rf "$WORK"
}
trap cleanup EXIT
cleanup
WORK=$(mktemp -d)

BINARY_VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
PKG=${BINARY_VERSION%%-*}-dev.2
if [ "${BUILD:-1}" = 1 ] || ! ls "$DIST/$PKG"/*.deb >/dev/null 2>&1; then
  echo "== building the packages ($PKG)"
  docker build -q --target packages --build-arg VERSION=$PKG --output "$DIST/$PKG" . >/dev/null
fi

fail=""
check() { # check <name> <condition...>
  local name=$1
  shift
  if ! eval "$@"; then
    fail+=" $name"
    echo "   FAILED: $name"
  fi
}
setup() { # setup <options...>: the script as a site runs it; its output in $out (and indented)
  out=$(on "bash /scripts/ductus-postgres-setup.sh $*" 2>&1) || { echo "$out" | sed 's/^/   | /'; return 1; }
  echo "$out" | sed 's/^/   | /'
}

docker network create "$NET" >/dev/null
BOX_NET=$NET # (box_network would also start a Postgres container: here each box makes its own)
box_images
cp -r examples/adt-relay "$WORK/project" && rm -rf "$WORK/project/.ductus"
mkdir -p "$WORK/backup"

echo "== Ubuntu 24.04: the setup, with backups"
box_start ductus-pgsetup-ubuntu ductus-pkg-ubuntu --hostname ductus-pgsetup-ubuntu \
  -v "$PWD/packaging/postgres:/scripts:ro" -v "$DIST:/dist:ro" -v "$WORK/project:/seed:ro" -v "$WORK/backup:/backup"
UBUNTU=$BOX
start=$SECONDS
setup --backup-to /backup --allow-local-backup
echo "   (first run: $((SECONDS - start)) s)"
check ubuntu-first '[[ "$out" == *"changed: Postgres 16 is set up for Ductus"* ]]'
check ubuntu-base-backup 'on "ls -d /backup/base/*Z/base.tar.gz" >/dev/null 2>&1' # postgres's folder, 700
echo "== again: nothing to change"
setup --backup-to /backup --allow-local-backup
check ubuntu-idempotent '[[ "$out" == *"nothing changed: Postgres 16 is set up for Ductus"* ]] && ! grep -q "^  changed" <<<"$out"'
setup --backup-to /backup --allow-local-backup --check
check ubuntu-check '[[ "$out" == *"0 to change"* ]]'

echo "== the engine's package, then the setup fills in its database"
on "dpkg -i /dist/$PKG/*.deb >/dev/null 2>&1"
setup --backup-to /backup --allow-local-backup
check ubuntu-env '[[ "$out" == *"changed  the engine'"'"'s database in /etc/ductus/ductus.env"* ]]'
check ubuntu-env-url '[ "$(on "grep ^DUCTUS_DATABASE_URL= /etc/ductus/ductus.env")" = "DUCTUS_DATABASE_URL=postgres:///ductus?host=/var/run/postgresql&user=ductus" ]'
on "sed -i 's|^DUCTUS_ENV=prod|DUCTUS_ENV=dev|' /etc/ductus/ductus.env
    cp -r /seed /var/lib/ductus/project && chown -R ductus:ductus /var/lib/ductus/project
    systemctl enable --now ductus 2>/dev/null"
healthy=0
wait_healthy && healthy=1
check ubuntu-engine '[ $healthy = 1 ]'
[ $healthy = 1 ] || on "journalctl -u ductus --no-pager | tail -20"
if [ $healthy = 0 ]; then
  echo "FAIL:$fail (the engine didn't start: nothing more to show)"
  exit 1
fi
on "nohup ductus sink --port 6662 >/tmp/sink.log 2>&1 &"
on "timeout 120 ductus gen --to 127.0.0.1:6661 --count 500 --patients 50 --connections 2 >/tmp/gen.log 2>&1" || true
sleep 2
on "pkill -INT -f 'ductus sink'" || true
sleep 0.5
echo "   sent: $(on "tail -1 /tmp/gen.log")"
psql_u() { on "runuser -u postgres -- psql -X -d ductus -Atc \"$1\""; }
stored=$(psql_u "SELECT count(*) FROM messages")
echo "   stored: $stored messages, over the socket (peer: no password anywhere)"
check ubuntu-stored '[ "$stored" -ge 500 ]'

echo "== doctor names the Postgres and its support's end"
# The settings file as the service reads it (--env-file): not through bash's `.`, which takes the
# URL's `&` for "run in the background".
doctor=$(on "cd /var/lib/ductus/project && runuser -u ductus -- ductus doctor --env-file /etc/ductus/ductus.env --env dev" 2>&1 || true)
grep -E 'settings|DOC01[23]' <<<"$doctor" | sed 's/^/   | /' || echo "$doctor" | tail -20 | sed 's/^/   | /'
check ubuntu-doctor 'grep -E "settings +Postgres 16\.[0-9]+ \(supported until 2028-11-09\)" <<<"$doctor" >/dev/null'

echo "== a restore: the base backup and the archived log, into a scratch folder"
# Everything stored so far is in the archive once the current segment is switched out.
on "systemctl stop ductus"
stored=$(psql_u "SELECT count(*) FROM messages")
segment=$(psql_u "SELECT pg_walfile_name(pg_switch_wal())")
archived=""
for _ in $(seq 1 120); do
  archived=$(psql_u "SELECT last_archived_wal FROM pg_stat_archiver")
  [[ -n "$archived" && ! "$archived" < "$segment" ]] && break
  sleep 0.5
done
echo "   the log is archived up to $archived (the last segment written: $segment)"
restore=$(on 'set -e
  base=$(ls -d /backup/base/*Z | sort | tail -1)
  mkdir -p /tmp/restore && chown postgres:postgres /tmp/restore && chmod 700 /tmp/restore
  runuser -u postgres -- tar -xzf "$base/base.tar.gz" -C /tmp/restore
  printf "restore_command = '"'"'test -d /backup/wal || exit 255; gunzip -c /backup/wal/%%f.gz >%%p'"'"'\n" >>/tmp/restore/postgresql.auto.conf
  runuser -u postgres -- touch /tmp/restore/recovery.signal
  runuser -u postgres -- /usr/lib/postgresql/16/bin/pg_ctl -D /tmp/restore -l /tmp/restore.log -w -t 120 \
    -o "-p 5499 -c archive_mode=off -c config_file=/etc/postgresql/16/main/postgresql.conf -c data_directory=/tmp/restore -c hba_file=/etc/postgresql/16/main/pg_hba.conf -c ident_file=/etc/postgresql/16/main/pg_ident.conf -c external_pid_file=/tmp/restore.pid" start >/dev/null
  for _ in $(seq 1 120); do
    [ "$(runuser -u postgres -- psql -X -p 5499 -d ductus -Atc "SELECT pg_is_in_recovery()")" = f ] && break
    sleep 0.5
  done
  runuser -u postgres -- psql -X -p 5499 -d ductus -Atc "SELECT count(*) FROM messages"
  runuser -u postgres -- /usr/lib/postgresql/16/bin/pg_ctl -D /tmp/restore -m fast stop >/dev/null' 2>&1 | tail -1)
echo "   live: $stored messages; restored: $restore"
check ubuntu-restore '[ "$restore" = "$stored" ]'

echo "== Rocky Linux 9: the setup for engines on other servers (TLS, a password)"
SUBNET=$(docker network inspect "$NET" -f '{{(index .IPAM.Config 0).Subnet}}')
echo "rocky-demo-pw-1" >"$WORK/pw"
box_start ductus-pgsetup-rocky ductus-pkg-rocky --hostname ductus-pgsetup-rocky \
  -v "$PWD/packaging/postgres:/scripts:ro" -v "$WORK/pw:/pw:ro"
start=$SECONDS
setup --remote "$SUBNET" --password-file /pw --tls-name ductus-pgsetup-rocky
echo "   (first run: $((SECONDS - start)) s)"
check rocky-first '[[ "$out" == *"changed: Postgres 16 is set up for Ductus"* ]]'
setup --remote "$SUBNET" --password-file /pw --tls-name ductus-pgsetup-rocky
check rocky-idempotent '[[ "$out" == *"nothing changed: Postgres 16 is set up for Ductus"* ]]'

echo "== from the Ubuntu server: verify-full against the Rocky server's CA"
docker cp ductus-pgsetup-rocky:/var/lib/pgsql/data/ductus-ca.crt "$WORK/db-ca.pem"
docker cp "$WORK/db-ca.pem" "$UBUNTU:/tmp/db-ca.pem"
BOX=$UBUNTU
remote="postgres://ductus:rocky-demo-pw-1@ductus-pgsetup-rocky/ductus?sslmode=verify-full&sslrootcert=/tmp/db-ca.pem"
tls=$(on "psql -X '$remote' -Atc 'SELECT version, ssl FROM pg_stat_ssl WHERE pid = pg_backend_pid()'" 2>&1)
echo "   psql: $tls"
check rocky-tls '[[ "$tls" == TLSv1.3\|t || "$tls" == TLSv1.2\|t ]]'
doctor=$(on "cd /var/lib/ductus/project && DUCTUS_DATABASE_URL='$remote' ductus doctor --env dev" 2>&1 || true)
grep -E 'login|tls|TLS|settings' <<<"$doctor" | sed 's/^/   | /' || echo "$doctor" | tail -20 | sed 's/^/   | /'
check rocky-doctor 'grep -E "verified" <<<"$doctor" >/dev/null && grep -E "Postgres 16\." <<<"$doctor" >/dev/null'
wrong=$(on "psql -X 'postgres://ductus:wrong@ductus-pgsetup-rocky/ductus?sslmode=verify-full&sslrootcert=/tmp/db-ca.pem' -c 'SELECT 1'" 2>&1 || true)
check rocky-wrong-password 'grep -q "password authentication failed" <<<"$wrong"'
plain=$(on "psql -X 'postgres://ductus:rocky-demo-pw-1@ductus-pgsetup-rocky/ductus?sslmode=disable' -c 'SELECT 1'" 2>&1 || true)
check rocky-plain-refused 'grep -q "no pg_hba.conf entry" <<<"$plain"'
echo "   a wrong password: $(tail -1 <<<"$wrong" | sed 's/.*FATAL: *//')"
echo "   without TLS: $(tail -1 <<<"$plain" | sed 's/.*FATAL: *//')"

if [ -n "$fail" ]; then
  echo "FAIL:$fail"
  exit 1
fi
echo "PASS"
