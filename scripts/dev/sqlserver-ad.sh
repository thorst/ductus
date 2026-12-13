#!/usr/bin/env bash
# A Windows domain for the Kerberos tests: Samba as its domain controller and a SQL Server on Linux
# that takes the domain's logins, both in Docker, without joining this machine to anything.
#   bash scripts/dev/sqlserver-ad.sh          # create or start it, wait until SQL Server has the
#                                             #   domain's logins; prints DUCTUS_TEST_SQLSERVER_AD:
#                                             #   the SQL Server's and the KDC's address
#   bash scripts/dev/sqlserver-ad.sh start    # create or start it, don't wait
#   bash scripts/dev/sqlserver-ad.sh stop     # stop it (it doesn't start with Docker)
#   bash scripts/dev/sqlserver-ad.sh remove   # delete it
# The TLS certificate is sqlserver.sh's (DUCTUS_TEST_SQLSERVER_TLS): run that one first.
#
# The domain: realm LAB.DUCTUS.TEST, NetBIOS name LAB. Its accounts (password below):
#   svc-ductus   has a login on SQL Server
#   svc-nologin  is in the domain, without a login on SQL Server (18456)
#   mssql        the account SQL Server runs as: the SPNs are registered for it
# SPNs: MSSQLSvc/localhost:14330 and MSSQLSvc/sql2.lab.ductus.test:1433. Connecting as 127.0.0.1
# has no SPN on purpose (the fallback to NTLM).
set -euo pipefail
DC=ductus-ad
SQL=ductus-mssql-ad
NET=ductus-ad-net # not the container's name: `docker inspect` finds networks too
DC_IP=172.31.88.2
SQL_IP=172.31.88.3 # fixed too: started first, it would be given the controller's
SQL_PORT=14330
KDC_PORT=10088
PASSWORD=${DUCTUS_AD_PASSWORD:-Ductus-dev-1}
IMAGE=${MSSQL_IMAGE:-mcr.microsoft.com/mssql/server:2025-latest}
HERE=$(cd "$(dirname "$0")" && pwd)
TLS=${DUCTUS_TEST_SQLSERVER_TLS:-$HOME/.local/share/ductus-mssql}
DIR=${DUCTUS_TEST_SQLSERVER_AD_DIR:-$HOME/.local/share/ductus-mssql-ad}
DOCKER="docker"
docker info >/dev/null 2>&1 || DOCKER="sudo -n docker"

if [ "${1:-}" = stop ]; then
  $DOCKER stop "$SQL" "$DC" >/dev/null 2>&1 || true
  exit 0
fi
if [ "${1:-}" = remove ]; then
  $DOCKER rm -f "$SQL" "$DC" >/dev/null 2>&1 || true
  $DOCKER network rm "$NET" >/dev/null 2>&1 || true
  echo "removed"
  exit 0
fi
[ -f "$TLS/server.pem" ] || { echo "no certificate in $TLS: run scripts/dev/sqlserver.sh first" >&2; exit 1; }

$DOCKER network inspect "$NET" >/dev/null 2>&1 || $DOCKER network create --subnet 172.31.88.0/24 "$NET" >/dev/null

if ! $DOCKER container inspect "$DC" >/dev/null 2>&1; then
  $DOCKER rm -f "$SQL" >/dev/null 2>&1 || true # its keytab is the old domain's
  $DOCKER build -q -t ductus-ad "$HERE/samba-ad" >/dev/null
  # Privileged: Samba keeps NT ACLs in security.* attributes of its sysvol.
  $DOCKER run -d --name "$DC" --hostname dc1 --network "$NET" --ip "$DC_IP" --dns 127.0.0.1 --privileged \
    -e AD_PASSWORD="$PASSWORD" -e SQL_PORT="$SQL_PORT" \
    -p "127.0.0.1:$KDC_PORT:88/tcp" ductus-ad >/dev/null
fi
$DOCKER start "$DC" >/dev/null

if ! $DOCKER container inspect "$SQL" >/dev/null 2>&1; then
  for _ in $(seq 1 90); do
    $DOCKER exec "$DC" test -f /ready && break
    sleep 1
  done
  $DOCKER exec "$DC" test -f /ready || { echo "the domain didn't start; see: $DOCKER logs $DC" >&2; exit 1; }
  mkdir -p "$DIR"
  $DOCKER exec "$DC" cat /export/mssql.keytab >"$DIR/mssql.keytab"
  # SQL Server runs as uid 10001 in the container: it must read the keytab (test keys only).
  chmod 644 "$DIR/mssql.keytab"
  cp "$HERE/samba-ad/krb5.conf" "$DIR/krb5.conf"
  cat >"$DIR/mssql.conf" <<EOF
[network]
tlscert = /etc/ductus-tls/server.pem
tlskey = /etc/ductus-tls/server.key
kerberoskeytabfile = /etc/ductus-ad/mssql.keytab
privilegedadaccount = mssql
disablesssd = true
enablekdcfromkrb5conf = true
EOF
  # SQL Server looks the domain's short name (`LAB`) up in DNS: the search list makes it
  # lab.ductus.test. Without that, every account is "not found" (15401) and only its platform
  # layer's own log (/var/opt/mssql/logger.ini, security.ldap) says why. Then it looks the
  # controller's address up backwards and wants a ticket for that name: the hosts entry, or Docker's
  # DNS answers with the container's name.
  $DOCKER run -d --name "$SQL" --hostname sql2.lab.ductus.test --network "$NET" --ip "$SQL_IP" --dns "$DC_IP" \
    --dns-search ductus.test --dns-search lab.ductus.test --add-host "dc1.lab.ductus.test:$DC_IP" \
    --memory=3g -e MSSQL_MEMORY_LIMIT_MB=2048 -e ACCEPT_EULA=Y \
    -e MSSQL_SA_PASSWORD="$PASSWORD" -p "127.0.0.1:$SQL_PORT:1433" -v "$TLS:/etc/ductus-tls:ro" \
    -v "$DIR:/etc/ductus-ad:ro" -v "$DIR/krb5.conf:/etc/krb5.conf:ro" \
    -v "$DIR/mssql.conf:/var/opt/mssql/mssql.conf" "$IMAGE" >/dev/null
fi
$DOCKER start "$SQL" >/dev/null
[ "${1:-}" = start ] && exit 0

said=""
for _ in $(seq 1 120); do
  # Asks the domain controller who LAB\svc-ductus is: works only once both are up.
  if said=$($DOCKER exec "$SQL" /opt/mssql-tools18/bin/sqlcmd -C -S localhost -U sa -P "$PASSWORD" -b -Q \
    "IF SUSER_ID('LAB\\svc-ductus') IS NULL CREATE LOGIN [LAB\\svc-ductus] FROM WINDOWS" 2>&1); then
    echo "localhost:$SQL_PORT,localhost:$KDC_PORT"
    exit 0
  fi
  sleep 1
done
echo "SQL Server doesn't take the domain's logins: $said" >&2
echo "see: $DOCKER logs $SQL; $DOCKER logs $DC" >&2
exit 1
