# A current OpenSSH with its defaults: what most partners run.
FROM debian:trixie-slim
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends openssh-server \
  && rm -rf /var/lib/apt/lists/* && mkdir -p /run/sshd && useradd -m -s /bin/bash lab \
  && printf 'AuthorizedKeysFile /lab.pub\nStrictModes no\n' >/etc/ssh/sshd_config.d/lab.conf
CMD ["bash", "-c", "echo \"lab:$PASSWORD\" | chpasswd; exec /usr/sbin/sshd -D -e"]
