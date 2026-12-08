#!/usr/bin/env bash
# Postgres for Ductus, on this Linux server: for a site without a DBA to set one up.
#
#   sudo bash ductus-postgres-setup.sh [options]
#
# Installs the distribution's own PostgreSQL (its packages, so its patches come with the
# system's updates), sets it up for the engine, and says what it did. Run it again whenever: it
# changes only what differs from what it would set up, and says "nothing changed" when that's
# all. Every step is in docs/install/postgres-with-ductus.md, so a DBA can do it by hand instead.
#
#   1. Postgres: apt's `postgresql` (Ubuntu 22.04+: 14, 16, ...; Debian 12+: 15, 17), or on RHEL 9
#      and its rebuilds the `postgresql:16` module stream (the default stream, 13, is too old).
#   2. Settings: one file of ours, conf.d/ductus.conf, sized from this server's memory; a restart
#      when it changed.
#   3. The login: role `ductus` and database `ductus` it owns. The engine on this server connects
#      over the Unix socket as the `ductus` system user (peer: no password), our pg_hba.conf lines.
#   4. --remote CIDR: engines on other servers too, over TLS (a certificate of this server's own
#      if it has none) with a password (--password-file), from those addresses only.
#   5. --backup-to DIR: continuous archiving of the write-ahead log to DIR/wal (gzipped), and a base backup
#      to DIR/base now and every Sunday (a systemd timer), the last two kept: a restore to any
#      moment since the older one. DIR must be another machine's disk (an NFS or SMB mount):
#      a backup on this server's own disk doesn't survive it (--allow-local-backup to say you know).
#   6. The engine's settings: /etc/ductus/ductus.env's database URL, if it's still the template's.
#
# Options:
#   --remote CIDR          also accept engines from CIDR (e.g. 10.20.0.0/24), TLS and password only
#   --password-file FILE   the `ductus` login's password (first line), for --remote
#   --tls-name NAME        the name engines connect by, on the certificate made (default: hostname -f)
#   --backup-to DIR        archive and back up to DIR (a mount of another machine's disk)
#   --allow-local-backup   accept a DIR on this server's own disks (tests; a second disk)
#   --memory-share N       the percent of this server's memory for Postgres's own cache (25)
#   --disk ssd|hdd         what the database's disk is (ssd: SSD, NVMe, or a cloud disk)
#   --check                say what would change, change nothing (exit 1 if something would)
#
# Exit 0 when set up (or nothing to change), 1 on a failure or, with --check, a change to make,
# 2 for a wrong option.
set -euo pipefail

SETUP_VERSION=2 # what our files say they were written by; bump when what we write changes
remote="" password_file="" tls_name="" backup="" allow_local=0 share=25 disk=ssd check=0
while [ $# -gt 0 ]; do
  case $1 in
  --remote) remote=${2:?--remote CIDR}; shift ;;
  --password-file) password_file=${2:?--password-file FILE}; shift ;;
  --tls-name) tls_name=${2:?--tls-name NAME}; shift ;;
  --backup-to) backup=${2:?--backup-to DIR}; shift ;;
  --allow-local-backup) allow_local=1 ;;
  --memory-share) share=${2:?--memory-share N}; shift ;;
  --disk) disk=${2:?--disk ssd|hdd}; shift ;;
  --check) check=1 ;;
  -h | --help) sed -n '2,/^set -euo/p' "$0" | sed '$d; s/^# \{0,1\}//'; exit 0 ;;
  *) echo "unknown option $1 (--help lists them)" >&2; exit 2 ;;
  esac
  shift
done
[[ "$share" =~ ^[0-9]+$ ]] && [ "$share" -ge 5 ] && [ "$share" -le 60 ] || { echo "--memory-share is a percent from 5 to 60" >&2; exit 2; }
[[ "$disk" == ssd || "$disk" == hdd ]] || { echo "--disk is ssd or hdd" >&2; exit 2; }
if [ -n "$remote" ]; then
  [[ "$remote" =~ ^[0-9a-fA-F.:]+/[0-9]+$ ]] || { echo "--remote takes addresses as CIDR (10.20.0.0/24, 10.20.0.5/32)" >&2; exit 2; }
  [ -n "$password_file" ] || { echo "--remote needs --password-file: engines on other servers log in with a password" >&2; exit 2; }
  [ -r "$password_file" ] || { echo "can't read $password_file" >&2; exit 2; }
