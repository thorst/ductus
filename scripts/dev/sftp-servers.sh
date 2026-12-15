#!/usr/bin/env bash
# SFTP servers in Docker, for the tests of how servers differ
# (`sftp::tests::works_with_other_servers`): OpenSSH, ProFTPD, Apache MINA SSHD,
# SFTPGo and an OpenSSH with only old algorithms.
#   bash scripts/dev/sftp-servers.sh          # create or start them, wait until they answer;
#                                             #   prints the folder for DUCTUS_TEST_SFTP
#   bash scripts/dev/sftp-servers.sh stop     # stop them (they don't start with Docker)
#   bash scripts/dev/sftp-servers.sh remove   # delete them
# The folder has `servers` (a line per server: name, host:port, folder to use, remarks), `lab` (the
# account's private key) and its public half. The account is `lab` everywhere.
# Windows's OpenSSH isn't Docker's: scripts/dev/sftp-windows.ps1, with a folder of its own.
set -euo pipefail
PASSWORD=Ductus-dev-1
SFTPGO=drakkan/sftpgo:v2.7-alpine
HERE=$(cd "$(dirname "$0")" && pwd)/sftp-servers
DIR=${DUCTUS_TEST_SFTP_DIR:-$HOME/.local/share/ductus-sftp}
DOCKER="docker"
docker info >/dev/null 2>&1 || DOCKER="sudo -n docker"
names="ductus-sftp-openssh ductus-sftp-proftpd ductus-sftp-mina ductus-sftp-sftpgo ductus-sftp-old-openssh"
if [ "${1:-}" = stop ]; then
  # shellcheck disable=SC2086  # a list
  $DOCKER stop -t 1 $names >/dev/null 2>&1 || true
  exit 0
fi
if [ "${1:-}" = remove ]; then
  # shellcheck disable=SC2086  # a list
  $DOCKER rm -f $names >/dev/null 2>&1 || true
  echo "removed"
  exit 0
fi
mkdir -p "$DIR"
# RSA: the one kind of key every one of them takes.
[ -f "$DIR/lab" ] || ssh-keygen -q -t rsa -b 3072 -N "" -C ductus-test -f "$DIR/lab"
chmod 644 "$DIR/lab.pub"

# start NAME PORT IMAGE [ARGS...]: our own images are built from sftp-servers/NAME.
start() {
  local name=$1 port=$2 image=$3
  shift 3
  if ! $DOCKER container inspect "ductus-sftp-$name" >/dev/null 2>&1; then
    if [ "$image" = build ]; then
      image=ductus-sftp-$name
      # Twice: a download in it (Maven Central, apt) can fail once on a runner's network, as on
      # 2026-12-14's dry run after 10 minutes. Docker's cache keeps the second try short.
      $DOCKER build -q -t "$image" "$HERE/$name" >/dev/null ||
        { echo "building $image failed; trying once more" >&2; $DOCKER build -q -t "$image" "$HERE/$name" >/dev/null; }
    fi
    $DOCKER run -d --name "ductus-sftp-$name" -e PASSWORD="$PASSWORD" \
      -v "$DIR/lab.pub:/lab.pub:ro" -p "127.0.0.1:$port:22" "$image" "$@" >/dev/null
  fi
  $DOCKER start "ductus-sftp-$name" >/dev/null
}
start openssh 10021 build
start proftpd 10022 build
start mina 10023 build
start old-openssh 10025 build
start sftpgo 10024 "$SFTPGO" sftpgo portable --directory /tmp --permissions '*' --username lab --password "$PASSWORD" \
  --public-key "$(cat "$DIR/lab.pub")" --sftpd-port 22

cat >"$DIR/servers" <<EOF
openssh 127.0.0.1:10021 in
proftpd 127.0.0.1:10022 in
mina 127.0.0.1:10023 in
sftpgo 127.0.0.1:10024 in
old-openssh 127.0.0.1:10025 in legacy
EOF
for port in 10021 10022 10023 10024 10025; do
  for try in $(seq 1 60); do
    # Docker's proxy accepts before the server listens: only a banner counts.
    if [ "$(timeout 2 bash -c "head -c 4 </dev/tcp/127.0.0.1/$port" 2>/dev/null)" = SSH- ]; then break; fi
    if [ "$try" = 60 ]; then
      echo "nothing answers on port $port; see: $DOCKER logs (one of $names)" >&2
      exit 1
    fi
    sleep 1
  done
done
echo "$DIR"
