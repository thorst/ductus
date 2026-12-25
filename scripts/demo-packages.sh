#!/usr/bin/env bash
# The Linux packages, end to end, on real systemd (a container per distribution, Postgres in a
# container of its own as on a separate database server):
#   install (not started) -> configure -> enable --now (hardening scored) -> messages delivered
#   -> the gap a sender sees: a restart without systemd's socket store (refused), with it, and a
#      kill -9 (none refused: systemd keeps the listening sockets)
#   -> systemctl reload under traffic (the handover: none refused, nothing lost, twice or out of
#      order), and a reload with a broken project (refused: the running engine goes on)
#   -> the watchdog: a handover's engine feeds it, a hung engine (SIGSTOP) is ended and started
#      again (none refused, nothing lost); what a hang leaves: a stalled scheduler
#      (DUCTUS_TEST_STALL) is reported, ended, said by the next start, and the third hang within
#      10 minutes leaves the service stopped (exit 4) until a person starts it
#   -> upgrade to a newer package under traffic (a handover: none refused, nothing lost or twice)
#   -> systemctl stop (clean, exit 0) -> remove (stopped; settings and project kept).
# Also installs on plain images of the distributions we claim (no systemd: just the scripts and
# `ductus --version`), and runs the portable archive's `upgrade --check` against a new database
# and against one with a running engine. BUILD=0 reuses the packages in dist/.
set -euo pipefail

cd "$(dirname "$0")/.."
source scripts/dev/systemd-box.sh
DIST=$PWD/dist
NET=ductus-pkg
# `systemd-analyze security`'s score for the unit may not rise above this (0.9.4 measured 1.4 on
# Debian and Rocky; lower it when the unit tightens).
MAX_EXPOSURE=1.5
WORK=$(mktemp -d)
cleanup() {
  docker rm -f ductus-pkg-db ductus-pkg-deb ductus-pkg-rpm >/dev/null 2>&1 || true
  docker network rm "$NET" >/dev/null 2>&1 || true
}
trap cleanup EXIT
cleanup

# The binary's version (Cargo.toml), and two package versions of it: the same binary, packaged
# twice, is enough to see an upgrade. Both sort below the release itself (0.6.0-dev.1 < 0.6.0).
BINARY_VERSION=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"$/\1/p' Cargo.toml)
OLD=${BINARY_VERSION%%-*}-dev.1
NEW=${BINARY_VERSION%%-*}-dev.2
if [ "${BUILD:-1}" = 1 ]; then
  rm -rf "$DIST"
  for v in $OLD $NEW; do
    echo "== building the packages ($v)"
    docker build -q --target packages --build-arg VERSION=$v --output "$DIST/$v" . >/dev/null
  done
fi
ls "$DIST"/*/ | grep -E '\.(deb|rpm|tar\.gz)$' | sed 's/^/   /'
deb() { ls "$DIST/$1"/*.deb; }
rpm() { ls "$DIST/$1"/*.rpm; }
archive() { ls "$DIST/$1"/*.tar.gz; }
echo "   binary: $(du -h "$(deb $OLD)" | cut -f1) .deb, $(du -h "$(rpm $OLD)" | cut -f1) .rpm, $(du -h "$(archive $NEW)" | cut -f1) .tar.gz"
# The newer version's archive, unpacked where every container sees it (/dist/unpacked/ductus-*).
rm -rf "$DIST/unpacked" && mkdir "$DIST/unpacked"
tar -xzf "$(archive $NEW)" -C "$DIST/unpacked"
CHECK=$(cd "$DIST/unpacked" && ls -d ductus-*)/ductus

fail=""
check() { # check <name> <condition...>
  local name=$1
  shift
  if ! eval "$@"; then
    fail+=" $name"
    echo "   FAILED: $name"
  fi
}

echo "== installing on plain images (no systemd)"
for image in ubuntu:22.04 ubuntu:24.04 debian:12 debian:13; do
  out=$(docker run --rm --quiet -v "$DIST:/dist:ro" "$image" sh -c \
    "dpkg -i /dist/$OLD/*.deb >/dev/null 2>&1; ductus --version; stat -c '%U:%G %a' /etc/ductus/ductus.env" 2>&1 | tr '\n' ' ')
  echo "   $image: $out"
  check "plain-$image" '[[ "$out" == "ductus "*"root:ductus 640"* ]]'
done
for image in quay.io/rockylinux/rockylinux:9 quay.io/rockylinux/rockylinux:8; do
  out=$(docker run --rm --quiet -v "$DIST:/dist:ro" "$image" sh -c \
    "rpm -i /dist/$OLD/*.rpm >/dev/null 2>&1; ductus --version 2>&1 | head -1" 2>&1 | tr '\n' ' ')
  echo "   ${image##*/}: $out"
  # RHEL 8 (glibc 2.28) is reported, not required: the binary needs 2.34.
  [[ "$image" == *:8 ]] || check "plain-${image##*/}" '[[ "$out" == "ductus "* ]]'