fi
[ "$(id -u)" = 0 ] || { echo "run it as root (sudo bash $0)" >&2; exit 1; }

changed=0
say() { printf '  %-8s %s\n' "$1" "$2"; }
did() { # did WHAT: a change made (or, with --check, to make)
  changed=$((changed + 1))
  if [ $check = 1 ]; then say "would" "$1"; else say "changed" "$1"; fi
}
ok() { say "ok" "$1"; }
fail() { echo "FAILED: $*" >&2; exit 1; }
# write FILE MODE OWNER: stdin into FILE when it differs; true when it did (or would).
write() {
  local file=$1 mode=$2 owner=$3 new
  new=$(cat)
  if [ -f "$file" ] && [ "$(cat "$file")" = "$new" ] && [ "$(stat -c '%a %U' "$file")" = "$mode ${owner%%:*}" ]; then
    return 1
  fi
  if [ $check = 0 ]; then
    mkdir -p "$(dirname "$file")"
    printf '%s\n' "$new" >"$file.ductus-new"
    chmod "$mode" "$file.ductus-new" && chown "$owner" "$file.ductus-new"
    mv "$file.ductus-new" "$file"
  fi
  return 0
}

# --- 1. Postgres, the distribution's ---------------------------------------------------------
. /etc/os-release
family=""
case " ${ID:-} ${ID_LIKE:-} " in
*" debian "* | *" ubuntu "*) family=debian ;;
*" rhel "* | *" fedora "* | *" centos "*) family=rhel ;;
esac
[ -n "$family" ] || fail "this script knows Debian, Ubuntu and RHEL 9 or later and its rebuilds, not ${PRETTY_NAME:-this system}: set Postgres up by hand (docs/install/postgres-with-ductus.md)"
echo "== Postgres on $PRETTY_NAME"

not_yet() { # --check on a server without Postgres: everything else follows from installing it
  did "$1"
  echo "  (Postgres isn't installed yet: a first run installs it and sets up everything after it)"
  echo "$changed to change"
  exit 1
}
if [ $family = debian ]; then
  if dpkg-query -W -f '${Status}' postgresql 2>/dev/null | grep -q 'ok installed'; then
    ok "postgresql installed (apt)"
  else
    [ $check = 1 ] && not_yet "install postgresql (apt)"
    did "install postgresql (apt)"
    if [ $check = 0 ]; then
      DEBIAN_FRONTEND=noninteractive apt-get update -qq
      # (debconf's "delaying package configuration" note, on systems without apt-utils, left out)
      DEBIAN_FRONTEND=noninteractive apt-get install -y -qq postgresql </dev/null >/dev/null 2> >(grep -v '^debconf: ' >&2)
    fi
  fi
  major=$(ls /etc/postgresql 2>/dev/null | sort -n | tail -1)
  conf_dir=/etc/postgresql/$major/main
  data_dir=/var/lib/postgresql/$major/main
  bin=/usr/lib/postgresql/$major/bin
  service=postgresql@$major-main
else
  # RHEL 9's default module stream is 13, out of support and too old for the engine (14+).
  if rpm -q postgresql-server >/dev/null 2>&1; then
    ok "postgresql-server installed (dnf)"
  else
    [ $check = 1 ] && not_yet "install postgresql-server (dnf; the postgresql:16 module stream on RHEL 9)"
    did "install postgresql-server (dnf; the postgresql:16 module stream on RHEL 9)"
    if [ $check = 0 ]; then
      if dnf -q module list postgresql 2>/dev/null | grep -qE '^postgresql +16 '; then
        dnf -y -q module reset postgresql >/dev/null
        dnf -y -q module enable postgresql:16 >/dev/null
      fi
      dnf -y -q install postgresql-server >/dev/null
    fi
  fi
  data_dir=/var/lib/pgsql/data
  conf_dir=$data_dir
  bin=/usr/bin
  service=postgresql
  if [ ! -f "$data_dir/PG_VERSION" ]; then
    [ $check = 1 ] && not_yet "initialize the database cluster ($data_dir)"
    did "initialize the database cluster ($data_dir)"
    postgresql-setup --initdb >/dev/null 2>&1 || fail "initdb failed: /var/lib/pgsql/initdb_postgresql.log says why"
  fi
  major=$(cat "$data_dir/PG_VERSION")
