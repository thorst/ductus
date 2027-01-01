# Security checks, advisories, fuzzing

Read before changing: `deny.toml`, `.grype.yaml`, the supply-chain and fuzz workflows, `fuzz/`,
`scripts/dev/security-tools.sh` / `scan-image.sh`, or a dependency's version because of an
advisory. The public side (what runs, the severity scale) is `docs/operate/security.md`; findings
are tracked privately in `ductus-enterprise/planning/security-findings.md` until a release fixes them.

## When a check fails

- **cargo deny, an advisory** (`error[vulnerability]`, `[unsound]`, `[yanked]`): first
  `cargo update -p <crate>@<version>` (the advisory's "Solution" line). If our own `Cargo.toml`
  names the crate, raise its minimum to the fixed version too, so nothing can resolve back.
  `bash scripts/dev/dependencies.sh` after any Cargo.lock change. When a dependency's version
  requirement blocks the fix ("dependents have version requirements that preclude updating"), look
  for a newer release of *that* dependency (0.9.2: postgresql_embedded 0.22 took zip 9 and cleared
  five zip advisories; `cargo info <crate>@<version>` or crates.io's `/dependencies` lists what it
  needs). Only when no fix reaches us: read the advisory's affected functions and our use of the
  crate, and if Ductus can't reach it, add an `ignore` entry in `deny.toml` with the date, the
  finding's row (F-number) and the reason. Never to make CI green without that.
- **A yank with no advisory** (serde 1.0.229, 2026-12-08, during 0.9.0's release): find out what it
  was before taking a version an hour old. `crates.io/api/v1/crates/<crate>/versions` says who yanked
  it and when; download both `.crate` files, compare each with its Git tag (`.cargo_vcs_info.json`
  names the commit; symlinks and Cargo.toml differ) and our lock's checksum, and read the diff,
  `build.rs` first. Clean: take the new one. Not clean, or too big to read: hold the release.
  **A yank can be a security fix before its advisory** (ecdsa 0.17.0, 2026-12-09, the day after
  0.9.0: 0.17.1's changelog has a `### Security` P-521 fix, no RustSec or GHSA yet). Read the
  changelog and the crate's README warning, then judge whether we reach the bad path (here: only
  prehashes of 66 bytes or more, and SSH's nistp521 signs a 64-byte SHA-512 digest, so no), and
  write that down where the next person looks (history), since the daily advisories issue will
  flag the release for the yank alone.
- **cargo deny, a license**: read the crate's license; if it fits LICENSING.md (permissive, or
  file-level copyleft shipped unmodified), add it to `allow` with a comment; else find another crate.
- **cargo deny, sources or bans**: a git dependency or OpenSSL arrived; don't allow it without a
  decision in `decisions.md`.
- **A fix (or a pin we need lifted) lives in a dependency** (decisions.md "Upstream fixes"): send
  it upstream either way. If it matters now (a reachable advisory, a correctness bug, something a
  user needs), don't wait for their release: fork to `github.com/thorst/<crate>` with only our
  commits, `[patch.crates-io]` pinned to the commit (root `Cargo.toml`, as tiberius is), add the
  fork to deny.toml's `allow-git`, and list it under STATUS "Waiting upstream"; remove all three
  when a release has it. If it can wait, the upstream PR alone. Before writing a PR, look at the
  crate's default branch and crates.io first: twice the fix was already there (sspi 0.24 lifted
  its pkcs1 pin; russh-sftp 4 and croner 5 left chrono), only our version or features were old.
- **npm audit**: `npm audit fix` in that folder (**not** with `--omit=dev`: that also deletes the
  dev packages from `node_modules`, and check.sh's next run stops at once with "prettier: not
  found"; `npm ci` puts them back), then `dependencies.sh` if it was `ui/`. **Run it with WSL's
  own Node** (`export PATH="$HOME/.local/node/bin:$PATH"` first, `command -v npm` says
  `~/.local/node/bin/npm`): from a script without it, `npm` is the Windows one through interop,
  the lock comes out right but `node_modules` gets rolldown's *win32* binding, and check.sh's
  Vitest stops at start with "Cannot find native binding ... npm/cli#4828" (2026-12-05; the hint
  about npm's bug is a red herring). When a fix lives only in a newer major than a dependency allows (the
  extension's vsce and mocha on minimatch 10), use package.json `overrides` with a `//overrides`
  line saying why and when to drop it, and run the extension's `npm run package` and
  `demo-vscode.sh`.
- **Grype (the image)**: a Debian package with a fix means the base image digest is behind:
  `docker buildx imagetools inspect debian:trixie-slim` and update the Dockerfile's digests (or
  merge Dependabot's pull request). Since 2026-12-09 the image stage runs `apt-get upgrade`, so
  a fix Debian has published is in the image even before Debian rebuilds `trixie-slim` (it was
  two weeks behind on glibc that day); a finding that remains is one Debian hasn't fixed yet:
  `.grype.yaml` with a reason, or wait. On a laptop it can also be
  Docker's cached `apt-get install` layer (openssl, 2026-12-07): `docker build --no-cache-filter
  stage-5 …` or look at what a fresh install gives before changing anything. One that can't reach Ductus goes in `.grype.yaml` with a reason.
- **Grype exits 1 when it couldn't scan, 2 for a finding.** An empty table with exit 1 was a full disk on enterprise's runner (it unpacks the image under `/tmp`): `scan-image.sh` prints its error and the room left, and that CI frees the runner's preinstalled SDKs first.
- **The daily advisories issue**: the same as above on `main`. On the release tag, the fix ships in
  the next release (SECURITY.md: no supported versions before 1.0); if a sender could reach it, it
  is a finding, and the release notes and an advisory say so ("Answering a vulnerability").
- **Fuzz**: `fuzz/README.md`, "When one finds something". A fuzz crash is a bug like a failing
  test: fixed with a unit test that fails without the fix.

## Answering a vulnerability

A report, the daily issue, Dependabot or check.sh says there's one. The goal is an answer within a
day; the 0.9.6 drill took minutes to a tested fix (times: `ductus-enterprise/planning/history.md`).

1. **Can it reach Ductus?** Read the advisory's affected functions and features, then look at what's
   compiled: `cargo tree -i <crate> -e features`. A feature we never turn on can be on through another
   crate (sqlx turns on serde_json's `raw_value`, which made RUSTSEC-2026-0650 reachable). When it
   looks reachable, prove it against a running `ductus dev`, never against anyone's real engine.
2. **Write it down**: a row in `security-findings.md`, severity by the rule.
3. **A test that fails**, then the fix. Only the fixed crate moves: `cargo update -p` can also re-pick
   other crates' versions of windows-sys or getrandom (2026-12-07); put those lines of `Cargo.lock`
   back, then `cargo build --locked` proves the lock is whole. Raise the minimum in our manifests, do
   the same in `fuzz/Cargo.lock`, and run `dependencies.sh`.
4. **Look for its relatives**: the same input through another door (a file, the link, an API body).
5. **Draft the advisory** (`advisory-template.md`) with the setting that avoids it, tried.
6. **Release, then publish the advisory**, the same day.

## Notes that cost a debugging session

- **The first `cargo deny check` hides most of its findings below the first screen**: on 2026-12-04
  it showed rustls's three advisories at the top and two dozen more (lettre's SMTP injection, url,
  tokio, zip) further down. Read the whole list: `cargo deny --log-level error check 2>&1 | grep -E '^error|ID:'`.
- **cargo-deny calls our path dependencies wildcards** unless the crates are `publish = false`
  (`allow-wildcard-paths` only applies to private crates): the workspace sets it once in
  `[workspace.package]` and each crate has `publish.workspace = true`. A new crate needs that line.
- **The fuzz targets live in their own workspace** (`fuzz/Cargo.toml` has `[workspace]`), with
  their own `Cargo.lock`, so the engine's lock and cargo-deny don't see libfuzzer. They depend
  only on crates without V8 (core, hl7, mllp, link): that's why intake's key reader
  (`document.rs`) and the record splitter (`split.rs`) live in `ductus-core`. A parser that should be
  fuzzed goes in a crate without V8 too.
- **`cargo fuzz` needs nightly and the repository pins stable** (`rust-toolchain.toml`): run
  `cargo +nightly fuzz ... --fuzz-dir fuzz` from the root; ClusterFuzzLite's build.sh deletes the
  toolchain file in its container. check.sh compiles the targets on stable (`cargo check`), which
  works because libFuzzer is only linked, not checked.
- **In a target, an async reader runs without a runtime**: `common.rs`'s `now()` polls once with a
  no-op waker, since in-memory readers are always ready. A target that hits `Poll::Pending` is
  using a real I/O type by mistake.
- **A seeds.sh function fed by a pipe runs in a subshell**: a counter in it never moves, and every
  piped seed overwrote the last (2026-12-04, link_frames had 1 seed of 9). Seeds are named by
  their content's hash.
- **`axum::serve` runs hyper with no timer**, so hyper's `header_read_timeout` (30 s by default)
  never ran: hyper logs "timeout `header_read_timeout` has default, but no timer set" at trace
  level and goes on. Every HTTP listener of ours (sources, the API) serves through
  `runtime/src/serve.rs` (hyper-util's auto builder with `TokioTimer`, `ConnectInfo` put on each
  request, graceful shutdown as axum's). A new HTTP listener uses `serve::serve`, never
  `axum::serve` (tests' throwaway servers may).
- **reqwest strips only `Authorization`, `Cookie` and `Proxy-Authorization` on a redirect to
  another host** (its `remove_sensitive_headers`): a header like `x-api-key` follows the
  redirect. Every client interface code reaches is built through `fetch_guard::guarded` (its
  resolver and redirect policy); `api()` clients follow same-origin redirects only (F13).
- **A guard refusal must not look like a network error**: inside reqwest it surfaces as a
  connect or redirect error, which `http_fetch` would mark `TRANSIENT` (retry forever). The guard
  wraps its reason in `fetch_guard::Refused` and `http_fetch` looks for it in the error's chain.
- **A limit a fuzz target can only reach with a huge input** (MLLP's 16 MB) is made a parameter
  (`Frames::new(max)`) that the target sets from the input's first bytes; `seeds.sh` writes those
  bytes before each seed.
- **The loader's project rule is the layout**: a module's project is the nearest folder above it
  holding `interfaces/` (`loader::outside_project`). A test that writes a bare `.ts` file in a
  temp folder has none and isn't held; one that builds a project and imports above it now fails.
- **Actions are pinned by commit with the version as a comment** (`@<sha> # v7.0.1`): Dependabot
  updates both. To pin a new one: `gh api repos/<owner>/<repo>/commits/<tag> --jq .sha`.
  ClusterFuzzLite publishes only `v1` (no point releases), so its comment says `# v1`.
- **An error on a message's path is a `Fault`** (runtime `fault.rs`, 0.9.5), not a `String`:
  `Fault::quoting(plain, full)` when interface code or another system wrote any of the text,
  `Fault::plain` only for our own words and the OS's or a connection's. Log it with
  `fault.logged(&consoles, interface)`, never `%error`; a stored error leaves the API through
  `Caller::error`. A new way to fail goes into `scripts/demo-canary.sh`, which counts the stored
  texts holding the canary first (a canary that was never there proves nothing).
- **Whose code is running, on a thread many interfaces share**: V8's continuation-preserved data
  (set in `Isolate::call`, read by `ops::running`), right after an `await` too. The stack isn't:
  an `await` drops the frames that would tell.
- **deno_core leaves `Deno.core` and `__bootstrap` on the global object**, and the embedder takes
  them away after `JsRuntime::new` (`CLOSE` in ductus-script's lib.rs). Until 0.9.8 nobody did: code
  could abort the engine with `Deno.core.ops.op_panic()` (F34). New engine JavaScript takes what it
  needs of `Deno.core` while `ops.js` loads; `interface_code_reaches_no_native_operation_but_the_services`
  walks the global object, so a leak through a new global fails it.
- **A refusal proves nothing without its opposite**: `demo-security.sh` checks an allowed counterpart
  beside each attack. A wrong XML key path had made the nested-XML attack skip the parser; the
  ordinary message's missing key showed it. A new boundary adds its attack there.
- **A scan that finds nothing may be seeing nothing**: until 0.9.6 Grype said "no vulnerabilities" of
  a binary with no crate list in it. `scan-image.sh` now counts the crates first. Builds that ship go
  through `cargo auditable` (Dockerfile, ci.yml's `windows` job); a plain `cargo build` has no list.
- **A crate tested alone has fewer features on than in the engine** (cargo unifies features over what
  it builds): a test about a dependency's feature needs it in that crate's dev-dependencies.
