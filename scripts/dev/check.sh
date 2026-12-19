#!/usr/bin/env bash
# The gates every change must pass before commit (CI runs the same):
#   web UI (format, types, lint, tests, build) -> the VS Code extension (format, types, lint,
#   unit tests) -> TypeScript's tsc fetched (scripts/dev/tsc.sh, once) -> format -> build (incl. the ductus binary, with
#   the UI embedded) -> the API document the UI is typed from is current -> the docs' reference
#   pages, the docs site and its links (when mdBook and lychee are installed) -> clippy -D warnings
#   -> the fuzz targets compile -> supply chain (cargo deny when installed, npm audit) -> all tests.
#
# Needs Node 24 for the UI (in WSL: a per-user install in ~/.local/node is picked up).
#
# Run from WSL/Linux:   bash scripts/dev/check.sh
# From Windows:         wsl -d Ubuntu -- bash /mnt/d/Projects/integration_engine/ductus/scripts/dev/check.sh
#
# Needs Postgres for the store tests (skipped if DUCTUS_TEST_DATABASE_URL is unset).
# SQL Server tests run when the local container exists (create it once: scripts/dev/sqlserver.sh).
set -euo pipefail
cd "$(dirname "$0")/../.."
[ -f ~/.cargo/env ] && source ~/.cargo/env
# Build outside /mnt (Windows drives are slow from WSL).
export CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$HOME/target}
source scripts/dev/db.sh
export DUCTUS_TEST_DATABASE_URL=${DUCTUS_TEST_DATABASE_URL:-$DUCTUS_DATABASE_URL}
if [ -z "${DUCTUS_TEST_SQLSERVER:-}" ]; then
  if { docker inspect ductus-mssql || sudo -n docker inspect ductus-mssql; } >/dev/null 2>&1; then
    DUCTUS_TEST_SQLSERVER=$(bash scripts/dev/sqlserver.sh)
    DUCTUS_TEST_SQLSERVER_TLS=$(bash scripts/dev/sqlserver.sh dir)
    export DUCTUS_TEST_SQLSERVER DUCTUS_TEST_SQLSERVER_TLS
  else
    echo "(SQL Server tests skipped: set one up with scripts/dev/sqlserver.sh)"
  fi
fi

[ -x "$HOME/.local/node/bin/node" ] && export PATH="$HOME/.local/node/bin:$PATH"
command -v npm >/dev/null || { echo "Node 24 is needed for the web UI (nodejs.org)"; exit 1; }
echo "== ui"
(
  cd ui
  [ -d node_modules ] || npm ci --no-audit --no-fund >/dev/null
  npm run -s format >/dev/null
  npm run -s check >/tmp/ductus-ui-check.log 2>&1 || { cat /tmp/ductus-ui-check.log; echo "UI CHECKS FAILED"; exit 1; }
  sed 's/\x1b\[[0-9;]*m//g' /tmp/ductus-ui-check.log | grep -E '^ *Tests +[0-9]+ passed' || true
  npm run -s build 2>&1 | grep -E 'error|UI size|over the' || true
  [ -f dist/index.html ] || { echo "UI BUILD FAILED"; exit 1; }
)
# The VS Code extension's types, lint, format and unit tests (in a real VS Code: demo-vscode.sh).
echo "== vscode extension"
(
  cd editors/vscode
  [ -d node_modules ] || npm ci --no-audit --no-fund >/dev/null
  npm run -s format >/dev/null
  npm run -s check >/tmp/ductus-vscode-check.log 2>&1 ||
    { cat /tmp/ductus-vscode-check.log; echo "VS CODE EXTENSION CHECKS FAILED"; exit 1; }
  grep -E '^ℹ (pass|fail) ' /tmp/ductus-vscode-check.log | tr '\n' ' ' || true
  echo
)
export DUCTUS_REQUIRE_UI=1
# TypeScript 7's tsc, which `validate` and its tests type-check with: fetched once (pinned) into the
# per-user cache where a build from source looks for it.
bash scripts/dev/tsc.sh >/dev/null
echo "== fmt";    cargo fmt --all
echo "== build";  cargo build --release 2>&1 | grep -E '^(warning|error)|-->' || true
# The UI's API types are generated from the API document; a changed API means new types.
if ! "$CARGO_TARGET_DIR/release/ductus" api-spec | cmp -s - ui/openapi.json; then
  "$CARGO_TARGET_DIR/release/ductus" api-spec >ui/openapi.json
  (cd ui && npm run -s api-types >/dev/null)
  echo "The API changed: updated ui/openapi.json and ui/src/api/schema.d.ts. Run check.sh again."
  exit 1
fi
# The docs' reference pages come from the binary (commands, API, settings, metrics...): written
# in place, so the diff shows what a change did to them (the CLI test fails on stale ones).
"$CARGO_TARGET_DIR/release/ductus" reference docs >/dev/null
# The docs site builds and every link inside it lands, anchors included (docs.yml runs the same).
# Only when mdBook and lychee are installed: scripts/dev/docs-tools.sh puts them in ~/.local/bin.
export PATH="$HOME/.local/bin:$PATH"
if command -v mdbook >/dev/null && command -v lychee >/dev/null; then
  echo "== docs"
  bash scripts/dev/docs-check.sh >/tmp/ductus-docs.log 2>&1 || { cat /tmp/ductus-docs.log; echo "DOCS CHECK FAILED"; exit 1; }
  grep -E 'Total' /tmp/ductus-docs.log || true