fi
[ "$major" -ge 14 ] 2>/dev/null || fail "this system's Postgres is ${major:-unknown}; the engine needs 14 or later (install PostgreSQL's own packages: postgresql.org/download)"
ok "Postgres $major (data in $data_dir)"

if [ $check = 0 ]; then
  if ! systemctl is-enabled --quiet "$service" 2>/dev/null; then
    did "enable the $service service (starts with the server)"
    systemctl enable -q "$service"
  fi
  if ! systemctl is-active --quiet "$service"; then
    did "start the $service service"
    systemctl start "$service"
  fi
fi
psql_() { runuser -u postgres -- "$bin/psql" -X -q -v ON_ERROR_STOP=1 "$@"; }
for _ in $(seq 1 60); do runuser -u postgres -- "$bin/pg_isready" -q 2>/dev/null && break; sleep 0.5; done

# --- 2. Settings: conf.d/ductus.conf ----------------------------------------------------------
memory_kb=$(awk '/^MemTotal:/ { print $2 }' /proc/meminfo)
mb() { echo "$(($1 / 1024))MB"; }
shared=$((memory_kb * share / 100))
cache=$((memory_kb / 2))
restart=0
settings() {
  echo "# Written by ductus-postgres-setup.sh (setup $SETUP_VERSION): every run rewrites this file."
  echo "# Your own changes go in a file of your own in this folder, read after this one by name"
  echo "# (zz-local.conf). What each line is for: docs/install/postgres-with-ductus.md."
  echo
  echo "# Postgres's own cache: $share% of this server's $(mb "$memory_kb") (--memory-share). A restart applies it."
  echo "shared_buffers = $(mb $shared)"
  echo "# The planner's guess of what is cached (Postgres's and the system's): half the memory."
  echo "effective_cache_size = $(mb $cache)"
  if [ "$disk" = ssd ]; then
    echo "# SSD, NVMe or a cloud disk (--disk ssd): random reads cost about what sequential ones do."
    echo "random_page_cost = 1.1"
    echo "effective_io_concurrency = 200"
  fi
  echo "# Commits wait for the disk: a strict ACK means the message is on it. (Postgres's default.)"
  echo "synchronous_commit = on"
  if [ -n "$remote" ]; then
    echo
    echo "# Engines on other servers (--remote $remote): every address, TLS required (pg_hba.conf)."
    echo "listen_addresses = '*'"
    echo "ssl = on"
    echo "ssl_cert_file = '$conf_dir/ductus-server.crt'"
    echo "ssl_key_file = '$conf_dir/ductus-server.key'"
  fi
  if [ -n "$backup" ]; then
    echo
    echo "# Continuous archiving to $backup/wal (--backup-to): each finished 16 MB segment, and at"
    echo "# least once a minute (archive_timeout), so a restore loses at most the last minute."
    echo "archive_mode = on"
    echo "archive_command = '/usr/local/sbin/ductus-postgres-archive %p %f'"
    echo "archive_timeout = 60"
  fi
}
conf=$conf_dir/conf.d/ductus.conf
if [ $family = rhel ] && ! grep -qE "^include_dir *= *'conf\.d'" "$conf_dir/postgresql.conf"; then
  did "read conf.d/ from postgresql.conf (include_dir, at its end so the folder's files win)"
  [ $check = 0 ] && printf "\n# Added by ductus-postgres-setup.sh: the files in conf.d/ (ductus.conf, yours).\ninclude_dir = 'conf.d'\n" >>"$conf_dir/postgresql.conf"
  restart=1
fi
if settings | write "$conf" 644 postgres:postgres; then
  did "settings in $conf"
  [ $check = 0 ] && chown postgres:postgres "$conf_dir/conf.d"
  restart=1
else
  ok "settings in $conf"
fi

