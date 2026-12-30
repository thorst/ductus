#!/usr/bin/env bash
# Set up the soak's server on this machine (Docker and nothing else needed), in this folder: run it
# once, from a folder bundle.sh made, as someone who may use Docker.
#
#   bash setup.sh RECEIVER [load options of `soak project`]
#
# RECEIVER: the address of the machine that sends and receives, as this one reaches it. The load
# options must be the same ones `soak run` gets; `--archive` as well archives two of the feeds, which
# is the project's alone (README step 8).
set -euo pipefail
cd "$(dirname "$0")"
receiver=${1:?the address of the machine that sends and receives}
shift
deb=$(ls ductus_*.deb | sort -V | sed -n 1p)
port=${SOAK_PGPORT:-15432} api=${SOAK_API_PORT:-17700}

if docker inspect soak_server >/dev/null 2>&1; then
  echo "a soak is set up here already; take it away first: docker compose down --volumes" >&2
  exit 1
fi
[ -f .env ] || (umask 077; echo "SOAK_PASSWORD=$(head -c 24 /dev/urandom | od -An -tx1 | tr -d ' \n')" >.env)
source ./.env
url=postgres://soak:$SOAK_PASSWORD@127.0.0.1:$port

echo "== Postgres and the server"
mkdir -p data
chmod +x soak # a copy by way of Windows loses it
docker compose up -d --build --quiet-pull
on() { docker exec -i soak_server bash -c "$1"; }
for _ in $(seq 1 120); do
  [[ $(on "systemctl is-system-running" 2>/dev/null || true) =~ running|degraded ]] &&
    docker exec soak_postgres pg_isready -h 127.0.0.1 -p "$port" -U soak >/dev/null 2>&1 && break
  sleep 1
done

echo "== the project"
rm -rf data/project
./soak project --out data/project --receiver "$receiver" --clinic "$url/clinic" --exchange /var/lib/ductus/exchange "$@"
docker exec soak_postgres psql -qU soak -h 127.0.0.1 -p "$port" -c "CREATE DATABASE clinic" soak
docker exec -i soak_postgres psql -qU soak -h 127.0.0.1 -p "$port" clinic <data/project/clinic.sql

echo "== $deb"
cp "$deb" data/
on "dpkg -i /soak/$deb >/dev/null"
on "cat >/etc/ductus/ductus.env" <<EOF
DUCTUS_DATABASE_URL=$url/soak
DUCTUS_PROJECT=/var/lib/ductus/project
DUCTUS_ENV=soak
DUCTUS_API_LISTEN=127.0.0.1:$api
EOF
on "cp -r /soak/project /var/lib/ductus/ && mkdir -p /var/lib/ductus/exchange && chown -R ductus:ductus /var/lib/ductus &&
  systemctl enable -q ductus && systemctl start ductus" || { on "journalctl -u ductus -n 40 --no-pager"; exit 1; }

token=$(on "DUCTUS_DATABASE_URL=$url/soak ductus token create soak-samples --role viewer 2>/dev/null")
on "umask 077; cat >/etc/soak-sample.env" <<EOF
SOAK_OUT=/soak
SOAK_API=http://127.0.0.1:$api
SOAK_TOKEN=$token
DUCTUS_DATABASE_URL=$url/soak
EOF
on "systemctl start soak-sample.service soak-sample.timer"
bash event.sh note "set up with $deb"
on "journalctl -u ductus --no-pager -o cat | grep 'started interfaces='"
echo "ready: samples and events go to $PWD/data"
