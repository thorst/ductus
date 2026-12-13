# OpenSSH 6.6 (2014) limited to what servers of ten years earlier had: SHA-1 and CBC only.
FROM ubuntu:14.04
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends openssh-server \
  && mkdir -p /var/run/sshd && useradd -m -s /bin/bash lab
COPY sshd_config /etc/ssh/sshd_config
CMD ["bash", "-c", "echo \"lab:$PASSWORD\" | chpasswd; exec /usr/sbin/sshd -D -e"]
