#!/usr/bin/env bash
# Something happens to the engine under test, and data/events.csv says when: `soak report` holds a
# message that arrived twice against this list.
#
#   bash event.sh kill               kill -9 the engine (systemd starts it again)
#   bash event.sh handover [N]       N full handovers in a row (1)
#   bash event.sh upgrade DEB        install this package while the engine runs
#   bash event.sh deploy N           change N interfaces' code and reload
#   bash event.sh postgres-kill      kill -9 Postgres, all of it, and start it 2 s later
#   bash event.sh postgres-restart   a clean restart of Postgres
#   bash event.sh note TEXT          only the line (a reset of the machine, say)
set -euo pipefail
cd "$(dirname "$0")"
on() { docker exec soak_server bash -c "$1"; }
note() {
  echo "$(date +%s),$1" >>data/events.csv
  echo "$(date '+%F %T') $1"
}
wait_up() { # until the engine's unit is up (systemd waits 5 s before it starts a killed one again)
  for _ in $(seq 1 120); do
    [ "$(on "systemctl is-active ductus" || true)" = active ] && { echo "up: $(on "systemctl show ductus -p MainPID --value")"; return; }
    sleep 1
  done
  echo "the engine isn't back after 2 minutes" >&2
  exit 1
}

case ${1:-} in
kill)
  note "kill -9 on the engine"
  on "systemctl kill --kill-whom=main -s KILL ductus"
  sleep 1
  wait_up
  ;;
handover)
  for i in $(seq 1 "${2:-1}"); do
    note "handover $i of ${2:-1}"
    # As `systemctl reload` asks, with the whole handover whatever changed.
    on "runuser -u ductus -- bash -c 'set -a; . /etc/ductus/ductus.env; exec ductus handover'"
    sleep 5
  done
  wait_up
  ;;
upgrade)
  deb=${2:?the package to install}
  cp "$deb" data/
  note "upgrade to $(basename "$deb")"
  on "dpkg -i /soak/$(basename "$deb")"
  wait_up
  on "ductus --version"
  ;;
deploy)
  n=${2:?how many interfaces}
  note "deploy of $n changed interfaces"
  on "cd /var/lib/ductus/project/interfaces && ls -d feed-* | shuf -n $n | while read -r i; do echo \"// changed \$(date +%s)\" >>\$i/transform.ts; done; systemctl reload ductus"
  wait_up
  ;;
postgres-kill)
  note "kill -9 on Postgres"
  # Docker takes a kill of its own as "stopped on purpose": it starts again when told.
  docker kill -s KILL soak_postgres >/dev/null
  sleep 2
  docker start soak_postgres >/dev/null
  ;;
postgres-restart)
  note "Postgres restarted"
  docker restart -t 60 soak_postgres >/dev/null
  ;;
note) note "${2:?what happened}" ;;
*)
  sed -n '2,11s/^# \{0,1\}//p' "$0"
  exit 2
  ;;
esac
