# A throwaway Active Directory domain controller for tests (scripts/dev/sqlserver-ad.sh).
FROM debian:trixie-slim
RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
  samba samba-ad-dc samba-ad-provision samba-dsdb-modules samba-vfs-modules winbind krb5-user ldb-tools \
  && rm -rf /var/lib/apt/lists/* /etc/samba/smb.conf
COPY krb5.conf /etc/krb5.conf
COPY start.sh /start.sh
CMD ["bash", "/start.sh"]
