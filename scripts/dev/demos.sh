#!/usr/bin/env bash
# Run every end-to-end demo (each prints PASS/FAIL). Same as the CI demo steps.
# Needs: a built release binary (scripts/dev/check.sh), Postgres, psql.
set -euo pipefail
cd "$(dirname "$0")/../.."
source scripts/dev/db.sh
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$HOME/target}
export BIN=$CARGO_TARGET_DIR/release/ductus
# check.sh trims the build outputs at its end, with `cargo clean` past TARGET_LIMIT_GB: then no
# binary is left, and every demo would fail without saying why.
[ -x "$BIN" ] || { echo "no release binary at $BIN: build it first (cargo build --release -p ductus)"; exit 1; }
[ -x "$HOME/.local/node/bin/node" ] && export PATH="$HOME/.local/node/bin:$PATH"
pkill -f 'ductus (run|sink|gen)' 2>/dev/null || true
pkill -x cert-server 2>/dev/null || true
# Throwaway directories (scripts/dev/slapd.sh) a stopped demo left running.
pkill -f '/tmp/ductus-ldap\.[^/]*/slapd' 2>/dev/null || true

echo "##### crash recovery";  COUNT=3000 bash scripts/demo-crash-recovery.sh | tail -3
echo "##### clean stop";      bash scripts/demo-stop.sh 2>&1 | grep -v Killed | tail -1
echo "##### database lookup"; bash scripts/demo-lookup.sh | tail -1
echo "##### http";            bash scripts/demo-http.sh | tail -1
echo "##### apis";            bash scripts/demo-apis.sh | tail -1
echo "##### files";           bash scripts/demo-files.sh | tail -1
echo "##### openpgp";         bash scripts/demo-pgp.sh | tail -1
echo "##### v0.4 release";    bash scripts/demo-v04.sh | tail -1
echo "##### runaway scripts"; bash scripts/demo-runaway.sh | tail -1
echo "##### destinations";    bash scripts/demo-destinations.sh | tail -1
echo "##### routing";         bash scripts/demo-routing.sh | tail -1
echo "##### retention";       bash scripts/demo-retention.sh | tail -1
echo "##### held area";       bash scripts/demo-held.sh | tail -1
echo "##### archive";         bash scripts/demo-archive.sh | tail -1
echo "##### database";        bash scripts/demo-database.sh | tail -1
echo "##### hotspots";        bash scripts/demo-hotspots.sh | tail -1
echo "##### fallback";        bash scripts/demo-fallback.sh | tail -1
echo "##### link-failover";   bash scripts/demo-link-failover.sh | tail -1
echo "##### when and keys";   bash scripts/demo-keys.sh | tail -1
echo "##### period resend";  bash scripts/demo-resend.sh | tail -1
echo "##### audit log";       bash scripts/demo-audit.sh | tail -1
echo "##### alerts";          bash scripts/demo-alerts.sh | tail -1
echo "##### no PHI leaks";    bash scripts/demo-canary.sh | tail -1
echo "##### v0.9 attacks";    bash scripts/demo-security.sh | tail -1
echo "##### certificates";    bash scripts/demo-certs.sh | tail -1
echo "##### TLS";             bash scripts/demo-tls.sh | tail -1
echo "##### Ductus link";     bash scripts/demo-link.sh | tail -1
echo "##### provenance";      bash scripts/demo-provenance.sh | tail -1
echo "##### moving";          bash scripts/demo-move.sh | tail -1
echo "##### process";         bash scripts/demo-process.sh | tail -1
echo "##### who may connect"; bash scripts/demo-allow.sh | tail -1
echo "##### directory";       bash scripts/demo-ldap.sh | tail -1
echo "##### one owner";       bash scripts/demo-one-owner.sh | tail -1
echo "##### web UI";          bash scripts/demo-ui.sh | tail -1
echo "##### v0.5 release";    bash scripts/demo-v05.sh | tail -1
echo "##### ductus dev";      bash scripts/demo-dev.sh | tail -1
echo "##### debugging";       bash scripts/demo-debug.sh | tail -1
echo "##### VS Code";         bash scripts/demo-vscode.sh | tail -1
echo "##### ductus try";      bash scripts/demo-try.sh | tail -1
echo "##### releases";        bash scripts/demo-release.sh | tail -1
echo "##### promote";         bash scripts/demo-promote.sh | tail -1
echo "##### v0.7 release";    bash scripts/demo-v07.sh | tail -1
echo "##### v0.8 release";    bash scripts/demo-v08.sh | tail -1
echo "##### reload";          bash scripts/demo-reload.sh | tail -1
echo "##### soak tooling";  bash scripts/demo-soak.sh 2>/dev/null | tail -1
echo "##### scale";           SHARED=300 EPIC_SECONDS=10 SAMPLED=50 bash scripts/demo-scale.sh | tail -1