else
  echo "(docs check skipped: mdBook and lychee aren't installed; bash scripts/dev/docs-tools.sh installs them)"
fi
# The Helm chart: lint, render each mode, refusals (scripts/dev/check-helm.sh; CI's supply-chain
# job always runs it). Only when helm is installed (scripts/dev/k8s-tools.sh puts it in ~/.local/bin).
if command -v helm >/dev/null; then
  echo "== helm chart"
  bash scripts/dev/check-helm.sh >/tmp/ductus-helm.log 2>&1 || { cat /tmp/ductus-helm.log; echo "HELM CHART CHECK FAILED"; exit 1; }
else
  echo "(helm chart check skipped: helm isn't installed; bash scripts/dev/k8s-tools.sh installs it)"
fi
echo "== clippy"; cargo clippy --release --all-targets -- -D warnings 2>&1 | grep -E '^(warning|error)|-->' || true
# The fuzz targets (fuzz/, a workspace of their own) still compile against the parsers' API; they
# run in CI (fuzz.yml) and by hand (fuzz/README.md).
echo "== fuzz targets"
cargo check -q --release --manifest-path fuzz/Cargo.toml --bins 2>&1 | grep -E '^(warning|error)|-->' || true
cargo check -q --release --manifest-path fuzz/Cargo.toml --bins >/dev/null 2>&1 || { echo "FUZZ TARGETS DON'T BUILD"; exit 1; }
# What the engine is built from: cargo-deny against deny.toml (advisories, licenses, sources,
# banned crates) and npm audit of what the UI and the extension ship. Both read the network (the
# advisory databases). cargo-deny only when installed (scripts/dev/security-tools.sh puts it in
# ~/.local/bin); CI's supply-chain job always runs both. A failure: dev-guide/security.md.
echo "== supply chain"
if command -v cargo-deny >/dev/null; then
  cargo deny --log-level error check 2>&1 | grep -E '^error|ID:|─ [a-z0-9_-]+ v[0-9]' || true
  cargo deny --log-level error check >/dev/null 2>&1 || { echo "CARGO DENY FAILED (cargo deny check)"; exit 1; }
else
  echo "(cargo deny skipped: bash scripts/dev/security-tools.sh installs it)"
fi
for d in ui editors/vscode; do
  (cd "$d" && npm audit --omit=dev >/tmp/ductus-npm-audit.log 2>&1) || { cat /tmp/ductus-npm-audit.log; echo "NPM AUDIT FAILED ($d)"; exit 1; }
done
echo "== test"
# The engines tests start (dozens at once) take 8 database connections each, not the default 32:
# under traffic their pools grew until Postgres's default 100 ran out ("too many clients
# already", 2026-12-05). CI sets the same.
if DUCTUS_DATABASE_CONNECTIONS=8 cargo test --release -q 2>&1 | tee /tmp/ductus-test.log | grep -E 'test result: ok\. [1-9]|FAILED|panicked'; then :; fi
if grep -qE 'FAILED|panicked|error\[' /tmp/ductus-test.log; then
  echo "TESTS FAILED (full log: /tmp/ductus-test.log)"
  exit 1
fi
cargo clippy --release --all-targets -q -- -D warnings >/dev/null 2>&1 || { echo "CLIPPY FAILED"; exit 1; }
echo "ALL CHECKS PASSED"

# Build outputs only grow: cargo never deletes old artifacts (dependency bumps, Rust updates, a
# worktree built into the same folder); they reached 89 GB and filled the disk (2026-11-22). Past
# TARGET_LIMIT_GB (default 30) they're trimmed here, after the checks passed: first the
# incremental caches (the bulk; the next build only recompiles our own crates in full), then, if
# still over, everything (`cargo clean`: the next check.sh builds it all again).
limit_gb=${TARGET_LIMIT_GB:-30}
target_mb() { du -sm "$CARGO_TARGET_DIR" 2>/dev/null | cut -f1; }
gb() { awk "BEGIN { printf \"%.1f\", ${1:-0} / 1024 }"; }
size_mb=$(target_mb)
echo "build outputs: $CARGO_TARGET_DIR $(gb "$size_mb") GB"
if [ "${size_mb:-0}" -gt $((limit_gb * 1024)) ]; then
  rm -rf "$CARGO_TARGET_DIR"/*/incremental
  size_mb=$(target_mb)
  echo "  over $limit_gb GB: removed the incremental caches, now $(gb "$size_mb") GB"
  if [ "${size_mb:-0}" -gt $((limit_gb * 1024)) ]; then
    if cargo clean --target-dir "$CARGO_TARGET_DIR" 2>&1 | tail -n 3; [ "${PIPESTATUS[0]}" -eq 0 ]; then
      echo "  still over: cargo clean (the next check.sh builds everything again)"
    else
      echo "  still over, and cargo clean refused (above): clean it by hand"
    fi
  fi
  echo "  in WSL, the space stays taken on the Windows drive until its disk is compacted (dev-guide/scripts-ci-wsl.md, \"WSL's disk lives on E:\")"
fi