# --- 4 (before the restart). TLS for engines on other servers --------------------------------
if [ -n "$remote" ]; then
  # A small CA of this server's own signs its certificate, for the name engines connect by; the
  # engines trust that CA (`sslrootcert`, a copy of ductus-ca.crt). Two certificates, not one
  # self-signed: rustls (the engine's TLS) refuses a CA's certificate presented as a server's.
  # Kept while it carries the name and has more than 30 days left; then made again from the same
  # CA, so engines need nothing new. A certificate from your own CA can replace the server's
  # (the same two files; engines then trust that CA).
  name=${tls_name:-$(hostname -f 2>/dev/null || cat /proc/sys/kernel/hostname)}
  if [ $check = 0 ] && ! command -v openssl >/dev/null; then
    did "install openssl (to make the certificates)"
    if [ $family = debian ]; then DEBIAN_FRONTEND=noninteractive apt-get install -y -qq openssl </dev/null >/dev/null; else dnf -y -q install openssl >/dev/null; fi
  fi
  ca=$conf_dir/ductus-ca.crt ca_key=$conf_dir/ductus-ca.key
  crt=$conf_dir/ductus-server.crt key=$conf_dir/ductus-server.key
  if [ -f "$crt" ] && openssl x509 -in "$crt" -noout -checkhost "$name" 2>/dev/null | grep -q 'does match' \
    && openssl x509 -in "$crt" -noout -checkend $((30 * 86400)) >/dev/null; then
    ok "TLS certificate for $name ($crt, until $(openssl x509 -in "$crt" -noout -enddate | cut -d= -f2))"
  else
    did "a TLS certificate for $name, 2 years, signed by this server's own CA ($ca, 10 years)"
    if [ $check = 0 ]; then
      if [ ! -f "$ca" ] || ! openssl x509 -in "$ca" -noout -checkend $((365 * 86400)) >/dev/null; then
        openssl req -x509 -newkey rsa:3072 -sha256 -days 3650 -nodes -subj "/CN=Ductus Postgres CA $(hostname)" \
          -addext "basicConstraints=critical,CA:TRUE" -addext "keyUsage=critical,keyCertSign,cRLSign" \
          -keyout "$ca_key" -out "$ca" 2>/dev/null
      fi
      openssl req -new -newkey rsa:3072 -nodes -subj "/CN=$name" -keyout "$key" -out "$crt.csr" 2>/dev/null
      printf 'basicConstraints=critical,CA:FALSE\nkeyUsage=critical,digitalSignature,keyEncipherment\nextendedKeyUsage=serverAuth\nsubjectAltName=DNS:%s\n' "$name" >"$crt.ext"
      openssl x509 -req -in "$crt.csr" -CA "$ca" -CAkey "$ca_key" -CAcreateserial -sha256 -days 730 \
        -extfile "$crt.ext" -out "$crt" 2>/dev/null
      rm -f "$crt.csr" "$crt.ext" "$conf_dir/ductus-ca.srl"
      chown postgres:postgres "$ca" "$ca_key" "$crt" "$key"
      chmod 600 "$ca_key" "$key" && chmod 644 "$ca" "$crt"
    fi
    restart=1
  fi
fi

# --- 5 (before the restart). Archiving: the command, the folders ------------------------------
if [ -n "$backup" ]; then
  if [ $check = 0 ]; then mkdir -p "$backup/wal" "$backup/base"; fi
  if [ $allow_local = 0 ] && [ -d "$backup" ]; then
    mount_of() { df --output=target "$1" | tail -1; }
    fstype=$(df --output=fstype "$backup" | tail -1)
    if [ "$(mount_of "$backup")" = "$(mount_of "$data_dir")" ] || ! [[ "$fstype" =~ ^(nfs|nfs4|cifs|smb3|fuse\.sshfs)$ ]]; then
      fail "$backup is on this server's own disk ($fstype, mounted at $(mount_of "$backup")): a backup there is lost with the server. Mount a share from another machine there (NFS or SMB), or say you know with --allow-local-backup"
    fi
  fi
  if [ $check = 0 ] && [ "$(stat -c %U "$backup/wal")" != postgres ]; then
    chown postgres:postgres "$backup/wal" "$backup/base" || fail "postgres must own $backup/wal and $backup/base (on NFS, the export's root_squash can refuse chown: create them as the postgres user's id there)"
    chmod 700 "$backup/wal" "$backup/base"
  fi
  # A segment is gzipped (one closed by archive_timeout is mostly zeros) under another name,
  # flushed, then renamed: the archive never holds half a file, and the same segment archived twice
  # (after a crash) is accepted only if identical.
  if write /usr/local/sbin/ductus-postgres-archive 755 root:root <<EOF; then
