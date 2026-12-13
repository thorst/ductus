# ProFTPD's own SSH and SFTP (mod_sftp): passwords only as the answer to its prompt
# (keyboard-interactive), or a key. No OpenSSH in it.
FROM debian:trixie-slim
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
  proftpd-core proftpd-mod-crypto openssh-client && rm -rf /var/lib/apt/lists/* \
  && useradd -m -s /bin/bash lab && mkdir -p /keys && ssh-keygen -q -t rsa -b 3072 -m PEM -N "" -f /keys/host
COPY proftpd.conf /etc/proftpd/proftpd.conf
CMD ["bash", "-c", "echo \"lab:$PASSWORD\" | chpasswd; ssh-keygen -e -f /lab.pub >/keys/lab.pub; exec proftpd --nodaemon"]
