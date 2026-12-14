# A server with systemd for the engine under test: the .deb is installed, upgraded and reloaded in
# it as on a real one, and the machine it runs on keeps nothing of it. See compose.yaml for what it
# may and may not do there.
FROM ubuntu:24.04
RUN apt-get update \
    && apt-get install -y --no-install-recommends systemd systemd-sysv ca-certificates curl postgresql-client procps \
    && rm -rf /var/lib/apt/lists/* \
    # Nothing that looks after a machine: this one has an owner already.
    && systemctl mask systemd-networkd.service systemd-resolved.service systemd-timesyncd.service \
       systemd-sysctl.service systemd-modules-load.service systemd-udevd.service systemd-udev-trigger.service \
       systemd-logind.service systemd-remount-fs.service getty.target console-getty.service \
       apt-daily.timer apt-daily-upgrade.timer
COPY soak-sample.service soak-sample.timer /etc/systemd/system/
COPY sample.sh /usr/local/bin/soak-sample
RUN chmod 0755 /usr/local/bin/soak-sample && systemctl enable soak-sample.timer
STOPSIGNAL SIGRTMIN+3
# systemd needs to write its own cgroups; Docker mounts them read-only without --privileged.
CMD ["/bin/sh", "-c", "mount -o remount,rw /sys/fs/cgroup && exec /sbin/init"]
