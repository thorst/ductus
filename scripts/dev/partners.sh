#!/usr/bin/env bash
# The tests against servers set up as partners have them, each lab made (or started) and stopped
# again: a SQL Server in a Windows domain (sqlserver-ad.sh) and SFTP servers of five kinds
# (sftp-servers.sh). CI runs it on every push. check.sh doesn't (a second SQL Server and
# six more containers): run it after changing kerberos.rs, mssql.rs, sftp.rs or files.rs.
#   bash scripts/dev/partners.sh            # PROFILE=--release for a release build
set -euo pipefail
cd "$(dirname "$0")/../.."
[ -f ~/.cargo/env ] && source ~/.cargo/env
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$([ -n "${CI:-}" ] && echo target || echo "$HOME/target")}
cleanup() {
  bash scripts/dev/sqlserver-ad.sh stop
  bash scripts/dev/sftp-servers.sh stop
}
trap cleanup EXIT
bash scripts/dev/sqlserver.sh >/dev/null # its certificates
DUCTUS_TEST_SQLSERVER_TLS=$(bash scripts/dev/sqlserver.sh dir)
DUCTUS_TEST_SQLSERVER_AD=$(bash scripts/dev/sqlserver-ad.sh)
DUCTUS_TEST_SFTP=$(bash scripts/dev/sftp-servers.sh)
export DUCTUS_TEST_SQLSERVER_TLS DUCTUS_TEST_SQLSERVER_AD DUCTUS_TEST_SFTP
out=$(mktemp)
# --workspace, as the other tests are built: one package alone resolves its features differently.
# shellcheck disable=SC2086  # nothing, or --release
cargo test ${PROFILE:-} --locked --workspace --lib -- --nocapture kerberos works_with_other_servers | tee "$out"
# The tests skip without their servers: what they say shows they ran.
for said in "openssh: the connection cut" "proftpd: the connection cut" "mina: the connection cut" "sftpgo: the connection cut" \
  "old-openssh: the connection cut" "logs_in_with_kerberos_from_linux ... ok"; do
  grep -q "$said" "$out" || { echo "PARTNERS FAILED: no \`$said\`"; exit 1; }
done
rm "$out"
echo "PARTNERS PASSED"
