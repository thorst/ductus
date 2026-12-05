# Fuzz targets

Every parser that reads bytes the engine didn't write, driven by [libFuzzer](https://llvm.org/docs/LibFuzzer.html)
through [cargo-fuzz](https://rust-fuzz.github.io/book/cargo-fuzz.html). A fuzzer mutates real messages
millions of times a minute and reports the input that made a target panic, hang, overflow its stack
or run out of memory. For a parser that takes input from a network peer, each of those is a remote
denial of service (a **high** finding on the scale in `docs/operate/security.md`).

| Target | What it reads | Who controls the input | Checks beyond "no crash" |
|---|---|---|---|
| `mllp_frames` | MLLP framing (`ductus-mllp`) | any MLLP sender `allow:` admits | the same frames, and the same end over the size limit, however the bytes arrive; no frame over the limit (F1); a framed message reads back as itself |
| `hl7_message` | HL7 v2: delimiters, paths, the ACK (`ductus-hl7`) | every HL7 sender | our ACK parses and names the message it answers |
| `link_frames` | the Ductus link's frames (`ductus-link`) | a peer engine with an accepted certificate | a decoded frame encodes and decodes to itself |
| `keys_xml` | intake's XML reader and key paths (`ductus-core` `document`) | every XML sender | (stack depth: security finding F2) |
| `keys_json` | intake's JSON keys (serde_json underneath) | every JSON sender | |
| `keys_csv` | intake's CSV and fixed-width keys | file and HTTP senders | |
| `file_records` | a file's records: lines, CSV, HL7 batches (`ductus-core` `split`) | whoever writes the files a source picks up | resuming at a record's end (a restart) reads exactly the records after it |
| `key_paths` | key paths in interface.yaml, every format | the project's developers | an HL7 path prints as text that parses back to itself |
| `interface_yaml` | interface.yaml into its settings | the project's developers | |

Not here, and why: the HTTP source's and the API's request parsing is hyper's and axum's (fuzzed
upstream; our routing and extractors are covered by the 0.9.4 review); OpenPGP files are rPGP's
(fuzzed upstream); interface code's own parsing (`msg.get`, `parseXml`) runs in V8, where a runaway
is a JavaScript error the engine already contains (the runaway guard), not a crash.

## Running them

They need a nightly Rust (the sanitizers) and cargo-fuzz, once:

```bash
rustup toolchain install nightly --profile minimal
cargo install cargo-fuzz --locked
```

Then, from the repository's root:

```bash
bash fuzz/seeds.sh                                  # the seed corpus, into fuzz/corpus/<target>
cargo +nightly fuzz run -O --fuzz-dir fuzz keys_xml -- -max_total_time=60
cargo +nightly fuzz list --fuzz-dir fuzz            # every target
```

`-O` builds with optimizations (as CI does): ten times the runs a second. A crash prints the panic
and writes the input to `fuzz/artifacts/<target>/crash-<hash>`; run that input alone with
`cargo +nightly fuzz run -O --fuzz-dir fuzz <target> fuzz/artifacts/<target>/crash-<hash>`.

## When one finds something

1. Reproduce it with the command above and read the panic.
2. Fix it in the crate, with a unit test beside the code that fails without the fix (the input,
   cut down to what matters, goes in the test: see `document.rs`'s deeply nested XML and
   `ductus-hl7`'s line-break separator, the first two this found).
   A limit (a size, a depth) a target can only reach with a huge input is made a parameter the
   target sets small, from the input's first bytes: `mllp_frames` reads its size limit so.
3. If a sender could reach it, it's a finding: a row in the private `security-findings.md`, and an
   advisory if a release had it (`dev-guide/security.md`).

## In CI

`.github/workflows/fuzz.yml` runs every target with AddressSanitizer through
[ClusterFuzzLite](https://google.github.io/clusterfuzzlite/): ten minutes in all on every push to
`main` that changes code, an hour every night. The corpus it grows is kept between runs as the
workflow's artifacts; a crash fails the run and its input is in the run's artifacts.
`.clusterfuzzlite/build.sh` is the build, and the same script serves OSS-Fuzz.

The targets also compile on the stable Rust: `scripts/dev/check.sh` runs `cargo check` on them, so a
change to a parser's API that breaks a target fails there, not first in the nightly run.
