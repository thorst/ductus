#!/usr/bin/env bash
# The domain controller's start: makes the domain the first time, then runs it. /ready exists once
# the accounts, SPNs and SQL Server's keytab do.
set -euo pipefail
if [ ! -f /ready ]; then
  rm -rf /etc/samba/smb.conf /var/lib/samba/private/* /export
  samba-tool domain provision --server-role=dc --use-rfc2307 --dns-backend=SAMBA_INTERNAL \
    --realm=LAB.DUCTUS.TEST --domain=LAB --adminpass="$AD_PASSWORD" \
    --option="ldap server require strong auth = no" --option="dns forwarder = 127.0.0.11"
  for account in svc-ductus svc-nologin mssql; do
    samba-tool user create "$account" "$AD_PASSWORD"
    samba-tool user setexpiry "$account" --noexpiry
  done
  mkdir -p /export
  # AES for the service's tickets, as a hardened domain has it (RC4 is the default without it).
  echo "dn: CN=mssql,CN=Users,DC=lab,DC=ductus,DC=test
changetype: modify
replace: msDS-SupportedEncryptionTypes
msDS-SupportedEncryptionTypes: 24" | ldbmodify -H /var/lib/samba/private/sam.ldb
  for spn in "MSSQLSvc/localhost:$SQL_PORT" MSSQLSvc/sql2.lab.ductus.test:1433 MSSQLSvc/sql2.lab.ductus.test; do
    samba-tool spn add "$spn" mssql
    samba-tool domain exportkeytab /export/mssql.keytab --principal="$spn"
  done
  samba-tool domain exportkeytab /export/mssql.keytab --principal=mssql
  touch /ready
fi
exec samba --foreground --no-process-group --debug-stdout