done

echo "== Postgres (its own container, like a database server)"
box_network "$NET" ductus-pkg-db

# The example relay, sending to a receiver on the same machine.
cp -r examples/adt-relay "$WORK/project"
rm -rf "$WORK/project/.ductus"

echo "== the portable archive: upgrade --check from it, on a plain Ubuntu, against a new database"
# The project is mounted read-only: the check writes nothing into it.
out=$(docker run --rm --network "$NET" -v "$DIST:/dist:ro" -v "$WORK/project:/seed:ro" \
  -e DUCTUS_DATABASE_URL=postgres://ductus:pkg-test@ductus-pkg-db/ductus ubuntu:24.04 sh -c \
  "ls /dist/unpacked/ductus-*/; /dist/unpacked/$CHECK --version
   /dist/unpacked/$CHECK upgrade --check --root /seed; echo exit \$?" 2>&1)
echo "$out" >"$WORK/archive-new.log"
echo "   $(grep -E '^(ready|[0-9]+ problem)' <<<"$out" || echo "no verdict: see $WORK/archive-new.log")"
check archive-files 'grep -E "^LICENSE$" <<<"$out" >/dev/null && grep -E "^ductus.service$" <<<"$out" >/dev/null'
check archive-version 'grep -Fx "ductus $BINARY_VERSION" <<<"$out" >/dev/null'
check archive-new-database 'grep "a new database: the first start creates every table" <<<"$out" >/dev/null'
check archive-project 'grep "✓ validate: valid" <<<"$out" >/dev/null && grep -E "✓ test: [0-9]+ passed, 0 failed" <<<"$out" >/dev/null'
check archive-ready 'grep "^exit 0$" <<<"$out" >/dev/null'

box_images

# lifecycle <name> <image> <install command> <upgrade command> <remove command> <ext>
lifecycle() {
  local name=$1 image=$2 install=$3 upgrade=$4 remove=$5 ext=$6
  echo "== $name: the whole life of the package under systemd"
  box_start "ductus-pkg-$ext" "$image" -v "$DIST:/dist:ro" -v "$WORK/project:/seed:ro"

  on "$install /dist/$OLD/*.$ext" >"$WORK/$ext-install.log" 2>&1
  check "$ext-install-message" 'grep "It isn'"'"'t running yet" "$WORK/$ext-install.log" >/dev/null'
  check "$ext-not-started" '[ "$(on "systemctl is-active ductus" || true)" = inactive ]'
  check "$ext-not-enabled" '[ "$(on "systemctl is-enabled ductus" || true)" = disabled ]'
  echo "   installed: not enabled, not started, and it says what to do next"

  on "sed -i 's|^DUCTUS_DATABASE_URL=.*|DUCTUS_DATABASE_URL=postgres://ductus:pkg-test@ductus-pkg-db/ductus|; s|^DUCTUS_ENV=prod|DUCTUS_ENV=dev|' /etc/ductus/ductus.env
      cp -r /seed /var/lib/ductus/project && chown -R ductus:ductus /var/lib/ductus/project
      systemctl enable --now ductus 2>/dev/null"
  local healthy=0
  wait_healthy && healthy=1
  check "$ext-healthy" '[ $healthy = 1 ]'
  [ $healthy = 1 ] || on "journalctl -u ductus --no-pager | tail -20"
  echo "   configured and started: $(on "journalctl -u ductus --no-pager -o cat | grep -o 'started interfaces=[0-9]*' | tail -1")"
  # Type=notify: systemd heard READY=1 (`systemctl start` waited for every interface).
  check "$ext-notify-ready" '[ "$(on "systemctl show -p StatusText --value ductus")" = "running 1 interface" ]'
  # The unit's hardening as systemd scores it (0 is the most confined, 10 none at all), running
  # under its system call filter (0.9.4). A setting loosened by mistake raises the score.
  local exposure
  exposure=$(on "systemd-analyze security ductus --no-pager 2>/dev/null" |
    sed -n 's/.*Overall exposure level for ductus.service: \([0-9.]*\).*/\1/p')
  echo "   systemd-analyze security: exposure $exposure"
  check "$ext-hardened" 'awk -v e="$exposure" "BEGIN { exit !(e != \"\" && e + 0 <= $MAX_EXPOSURE) }"'

  # What a sender sees while systemd restarts or kills the engine (gap, systemd-box.sh); the
  # example dedupes MSH-10.
  # Before: the same restart without systemd's store (as up to 0.6.6.1). A stop flushes the store.
  on "mkdir -p /etc/systemd/system/ductus.service.d
      printf '[Service]\nFileDescriptorStoreMax=0\n' >/etc/systemd/system/ductus.service.d/no-store.conf
      systemctl daemon-reload && systemctl stop ductus && systemctl start ductus"
  gap "restart without the store" 100000 "systemctl restart ductus"
  check "$ext-gap-measured" '[ "$(refused "$sent")" -gt 0 ]' # the measurement sees a gap when there is one
  on "rm -r /etc/systemd/system/ductus.service.d && systemctl daemon-reload && systemctl stop ductus && systemctl start ductus"

  gap "restart" 200000 "systemctl restart ductus"
  check "$ext-restart-none-refused" '[ "$(refused "$sent")" = 0 ]'
  check "$ext-restart-nothing-lost" 'grep "unique 1000 |" <<<"$received" >/dev/null'
  check "$ext-restart-nothing-twice" 'grep "duplicates 0 |" <<<"$received" >/dev/null'
  check "$ext-restart-in-order" 'grep "out of order 0 |" <<<"$received" >/dev/null'
  check "$ext-restart-adopted" 'on "journalctl -u ductus --no-pager -o cat | grep \"systemd kept the listening sockets\" >/dev/null"'

  # A crash: systemd starts it again after RestartSec (5 s); senders wait in the backlog meanwhile.
  # A message stored whose ACK was lost is sent again and recognized (dedupe); one sent whose
  # status wasn't saved goes again (at least once), so duplicates are reported, not failed.
  local restarts
  restarts=$(on "systemctl show -p NRestarts --value ductus")
  # The engine's own process, as a crash would (`systemctl kill` also signals the unit's whole
  # cgroup, which systemd 252 on CI's runner refused: "Input/output error").
  gap "kill -9" 300000 'kill -9 "$(systemctl show -p MainPID --value ductus)"'
  check "$ext-crash-restarted" '[ "$(on "systemctl show -p NRestarts --value ductus")" -gt "$restarts" ]'
  check "$ext-crash-none-refused" '[ "$(refused "$sent")" = 0 ]'
  check "$ext-crash-nothing-lost" 'grep "unique 1000 |" <<<"$received" >/dev/null'

  mainpid() { on "systemctl show -p MainPID --value ductus"; }
  handovers() { on "journalctl -u ductus --no-pager -o cat | grep -c 'took over: receiving never stopped'" || true; }
  local before
  # A reload (0.7.5.3: `ductus reload --with-environment`): the project in place, here unchanged,
  # so nothing to apply; the same process runs on.
  before=$(mainpid)
  gap "reload" 400000 "systemctl reload ductus"
  check "$ext-reload-none-refused" '[ "$(refused "$sent")" = 0 ]'
  check "$ext-reload-nothing-lost" 'grep "unique 1000 |" <<<"$received" >/dev/null'
  check "$ext-reload-in-place" '[ "$(mainpid)" = "$before" ] && [ "$(on "systemctl is-active ductus")" = active ]'
  check "$ext-reload-said" 'on "journalctl -u ductus --no-pager -o cat | grep \"reload: nothing changed\" >/dev/null"'
  # The handover (`ductus handover`: the same binary and project, as a change only a start reads
  # would be). The new engine starts on the same sockets; the old one stops once it's ready.
  # systemd follows.
  before=$(mainpid)
  gap "handover" 450000 "ductus handover -m 'package test'"
  check "$ext-handover-none-refused" '[ "$(refused "$sent")" = 0 ]'
  check "$ext-handover-nothing-lost" 'grep "unique 1000 |" <<<"$received" >/dev/null'
  check "$ext-handover-nothing-twice" 'grep "duplicates 0 |" <<<"$received" >/dev/null'
  check "$ext-handover-in-order" 'grep "out of order 0 |" <<<"$received" >/dev/null'
  check "$ext-handover-followed" '[ "$(mainpid)" != "$before" ] && [ "$(on "systemctl is-active ductus")" = active ]'
  echo "   handover: $(on "journalctl -u ductus --no-pager -o cat | grep -o 'handed over to .*' | tail -1")"

  # The watchdog (1.2.10): the unit has systemd end an engine that stops saying it works
  # (WatchdogSec=30), and start it again as after a crash. Shortened here so the demo doesn't
  # wait 40 s; a start reads it (the engine feeds it every half of WATCHDOG_USEC).
  check "$ext-watchdog-in-unit" '[ "$(on "systemctl show -p WatchdogUSec --value ductus")" = 30s ]'
  on "mkdir -p /etc/systemd/system/ductus.service.d
      printf '[Service]\nWatchdogSec=6\nTimeoutAbortSec=3\n' >/etc/systemd/system/ductus.service.d/watchdog.conf
      systemctl daemon-reload && systemctl restart ductus"
  wait_healthy || true
  # A handover's new engine feeds it too, once it's the service's (it inherits WATCHDOG_USEC).
  on "ductus handover -m 'watchdog test' >/dev/null"
  restarts=$(on "systemctl show -p NRestarts --value ductus")
  sleep 15
  check "$ext-watchdog-fed" '[ "$(on "systemctl show -p NRestarts --value ductus")" = "$restarts" ] && [ "$(on "systemctl is-active ductus")" = active ]'
  # A hang: the engine's process stopped where it is (SIGSTOP). Its kernel still answers its
  # database sessions; only the watchdog ends it (SIGABRT waits on a stopped process: SIGKILL
  # after TimeoutAbortSec).
  before=$(mainpid)
  gap "hang" 460000 'kill -STOP "$(systemctl show -p MainPID --value ductus)"'
  check "$ext-hang-ended" 'on "journalctl -u ductus --no-pager | grep \"Watchdog timeout\" >/dev/null"'
  check "$ext-hang-restarted" '[ "$(on "systemctl show -p NRestarts --value ductus")" -gt "$restarts" ] && [ "$(mainpid)" != "$before" ]'
  check "$ext-hang-none-refused" '[ "$(refused "$sent")" = 0 ]'
  check "$ext-hang-nothing-lost" 'grep "unique 1000 |" <<<"$received" >/dev/null'
  # What it left (1.2.10): the unit's ExecStopPost recorded it, and the next start took the record
  # and said so. No stall report: a stopped process stops the detector too.
  check "$ext-hang-recorded" 'on "test ! -e /var/lib/ductus/hangs/new && grep -c watchdog /var/lib/ductus/hangs/history" | grep -qx 1'
  check "$ext-hang-said" 'on "journalctl -u ductus --no-pager -o cat | grep \"the last run of the engine hung\" >/dev/null"'

  # A stall: the engine's scheduler held while its process runs (DUCTUS_TEST_STALL, the demos'
  # own switch: every runtime thread blocked 3 s after the start). The detector says what it was
  # doing 10 s in; the watchdog (the shipped 30 s) ends it 15-30 s in. It stalls again at every
  # start, so with the SIGSTOP above, the second stall is the third hang within 10 minutes: the
  # start after it doesn't run (exit 4, not restarted).
  on "printf '[Service]\nTimeoutAbortSec=3\nEnvironment=DUCTUS_TEST_STALL=3\n' >/etc/systemd/system/ductus.service.d/watchdog.conf
      systemctl daemon-reload && systemctl restart ductus"
  local waited=0
  until [ "$(on "systemctl show -p ExecMainStatus --value ductus")" = 4 ] && on "systemctl is-failed ductus >/dev/null"; do
    waited=$((waited + 5))
    [ "$waited" -le 240 ] || break
    sleep 5
  done
  echo "   stalled twice and stopped after ${waited} s"
  check "$ext-stall-reported" 'on "journalctl -u ductus --no-pager -o cat | grep \"Destinations. workers:\" >/dev/null"'
  check "$ext-stall-report-kept" 'on "grep -l \"Database pool:\" /var/lib/ductus/hangs/stall-*.txt >/dev/null"'
  check "$ext-stall-found-next-start" 'on "journalctl -u ductus --no-pager -o cat | grep \"stall_report=/var/lib/ductus/hangs/stall-\" >/dev/null"'
  check "$ext-capped-stays-stopped" '[ "$(on "systemctl show -p ExecMainStatus --value ductus")" = 4 ] && on "systemctl is-failed ductus >/dev/null"'
  check "$ext-capped-said" 'on "journalctl -u ductus --no-pager -o cat | grep \"ended for hanging too often (3 times within 10 minutes)\" >/dev/null"'
  restarts=$(on "systemctl show -p NRestarts --value ductus")
  sleep 10
  check "$ext-capped-not-restarted" '[ "$(on "systemctl show -p NRestarts --value ductus")" = "$restarts" ]'
  check "$ext-report-hang" 'on "cd /tmp && ductus report hang --out /tmp/hang.txt >/dev/null && grep -c watchdog /tmp/hang.txt && grep \"^capped\" /tmp/hang.txt && grep \"Destinations. workers:\" /tmp/hang.txt" >/dev/null'
  # A person's start counts afresh.
  on "rm -r /etc/systemd/system/ductus.service.d && systemctl daemon-reload && systemctl start ductus"
  wait_healthy || true
  check "$ext-capped-person-starts" '[ "$(on "systemctl is-active ductus")" = active ]'

  # A project change that can't start: the reload fails and says why; the running engine goes on.
  local yaml=/var/lib/ductus/project/interfaces/adt-in/interface.yaml
  on "cp $yaml /tmp/interface.yaml && echo 'bogus: true' >>$yaml"
  before=$(mainpid)
  gap "failed reload" 500000 "systemctl reload ductus 2>/dev/null || touch /tmp/reload-failed"
  check "$ext-bad-reload-fails" 'on "test -f /tmp/reload-failed"'
  check "$ext-bad-reload-kept" '[ "$(mainpid)" = "$before" ] && [ "$(on "systemctl is-active ductus")" = active ]'
  check "$ext-bad-reload-none-refused" '[ "$(refused "$sent")" = 0 ]'
  check "$ext-bad-reload-nothing-lost" 'grep "unique 1000 |" <<<"$received" >/dev/null'
  check "$ext-bad-reload-says-why" 'on "journalctl -u ductus --no-pager -o cat | grep \"unknown field .bogus.\" >/dev/null"'
  on "cp /tmp/interface.yaml $yaml"

  # A receiver, then traffic; the upgrade lands a third of the way in.
  on "nohup ductus sink --port 6662 >/tmp/sink.log 2>&1 &"
  on "nohup ductus gen --to 127.0.0.1:6661 --count 3000 --patients 300 --rate 1000 >/tmp/gen.log 2>&1 &"
  sleep 1
  local pid_before handed
  pid_before=$(mainpid)
  handed=$(handovers)
  on "$upgrade /dist/$NEW/*.$ext" >"$WORK/$ext-upgrade.log" 2>&1
  local pid_after
  pid_after=$(mainpid)
  check "$ext-upgraded" '[ "$pid_before" != "$pid_after" ] && [ "$pid_after" != 0 ]'
  check "$ext-upgrade-handed-over" '[ "$(handovers)" -gt "$handed" ]'
  echo "   upgraded under traffic: $(on "$7") (pid $pid_before -> $pid_after), $(on "journalctl -u ductus --no-pager -o cat | grep -o 'sending paused [0-9.]* m*s' | tail -1")"
  wait_sent
  wait_delivered
  on "pkill -INT -f 'ductus sink'"
  sleep 0.5
  local sink
  sink=$(on "tail -1 /tmp/sink.log")
  echo "   receiver: ${sink#*| }"
  check "$ext-nothing-lost" 'grep "unique 3000 |" <<<"$sink" >/dev/null'
  check "$ext-nothing-twice" 'grep "duplicates 0 |" <<<"$sink" >/dev/null'
  check "$ext-in-order" 'grep "out of order 0 |" <<<"$sink" >/dev/null'
  local sender
  sender=$(on "tail -1 /tmp/gen.log")
  echo "   sender: ${sender#*), }"
  check "$ext-upgrade-none-refused" '[ "$(refused "$sender")" = 0 ]'
  check "$ext-env-kept" 'on "grep -q pkg-test /etc/ductus/ductus.env"'

  # The archive's check beside the running service, with the service's settings: it sees the
  # engine, its version, and nothing left to migrate.
  local verdict
  verdict=$(on "/dist/unpacked/$CHECK upgrade --check --env-file /etc/ductus/ductus.env; echo exit \$?" 2>&1 || true)
  echo "$verdict" >"$WORK/$ext-check.log"
  echo "   upgrade --check beside it: $(grep -E '^✓ .* on .*\(pid' <<<"$verdict" | head -1 | cut -c1-90)"
  check "$ext-check-engine" 'grep -E "^✓ .* \(pid [0-9]+\): version " <<<"$verdict" | grep -F "version $BINARY_VERSION" >/dev/null'
  check "$ext-check-migrations" 'grep "✓ migrations: nothing to apply" <<<"$verdict" >/dev/null'
  check "$ext-check-ready" 'grep "^exit 0$" <<<"$verdict" >/dev/null'

  # After a handover the service's process isn't systemd's child (the old engine started it);
  # on Debian nothing reloads systemd after the upgrade, so it stays so: the unit's ExecStop
  # waits for it, where systemd alone would SIGKILL it at once (1.2.10).
  echo "   before the stop: $(on "systemd-analyze dump ductus.service 2>/dev/null | grep -m1 'Main PID Alien'" | xargs)"
  on "systemctl stop ductus"
  local result
  result=$(on "systemctl show -p Result --value ductus")
  echo "   systemctl stop: result $result, $(on "journalctl -u ductus --no-pager -o cat | grep -o 'stopped took=[^ ]*' | tail -1")"
  check "$ext-clean-stop" '[ "$result" = success ]'
  if [ "$result" != success ]; then
    echo "   how it ended: $(on "systemctl show -p ExecMainCode -p ExecMainStatus -p ExecMainPID --value ductus | tr '\n' ' '")"
    on "journalctl -u ductus --no-pager -n 25 -o short-precise" | sed 's/^/     /'
  fi
  local verify
  verify=$(on "systemd-analyze verify /usr/lib/systemd/system/ductus.service 2>&1" || true)
  check "$ext-unit-verifies" '[ -z "$verify" ]'
  [ -z "$verify" ] || echo "$verify" | sed 's/^/   /'
  echo "   exposure: $(on "systemd-analyze security ductus --no-pager 2>/dev/null | tail -1" || true)"

  on "systemctl start ductus && $remove ductus" >/dev/null 2>&1
  check "$ext-removed-stops" '[ "$(on "systemctl is-active ductus" || true)" != active ]'
  check "$ext-removed-binary" '! on "test -e /usr/bin/ductus"'
  # rpm keeps changed settings as ductus.env.rpmsave; dpkg keeps the file itself.
  check "$ext-kept-data" 'on "test -f /var/lib/ductus/project/interfaces/adt-in/interface.yaml && ls /etc/ductus/ductus.env* >/dev/null && getent passwd ductus >/dev/null"'
  echo "   removed: service stopped, binary gone; project, settings ($(on "ls /etc/ductus | tr '\n' ' '")) and user kept"
  docker rm -f "$BOX" >/dev/null
  docker exec ductus-pkg-db psql -U ductus -qc "DROP SCHEMA public CASCADE; CREATE SCHEMA public" >/dev/null 2>&1
}

lifecycle "Ubuntu 24.04 (.deb)" ductus-pkg-ubuntu "dpkg -i" "dpkg -i" "dpkg -r" deb "dpkg-query -W -f '\${Version}' ductus"
lifecycle "Rocky Linux 9 (.rpm)" ductus-pkg-rocky "rpm -i" "rpm -U" "rpm -e" rpm "rpm -q ductus"

echo "logs: $WORK"
if [ -z "$fail" ]; then echo PASS; else echo "FAIL:$fail"; exit 1; fi