#!/bin/sh
# Written by ductus-postgres-setup.sh (setup $SETUP_VERSION): Postgres's archive_command, %p %f.
set -e
dest=$backup/wal
if [ -f "\$dest/\$2.gz" ]; then
  gunzip -c "\$dest/\$2.gz" | cmp -s "\$1" - && exit 0
  echo "\$2 is already archived and differs: look at \$dest before going on" >&2
  exit 1
fi
gzip -1 -c "\$1" >"\$dest/\$2.part"
sync "\$dest/\$2.part"
mv "\$dest/\$2.part" "\$dest/\$2.gz"
EOF
    did "archive command /usr/local/sbin/ductus-postgres-archive (to $backup/wal)"
  else
    ok "archive command /usr/local/sbin/ductus-postgres-archive"
  fi
fi

if [ $restart = 1 ] && [ $check = 0 ]; then
  systemctl restart "$service"
  for _ in $(seq 1 60); do runuser -u postgres -- "$bin/pg_isready" -q 2>/dev/null && break; sleep 0.5; done
  say "" "(Postgres restarted to apply them)"
fi

# --- 3. The login and its database -------------------------------------------------------------
if [ $check = 0 ] || systemctl is-active --quiet "$service"; then
  if [ "$(psql_ -Atc "SELECT 1 FROM pg_roles WHERE rolname = 'ductus'")" = 1 ]; then
    ok "role ductus"
  else
    did "role ductus (login; no superuser, CREATEDB or CREATEROLE)"
    [ $check = 0 ] && psql_ -c "CREATE ROLE ductus LOGIN"
  fi
  if [ "$(psql_ -Atc "SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'ductus'")" = ductus ]; then
    ok "database ductus, owned by ductus"
  else
    did "database ductus, owned by ductus"
    [ $check = 0 ] && psql_ -c "CREATE DATABASE ductus OWNER ductus"
  fi
  if [ -n "$remote" ]; then
    # Set every run (it can't be read back): the same password again changes nothing for anyone.
    if [ $check = 0 ]; then
      pw=$(head -1 "$password_file")
      [ -n "$pw" ] || fail "$password_file is empty"
      psql_ -v pw="$pw" <<<"SET password_encryption = 'scram-sha-256'; ALTER ROLE ductus PASSWORD :'pw';"
    fi
    ok "ductus's password, from $password_file (scram-sha-256)"
  fi
fi

# pg_hba.conf: our lines first (the first match wins), between markers, rewritten each run.
hba=$conf_dir/pg_hba.conf
block="# BEGIN ductus-postgres-setup (rewritten by each run; your lines go outside it)
local   ductus  ductus                  peer"
[ -n "$remote" ] && block+="
hostssl ductus  ductus  $remote$(printf '%*s' $((16 - ${#remote})) '') scram-sha-256"
block+="
# END ductus-postgres-setup"
if [ -f "$hba" ]; then
  rest=$(sed '/^# BEGIN ductus-postgres-setup/,/^# END ductus-postgres-setup/d' "$hba")
  if printf '%s\n%s\n' "$block" "$rest" | write "$hba" 640 postgres:postgres; then
    did "pg_hba.conf: the engine on this server by its socket (peer)${remote:+, from $remote over TLS (scram-sha-256)}"
    [ $check = 0 ] && psql_ -c "SELECT pg_reload_conf()" >/dev/null
  else
    ok "pg_hba.conf"
  fi
fi

# --- 5. Base backups: one now, then weekly -----------------------------------------------------
if [ -n "$backup" ]; then
  if write /usr/local/sbin/ductus-postgres-backup 755 root:root <<EOF; then
#!/bin/sh
# Written by ductus-postgres-setup.sh (setup $SETUP_VERSION): a base backup of the whole cluster
# to $backup/base (compressed tar, with the WAL to make it consistent), the last two kept, and
# the archived WAL older than the older of those two removed. Run by ductus-postgres-backup.timer.
set -e
base=$backup/base
at=\$(date -u +%Y%m%dT%H%M%SZ)
runuser -u postgres -- $bin/pg_basebackup -D "\$base/\$at.partial" -Ft -z -X fetch -c fast
mv "\$base/\$at.partial" "\$base/\$at"
# The archive's newest .backup file is this backup's start: kept beside it for the cleanup.
ls -t $backup/wal/*.backup.gz 2>/dev/null | head -1 | xargs -r basename -s .gz >"\$base/\$at/wal-start"
ls -d "\$base"/*Z | sort | head -n -2 | xargs -r rm -rf
oldest=\$(ls -d "\$base"/*Z | sort | head -1)
[ -s "\$oldest/wal-start" ] && runuser -u postgres -- $bin/pg_archivecleanup -x .gz $backup/wal "\$(cat "\$oldest/wal-start")"
echo "base backup \$at: \$(du -sh "\$base/\$at" | cut -f1)"
EOF
    did "base backup command /usr/local/sbin/ductus-postgres-backup"
  else
    ok "base backup command /usr/local/sbin/ductus-postgres-backup"
  fi
  if write /etc/systemd/system/ductus-postgres-backup.service 644 root:root <<EOF; then
[Unit]
Description=Ductus's Postgres: a base backup to $backup/base (ductus-postgres-setup.sh)
After=$service.service

[Service]
Type=oneshot
ExecStart=/usr/local/sbin/ductus-postgres-backup
EOF
    did "ductus-postgres-backup.service"
  else
    ok "ductus-postgres-backup.service"
  fi
  if write /etc/systemd/system/ductus-postgres-backup.timer 644 root:root <<EOF; then
[Unit]
Description=Ductus's Postgres: a base backup every Sunday at 02:30 (ductus-postgres-setup.sh)

[Timer]
OnCalendar=Sun *-*-* 02:30:00
# A backup missed while the server was off runs at the next boot.
Persistent=true

[Install]
WantedBy=timers.target
EOF
    did "ductus-postgres-backup.timer (Sundays 02:30)"
  else
    ok "ductus-postgres-backup.timer"
  fi
  if [ $check = 0 ]; then
    systemctl daemon-reload
    systemctl is-enabled --quiet ductus-postgres-backup.timer || { did "enable the backup timer"; systemctl enable -q --now ductus-postgres-backup.timer; }
  fi
  if ls -d "$backup"/base/*Z >/dev/null 2>&1; then
    ok "a base backup in $backup/base ($(ls -d "$backup"/base/*Z | sort | tail -1 | xargs basename))"
  else
    did "the first base backup, now (the next on Sunday)"
    [ $check = 0 ] && /usr/local/sbin/ductus-postgres-backup | sed 's/^/           /'
  fi
fi

# --- 6. The engine's settings ------------------------------------------------------------------
# The socket's folder as `host`, the login as `user`: a URL with `ductus@` and no host can't be
# parsed ("empty host").
url="postgres:///ductus?host=/var/run/postgresql&user=ductus"
envfile=/etc/ductus/ductus.env
if [ -f "$envfile" ] && grep -q '^DUCTUS_DATABASE_URL=postgres://ductus:CHANGE-ME@localhost/ductus$' "$envfile"; then
  did "the engine's database in $envfile (it still had the template's)"
  # (`&` is "the match" in sed's replacement: the URL's is escaped.)
  [ $check = 0 ] && sed -i "s|^DUCTUS_DATABASE_URL=postgres://ductus:CHANGE-ME@localhost/ductus\$|DUCTUS_DATABASE_URL=${url//&/\\&}|" "$envfile"
fi

echo
if [ $check = 1 ]; then
  echo "$changed to change"
  [ $changed = 0 ]
  exit
fi
if [ $changed = 0 ]; then echo "nothing changed: Postgres $major is set up for Ductus"; else echo "$changed changed: Postgres $major is set up for Ductus"; fi
echo
echo "The engine on this server, in $envfile:"
echo "  DUCTUS_DATABASE_URL=$url"
if [ -n "$remote" ]; then
  echo "An engine on another server ($remote), with $ca copied there as /etc/ductus/tls/db-ca.pem:"
  echo "  DUCTUS_DATABASE_URL=postgres://ductus:PASSWORD@$name/ductus?sslmode=verify-full&sslrootcert=/etc/ductus/tls/db-ca.pem"
fi
[ -n "$backup" ] && echo "Backups: WAL archived to $backup/wal continuously, base backups in $backup/base (Sundays 02:30, two kept)."
echo "Check it from the engine's server: ductus doctor"
