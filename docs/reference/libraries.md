# Libraries and versions

Everything this version of Ductus is built from, for a security or legal review: every Rust crate in the
Linux and Windows builds of the `ductus` binary and every npm package in the web UI it serves, with its
version and license. The ones a review usually asks about first come first. The lists include the crates
that only run while the binary is compiled (macros, build scripts), since they shape it too.

Nothing on this page is downloaded when Ductus runs, except Postgres for `ductus dev` (below). The binary
needs only the operating system's C library on Linux (glibc 2.34 or later).

- Rust crates: **745** (718 in the Linux build, 729 in the Windows build)
- npm packages in the web UI: **102**
- TypeScript **7.0.2** (Microsoft, Apache-2.0): its compiler, `tsc` (a native program), ships beside the binary in every package, and `ductus validate` type-checks interface code with it

## The notable ones

| Library | Version | License | What it does in Ductus | In |
|---|---|---|---|---|
| `v8` | 150.4.0 | MIT | Google's V8 JavaScript engine (V8 15.0.245.2): runs interface code | Linux, Windows |
| `deno_core` | 0.413.0 | MIT | Embeds V8: modules, async calls, the bridge between interface code and the engine | Linux, Windows |
| `rustls` | 0.23.48 | Apache-2.0 OR ISC OR MIT | TLS for every connection the engine makes or accepts | Linux, Windows |
| `aws-lc-rs` | 1.18.1 | ISC AND (Apache-2.0 OR ISC) | The cryptography under TLS (AWS-LC; post-quantum key exchange preferred) | Linux, Windows |
| `rustls-platform-verifier` | 0.7.1 | MIT OR Apache-2.0 | Checks certificates against the operating system's trusted roots | Linux, Windows |
| `sqlx` | 0.9.1 | MIT OR Apache-2.0 | PostgreSQL: the engine's store and queue, and `db()` calls to Postgres | Linux, Windows |
| `tiberius` (fork) | 0.13.0 | MIT/Apache-2.0 | SQL Server for `db()` calls (our fork: Windows logins) | Linux, Windows |
| `tokio` | 1.54.1 | MIT | The asynchronous runtime: sockets, timers, tasks | Linux, Windows |
| `hyper` | 1.13.0 | MIT | HTTP/1 and HTTP/2, under the API, HTTP sources and destinations | Linux, Windows |
| `axum` | 0.8.9 | MIT | The REST API and the web UI's server | Linux, Windows |
| `reqwest` | 0.13.5 | MIT OR Apache-2.0 | Outgoing HTTP: destinations, `fetch()`, webhooks | Linux, Windows |
| `russh` | 0.66.1 | Apache-2.0 | SFTP sources and destinations (SSH) | Linux, Windows |
| `ldap3` | 0.12.1 | MIT/Apache-2.0 | Sign-in with LDAP or Active Directory | Linux, Windows |
| `lettre` | 0.11.26 | MIT | Alert email (SMTP) | Linux, Windows |
| `argon2` | 0.5.3, 0.6.0 | MIT OR Apache-2.0 | Hashes local accounts' passwords (argon2id) | Linux, Windows |
| `chacha20poly1305` | 0.11.0 | Apache-2.0 OR MIT | Encrypts secrets files | Linux, Windows |
| `postgresql_embedded` | 0.22.0 | (Apache-2.0 OR MIT) AND PostgreSQL | `ductus dev`: downloads and runs Postgres for a laptop | Linux, Windows |
| `serde_yaml_ng` | 0.10.0 | MIT | Reads the project's YAML files | Linux, Windows |
| `gix` | 0.91.0 | MIT OR Apache-2.0 | Reads the project's git commit at each start (gitoxide; no `git` needed on the server) | Linux, Windows |
| `clap` | 4.6.10 | MIT OR Apache-2.0 | The `ductus` command line | Linux, Windows |
| `windows-service` | 0.8.1 | MIT OR Apache-2.0 | Runs as a Windows service | Windows |
| TypeScript | 7.0.2 | Apache-2.0 | Type-checks interface code (`validate`, and so the deploy gate): its `tsc` in a `typescript` folder beside the binary, pinned by `scripts/dev/tsc.sh` | Linux, Windows |
| `react` (npm) | 19.3.1 | MIT | The web UI's components | the web UI |
| `react-dom` (npm) | 19.3.1 | MIT | Renders them in the browser | the web UI |
| `@tanstack/react-router` (npm) | 1.170.46 | MIT | The web UI's pages and links | the web UI |
| `@tanstack/react-query` (npm) | 5.108.4 | MIT | Reads the REST API and keeps pages current | the web UI |
| `radix-ui` (npm) | 1.8.1 | MIT | Accessible menus, dialogs and controls | the web UI |
| `openapi-fetch` (npm) | 0.17.0 | MIT | The typed REST API client | the web UI |

## Downloaded by `ductus dev`

`ductus dev` (the engine with its own database, for a developer's machine) downloads **PostgreSQL 18.6.0**
once per user: zonky's binaries from Maven Central (about 30 MB), under the PostgreSQL License. Servers never
download it: production uses your own PostgreSQL.

## Data taken from other projects

The SDK's definitions of the HL7 v2.5 segments it doesn't define by hand (114 of the 150: their fields, and the
data types they use) are generated from **hl7apy 1.3.5**'s v2.5 tables (CRS4, MIT License,
<https://github.com/crs4/hl7apy>) by `scripts/dev/hl7-segments.py` into `sdk/src/segments-v25.ts`. Only the data
is taken; no hl7apy code is in Ductus. Its copyright notice: "Copyright (c) 2012-2018, CRS4", with the MIT
License's permission notice, which `sdk/src/segments-v25.ts` carries too.

## Licenses

How many libraries use each license expression (`A OR B`: the library may be used under either).

| License | Rust crates | npm packages |
|---|---|---|
| MIT OR Apache-2.0 | 354 |  |
| MIT | 128 | 98 |
| Apache-2.0 OR MIT | 91 |  |
| Apache-2.0 | 46 | 1 |
| MIT/Apache-2.0 | 28 |  |
| Unicode-3.0 | 25 |  |
| BSD-3-Clause | 13 |  |
| Unlicense OR MIT | 9 |  |
| ISC | 4 | 1 |
| Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | 4 |  |
| Unlicense/MIT | 4 |  |
| (Apache-2.0 OR MIT) AND PostgreSQL | 3 |  |
| Apache-2.0 OR ISC OR MIT | 3 |  |
| (MIT OR Apache-2.0) AND Unicode-3.0 | 2 |  |
| 0BSD | 1 | 1 |
| Apache-2.0 OR BSL-1.0 | 2 |  |
| Apache-2.0/MIT | 2 |  |
| BSD-3-Clause OR MIT OR Apache-2.0 | 2 |  |
| CC0-1.0 OR MIT-0 OR Apache-2.0 | 2 |  |
| MIT OR Zlib OR Apache-2.0 | 2 |  |
| MPL-2.0 | 2 |  |
| Zlib | 2 |  |
| Zlib OR Apache-2.0 OR MIT | 2 |  |
| (Apache-2.0 OR MIT) AND BSD-3-Clause | 1 |  |
| 0BSD OR MIT OR Apache-2.0 | 1 |  |
| Apache-2.0 / MIT | 1 |  |
| Apache-2.0 OR BSL-1.0 OR MIT | 1 |  |
| Apache-2.0 WITH LLVM-exception | 1 |  |
| BSD-2-Clause OR Apache-2.0 OR MIT | 1 |  |
| BSD-3-Clause AND BSD-2-Clause | 1 |  |
| bzip2-1.0.6 | 1 |  |
| CDLA-Permissive-2.0 | 1 |  |
| ISC AND (Apache-2.0 OR ISC) | 1 |  |
| ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0) | 1 |  |
| MIT AND BSD-3-Clause | 1 |  |
| MIT-0 | 1 |  |
| MPL-2.0+ | 1 |  |
| Unlicense |  | 1 |

## Every Rust crate

| Crate | Version | License | Linux | Windows |
|---|---|---|---|---|
| `adler2` | 2.0.1 | 0BSD OR MIT OR Apache-2.0 | ✓ | ✓ |
| `aead` | 0.5.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `aead` | 0.6.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `aes` | 0.8.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `aes` | 0.9.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `aes-gcm` | 0.10.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `aes-gcm` | 0.11.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `aes-kw` | 0.2.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ahash` | 0.8.12 | MIT OR Apache-2.0 | ✓ | ✓ |
| `aho-corasick` | 1.1.5 | Unlicense OR MIT | ✓ | ✓ |
| `allocator-api2` | 0.2.21 | MIT OR Apache-2.0 | ✓ | ✓ |
| `anstream` | 1.0.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `anstyle` | 1.0.14 | MIT OR Apache-2.0 | ✓ | ✓ |
| `anstyle-parse` | 1.0.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `anstyle-query` | 1.1.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `anstyle-wincon` | 3.0.11 | MIT OR Apache-2.0 |  | ✓ |
| `anyhow` | 1.0.105 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ar_archive_writer` | 0.5.3 | Apache-2.0 WITH LLVM-exception | ✓ | ✓ |
| `arc-swap` | 1.9.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `argon2` | 0.5.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `argon2` | 0.6.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `arraydeque` | 0.5.1 | MIT/Apache-2.0 | ✓ | ✓ |
| `arrayvec` | 0.7.8 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ascii` | 1.1.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `asn1-rs` | 0.7.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `asn1-rs-derive` | 0.6.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `asn1-rs-impl` | 0.2.0 | MIT/Apache-2.0 | ✓ | ✓ |
| `ast_node` | 5.0.0 | Apache-2.0 | ✓ | ✓ |
| `async-recursion` | 1.2.0 | MIT OR Apache-2.0 | ✓ |  |
| `async-trait` | 0.1.92 | MIT OR Apache-2.0 | ✓ | ✓ |
| `asynchronous-codec` | 0.7.0 | MIT | ✓ | ✓ |
| `atoi` | 2.0.0 | MIT | ✓ | ✓ |
| `atomic-waker` | 1.1.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `autocfg` | 1.5.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `aws-lc-rs` | 1.18.1 | ISC AND (Apache-2.0 OR ISC) | ✓ | ✓ |
| `aws-lc-sys` | 0.45.0 | ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT) AND (Apache-2.0 OR ISC OR MIT-0) | ✓ | ✓ |
| `axum` | 0.8.9 | MIT | ✓ | ✓ |
| `axum-core` | 0.5.6 | MIT | ✓ | ✓ |
| `base16ct` | 0.2.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `base16ct` | 1.0.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `base64` | 0.22.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `base64` | 0.23.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `base64-simd` | 0.8.0 | MIT | ✓ | ✓ |
| `base64ct` | 1.8.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `bcrypt-pbkdf` | 0.11.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `better_scoped_tls` | 1.0.1 | Apache-2.0 | ✓ | ✓ |
| `bindgen` | 0.72.1 | BSD-3-Clause | ✓ | ✓ |
| `bit-set` | 0.8.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `bit-vec` | 0.8.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `bitfields` | 1.0.3 | MIT | ✓ | ✓ |
| `bitfields-impl` | 1.0.3 | MIT | ✓ | ✓ |
| `bitflags` | 2.13.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `bitvec` | 1.1.1 | MIT | ✓ | ✓ |
| `blake2` | 0.10.6 | MIT OR Apache-2.0 | ✓ | ✓ |
| `blake2` | 0.11.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `block-buffer` | 0.10.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `block-buffer` | 0.12.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `block-padding` | 0.3.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `block-padding` | 0.4.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `blowfish` | 0.9.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `blowfish` | 0.10.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `borrow-or-share` | 0.2.4 | MIT-0 | ✓ | ✓ |
| `boxed_error` | 0.2.3 | MIT | ✓ | ✓ |
| `bstr` | 1.13.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `buffer-redux` | 1.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `bumpalo` | 3.20.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `bytecount` | 0.6.9 | Apache-2.0/MIT | ✓ | ✓ |
| `bytemuck` | 1.25.2 | Zlib OR Apache-2.0 OR MIT | ✓ |  |
| `byteorder` | 1.5.0 | Unlicense OR MIT | ✓ | ✓ |
| `bytes` | 1.12.2 | MIT | ✓ | ✓ |
| `bytes-str` | 0.2.9 | Apache-2.0 | ✓ | ✓ |
| `bzip2` | 0.6.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `calendrical_calculations` | 0.2.4 | Apache-2.0 | ✓ | ✓ |
| `camellia` | 0.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `capacity_builder` | 0.5.0 | MIT | ✓ | ✓ |
| `capacity_builder_macros` | 0.3.0 | MIT | ✓ | ✓ |
| `cast5` | 0.11.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `castaway` | 0.2.4 | MIT | ✓ | ✓ |
| `cbc` | 0.2.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `cc` | 1.6.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `cexpr` | 0.6.0 | Apache-2.0/MIT | ✓ | ✓ |
| `cfb-mode` | 0.8.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `cfg_aliases` | 0.2.2 | MIT | ✓ |  |
| `cfg-if` | 1.0.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `chacha20` | 0.10.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `chacha20poly1305` | 0.11.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `chrono` | 0.4.45 | MIT OR Apache-2.0 | ✓ | ✓ |
| `cipher` | 0.4.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `cipher` | 0.5.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `clang-sys` | 1.9.1 | Apache-2.0 | ✓ | ✓ |
| `clap` | 4.6.10 | MIT OR Apache-2.0 | ✓ | ✓ |
| `clap_builder` | 4.6.10 | MIT OR Apache-2.0 | ✓ | ✓ |
| `clap_derive` | 4.6.9 | MIT OR Apache-2.0 | ✓ | ✓ |
| `clap_lex` | 1.1.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `clru` | 0.6.3 | MIT | ✓ | ✓ |
| `cmac` | 0.7.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `cmake` | 0.1.58 | MIT OR Apache-2.0 | ✓ | ✓ |
| `cmov` | 0.5.4 | Apache-2.0 OR MIT | ✓ | ✓ |
| `colorchoice` | 1.0.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `compact_str` | 0.7.1 | MIT | ✓ | ✓ |
| `connection-string` | 0.2.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `const-oid` | 0.9.6 | Apache-2.0 OR MIT | ✓ | ✓ |
| `const-oid` | 0.10.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `constant_time_eq` | 0.6.2 | CC0-1.0 OR MIT-0 OR Apache-2.0 | ✓ | ✓ |
| `convert_case` | 0.10.0 | MIT | ✓ | ✓ |
| `cooked-waker` | 5.0.0 | MPL-2.0 | ✓ | ✓ |
| `core_detect` | 1.0.0 | MIT/Apache-2.0 | ✓ | ✓ |
| `core_maths` | 0.1.1 | MIT | ✓ | ✓ |
| `cpubits` | 0.1.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `cpufeatures` | 0.2.17 | MIT OR Apache-2.0 | ✓ | ✓ |
| `cpufeatures` | 0.3.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `crc` | 3.4.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `crc-catalog` | 2.5.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `crc24` | 0.1.6 | MIT/Apache-2.0 | ✓ | ✓ |
| `crc32fast` | 1.5.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `croner` | 5.0.1 | MIT | ✓ | ✓ |
| `crossbeam-channel` | 0.5.17 | MIT OR Apache-2.0 |  | ✓ |
| `crossbeam-queue` | 0.3.14 | MIT OR Apache-2.0 | ✓ | ✓ |
| `crossbeam-utils` | 0.8.23 | MIT OR Apache-2.0 | ✓ | ✓ |
| `crypto-bigint` | 0.5.5 | Apache-2.0 OR MIT | ✓ | ✓ |
| `crypto-bigint` | 0.7.11 | Apache-2.0 OR MIT | ✓ | ✓ |
| `crypto-common` | 0.1.7 | MIT OR Apache-2.0 | ✓ | ✓ |
| `crypto-common` | 0.2.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `crypto-mac` | 0.11.0 | MIT OR Apache-2.0 | ✓ |  |
| `crypto-primes` | 0.7.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `csv` | 1.4.0 | Unlicense/MIT | ✓ | ✓ |
| `csv-core` | 0.1.13 | Unlicense/MIT | ✓ | ✓ |
| `ctr` | 0.9.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ctr` | 0.10.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ctutils` | 0.4.8 | Apache-2.0 OR MIT | ✓ | ✓ |
| `curve25519-dalek` | 4.1.3 | BSD-3-Clause | ✓ | ✓ |
| `curve25519-dalek` | 5.1.0 | BSD-3-Clause | ✓ | ✓ |
| `curve25519-dalek-derive` | 0.1.1 | MIT/Apache-2.0 | ✓ | ✓ |
| `cx448` | 0.1.1 | BSD-3-Clause | ✓ | ✓ |
| `darling` | 0.20.11 | MIT | ✓ | ✓ |
| `darling_core` | 0.20.11 | MIT | ✓ | ✓ |
| `darling_macro` | 0.20.11 | MIT | ✓ | ✓ |
| `dashmap` | 6.2.1 | MIT | ✓ | ✓ |
| `data-encoding` | 2.11.1 | MIT | ✓ | ✓ |
| `data-url` | 0.3.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `dbl` | 0.3.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `debugid` | 0.8.0 | Apache-2.0 | ✓ | ✓ |
| `delegate` | 0.13.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `deno_ast` | 0.53.3 | MIT | ✓ | ✓ |
| `deno_core` | 0.413.0 | MIT | ✓ | ✓ |
| `deno_error` | 0.7.1 | MIT | ✓ | ✓ |
| `deno_error_macro` | 0.7.1 | MIT | ✓ | ✓ |
| `deno_media_type` | 0.4.0 | MIT | ✓ | ✓ |
| `deno_ops` | 0.289.0 | MIT | ✓ | ✓ |
| `deno_path_util` | 0.6.4 | MIT | ✓ | ✓ |
| `deno_terminal` | 0.2.3 | MIT | ✓ | ✓ |
| `deno_unsync` | 0.4.4 | MIT | ✓ | ✓ |
| `deno_v8` | 0.5.0 | MIT | ✓ | ✓ |
| `der` | 0.7.10 | Apache-2.0 OR MIT | ✓ | ✓ |
| `der` | 0.8.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `der-parser` | 10.0.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `deranged` | 0.5.8 | MIT OR Apache-2.0 | ✓ | ✓ |
| `derive_builder` | 0.20.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `derive_builder_core` | 0.20.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `derive_builder_macro` | 0.20.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `derive_more` | 2.1.1 | MIT | ✓ | ✓ |
| `derive_more-impl` | 2.1.1 | MIT | ✓ | ✓ |
| `des` | 0.8.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `des` | 0.9.0 | MIT OR Apache-2.0 | ✓ |  |
| `digest` | 0.10.7 | MIT OR Apache-2.0 | ✓ | ✓ |
| `digest` | 0.11.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `diplomat` | 0.16.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `diplomat_core` | 0.16.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `diplomat-runtime` | 0.16.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `displaydoc` | 0.2.7 | MIT OR Apache-2.0 | ✓ | ✓ |
| `dotenvy` | 0.15.7 | MIT | ✓ | ✓ |
| `dprint-swc-ext` | 0.26.1 | MIT | ✓ | ✓ |
| `dsa` | 0.6.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `dunce` | 1.0.5 | CC0-1.0 OR MIT-0 OR Apache-2.0 | ✓ | ✓ |
| `eax` | 0.5.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ecdsa` | 0.16.9 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ecdsa` | 0.17.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ed25519` | 2.2.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ed25519` | 3.0.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ed25519-dalek` | 2.2.0 | BSD-3-Clause | ✓ | ✓ |
| `ed25519-dalek` | 3.0.0 | BSD-3-Clause | ✓ | ✓ |
| `either` | 1.18.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `elliptic-curve` | 0.13.8 | Apache-2.0 OR MIT | ✓ | ✓ |
| `elliptic-curve` | 0.14.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `email_address` | 0.2.9 | MIT | ✓ | ✓ |
| `email-encoding` | 0.4.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `embed-resource` | 3.0.12 | MIT | ✓ | ✓ |
| `encoding_rs` | 0.8.42 | (Apache-2.0 OR MIT) AND BSD-3-Clause | ✓ | ✓ |
| `enum_dispatch` | 0.3.13 | MIT OR Apache-2.0 | ✓ | ✓ |
| `enumflags2` | 0.7.12 | MIT OR Apache-2.0 | ✓ | ✓ |
| `enumflags2_derive` | 0.7.12 | MIT OR Apache-2.0 | ✓ | ✓ |
| `equivalent` | 1.0.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `errno` | 0.3.14 | MIT OR Apache-2.0 | ✓ | ✓ |
| `etcetera` | 0.11.0 | MIT OR Apache-2.0 |  | ✓ |
| `event-listener` | 5.4.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `fancy-regex` | 0.20.2 | MIT | ✓ | ✓ |
| `faster-hex` | 2.1.0 | MIT | ✓ | ✓ |
| `fastrand` | 2.5.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ff` | 0.13.1 | MIT/Apache-2.0 | ✓ | ✓ |
| `ff` | 0.14.0 | MIT/Apache-2.0 | ✓ | ✓ |
| `filetime` | 0.2.29 | MIT/Apache-2.0 | ✓ | ✓ |
| `find-msvc-tools` | 0.1.14 | MIT OR Apache-2.0 | ✓ | ✓ |
| `flate2` | 1.1.11 | MIT OR Apache-2.0 | ✓ | ✓ |
| `fluent-uri` | 0.4.1 | MIT | ✓ | ✓ |
| `fnv` | 1.0.7 | Apache-2.0 / MIT | ✓ | ✓ |
| `foldhash` | 0.2.0 | Zlib | ✓ | ✓ |
| `form_urlencoded` | 1.2.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `from_variant` | 3.0.0 | Apache-2.0 | ✓ | ✓ |
| `fs_extra` | 1.3.0 | MIT | ✓ | ✓ |
| `fslock` | 0.2.1 | MIT | ✓ | ✓ |
| `funty` | 2.0.0 | MIT | ✓ | ✓ |
| `futures` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `futures-channel` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `futures-core` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `futures-executor` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `futures-intrusive` | 0.5.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `futures-io` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `futures-macro` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `futures-sink` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `futures-task` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `futures-timer` | 3.0.4 | MIT/Apache-2.0 | ✓ | ✓ |
| `futures-util` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `generic-array` | 0.14.7 | MIT | ✓ | ✓ |
| `getrandom` | 0.2.17 | MIT OR Apache-2.0 | ✓ | ✓ |
| `getrandom` | 0.3.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `getrandom` | 0.4.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ghash` | 0.5.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ghash` | 0.6.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `gix` | 0.91.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-actor` | 0.45.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-bitmap` | 0.6.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-chunk` | 0.10.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-command` | 0.12.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-commitgraph` | 0.43.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-config` | 0.63.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-config-value` | 0.21.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-date` | 0.19.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-diff` | 0.71.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-discover` | 0.58.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-error` | 0.5.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-fs` | 1.0.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-glob` | 0.30.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-hash` | 0.29.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-hashtable` | 0.19.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-ignore` | 0.25.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-index` | 0.59.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-lock` | 27.0.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-macros` | 0.2.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-object` | 0.67.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-odb` | 0.88.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-pack` | 0.78.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-packetline` | 0.24.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-parallel` | 0.50.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-path` | 0.14.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-protocol` | 0.69.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-quote` | 0.10.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-ref` | 0.70.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-refspec` | 0.48.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-revision` | 0.53.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-revwalk` | 0.39.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-sec` | 0.17.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-shallow` | 0.16.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-tempfile` | 27.0.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-trace` | 0.3.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-transport` | 0.63.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-traverse` | 0.65.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-url` | 0.41.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-utils` | 0.5.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-validate` | 0.13.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-worktree` | 0.60.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `gix-zlib` | 0.4.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `glob` | 0.3.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `group` | 0.13.0 | MIT/Apache-2.0 | ✓ | ✓ |
| `group` | 0.14.0 | MIT/Apache-2.0 | ✓ | ✓ |
| `gzip-header` | 1.1.0 | MIT/Apache-2.0 | ✓ | ✓ |
| `h2` | 0.4.19 | MIT | ✓ | ✓ |
| `hashbrown` | 0.14.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hashbrown` | 0.16.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hashbrown` | 0.17.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hashlink` | 0.11.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `heck` | 0.5.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hex` | 0.4.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hex-literal` | 1.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hkdf` | 0.12.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hkdf` | 0.13.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hmac` | 0.12.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hmac` | 0.13.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `home` | 0.5.12 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hostname` | 0.4.2 | MIT | ✓ | ✓ |
| `hstr` | 3.0.6 | Apache-2.0 | ✓ | ✓ |
| `http` | 1.5.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `http-body` | 1.1.0 | MIT | ✓ | ✓ |
| `http-body-util` | 0.1.5 | MIT | ✓ | ✓ |
| `httparse` | 1.10.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `httpdate` | 1.0.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hybrid-array` | 0.4.15 | MIT OR Apache-2.0 | ✓ | ✓ |
| `hyper` | 1.13.0 | MIT | ✓ | ✓ |
| `hyper-rustls` | 0.27.10 | Apache-2.0 OR ISC OR MIT | ✓ | ✓ |
| `hyper-util` | 0.1.21 | MIT | ✓ | ✓ |
| `iana-time-zone` | 0.1.65 | MIT OR Apache-2.0 | ✓ | ✓ |
| `icu_calendar` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_calendar_data` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_collections` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_locale_core` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_locale_fallback` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_locale_fallback_data` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_normalizer` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_normalizer_data` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_properties` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_properties_data` | 2.3.0 | Unicode-3.0 | ✓ | ✓ |
| `icu_provider` | 2.3.1 | Unicode-3.0 | ✓ | ✓ |
| `idea` | 0.5.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ident_case` | 1.0.1 | MIT/Apache-2.0 | ✓ | ✓ |
| `idna` | 1.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `idna_adapter` | 1.2.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `if_chain` | 1.0.3 | MIT/Apache-2.0 | ✓ | ✓ |
| `indexmap` | 2.14.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `inout` | 0.1.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `inout` | 0.2.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `inventory` | 0.3.24 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ipnet` | 2.12.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `is_terminal_polyfill` | 1.70.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `is-macro` | 0.3.8 | Apache-2.0 | ✓ | ✓ |
| `itertools` | 0.13.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `itoa` | 1.0.18 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ixdtf` | 0.6.6 | Unicode-3.0 | ✓ | ✓ |
| `jiff` | 1.1.0 | Unlicense OR MIT | ✓ | ✓ |
| `jiff-core` | 1.1.0 | Unlicense OR MIT | ✓ | ✓ |
| `jiff-tzdb` | 1.0.0 | Unlicense OR MIT | ✓ | ✓ |
| `jiff-tzdb-platform` | 1.0.0 | Unlicense OR MIT |  | ✓ |
| `jobserver` | 0.1.35 | MIT OR Apache-2.0 | ✓ | ✓ |
| `jsonschema` | 0.64.1 | MIT | ✓ | ✓ |
| `jsonschema-regex` | 0.64.1 | MIT | ✓ | ✓ |
| `jsonschema-value` | 0.64.1 | MIT | ✓ | ✓ |
| `k256` | 0.13.4 | Apache-2.0 OR MIT | ✓ | ✓ |
| `keccak` | 0.1.6 | Apache-2.0 OR MIT | ✓ | ✓ |
| `keccak` | 0.2.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `kem` | 0.3.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `lazy_static` | 1.5.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `lber` | 0.5.1 | MIT | ✓ | ✓ |
| `ldap3` | 0.12.1 | MIT/Apache-2.0 | ✓ | ✓ |
| `lettre` | 0.11.26 | MIT | ✓ | ✓ |
| `libbz2-rs-sys` | 0.2.7 | bzip2-1.0.6 | ✓ | ✓ |
| `libc` | 0.2.191 | MIT OR Apache-2.0 | ✓ | ✓ |
| `libloading` | 0.8.9 | ISC | ✓ | ✓ |
| `liblzma` | 0.4.8 | MIT OR Apache-2.0 | ✓ | ✓ |
| `liblzma-sys` | 0.4.9 | MIT OR Apache-2.0 | ✓ | ✓ |
| `libm` | 0.2.16 | MIT | ✓ | ✓ |
| `linux-raw-sys` | 0.4.15 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | ✓ | ✓ |
| `linux-raw-sys` | 0.12.1 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | ✓ | ✓ |
| `litemap` | 0.8.3 | Unicode-3.0 | ✓ | ✓ |
| `lock_api` | 0.4.14 | MIT OR Apache-2.0 | ✓ | ✓ |
| `lock_api` | 0.5.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `log` | 0.4.35 | MIT OR Apache-2.0 | ✓ | ✓ |
| `matchers` | 0.2.0 | MIT | ✓ | ✓ |
| `matchit` | 0.8.4 | MIT AND BSD-3-Clause | ✓ | ✓ |
| `md-5` | 0.10.6 | MIT OR Apache-2.0 | ✓ | ✓ |
| `md-5` | 0.11.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `md4` | 0.11.0 | MIT OR Apache-2.0 | ✓ |  |
| `md5` | 0.8.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `memchr` | 2.8.3 | Unlicense OR MIT | ✓ | ✓ |
| `memmap2` | 0.9.12 | MIT OR Apache-2.0 | ✓ | ✓ |
| `micromap` | 0.3.0 | MIT | ✓ | ✓ |
| `mime` | 0.3.17 | MIT OR Apache-2.0 | ✓ | ✓ |
| `minimal-lexical` | 0.2.1 | MIT/Apache-2.0 | ✓ | ✓ |
| `miniz_oxide` | 0.8.9 | MIT OR Zlib OR Apache-2.0 | ✓ | ✓ |
| `miniz_oxide` | 0.9.1 | MIT OR Zlib OR Apache-2.0 | ✓ | ✓ |
| `mio` | 1.2.4 | MIT | ✓ | ✓ |
| `ml-dsa` | 0.1.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ml-kem` | 0.3.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `module-lattice` | 0.2.6 | Apache-2.0 OR MIT | ✓ | ✓ |
| `multiversion_no_op` | 1.0.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `new_debug_unreachable` | 1.0.6 | MIT | ✓ | ✓ |
| `nix` | 0.31.3 | MIT | ✓ |  |
| `nom` | 7.1.3 | MIT | ✓ | ✓ |
| `nom` | 8.0.0 | MIT | ✓ | ✓ |
| `nonempty` | 0.12.0 | MIT | ✓ | ✓ |
| `nu-ansi-term` | 0.50.3 | MIT | ✓ | ✓ |
| `num_cpus` | 1.17.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `num_enum` | 0.7.6 | BSD-3-Clause OR MIT OR Apache-2.0 | ✓ | ✓ |
| `num_enum_derive` | 0.7.6 | BSD-3-Clause OR MIT OR Apache-2.0 | ✓ | ✓ |
| `num-bigint` | 0.4.8 | MIT OR Apache-2.0 | ✓ | ✓ |
| `num-bigint` | 0.5.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `num-bigint-dig` | 0.8.6 | MIT/Apache-2.0 | ✓ | ✓ |
| `num-cmp` | 0.1.0 | MIT/Apache-2.0 | ✓ | ✓ |
| `num-conv` | 0.2.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `num-derive` | 0.5.1 | MIT OR Apache-2.0 | ✓ |  |
| `num-integer` | 0.1.47 | MIT OR Apache-2.0 | ✓ | ✓ |
| `num-iter` | 0.1.46 | MIT OR Apache-2.0 | ✓ | ✓ |
| `num-traits` | 0.2.19 | MIT OR Apache-2.0 | ✓ | ✓ |
| `object` | 0.39.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ocb3` | 0.1.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `oid` | 0.2.1 | MIT OR Apache-2.0 | ✓ |  |
| `oid-registry` | 0.8.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `once_cell` | 1.21.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `once_cell_polyfill` | 1.70.2 | MIT OR Apache-2.0 |  | ✓ |
| `opaque-debug` | 0.3.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `openssl-probe` | 0.2.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `outref` | 0.5.2 | MIT | ✓ | ✓ |
| `p256` | 0.13.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `p256` | 0.14.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `p384` | 0.13.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `p384` | 0.14.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `p521` | 0.13.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `p521` | 0.14.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pageant` | 0.2.5 | Apache-2.0 |  | ✓ |
| `par-core` | 2.0.0 | Apache-2.0 | ✓ | ✓ |
| `parking` | 2.2.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `parking_lot` | 0.12.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `parking_lot` | 0.13.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `parking_lot_core` | 0.9.12 | MIT OR Apache-2.0 | ✓ | ✓ |
| `parking_lot_core` | 0.10.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `password-hash` | 0.5.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `password-hash` | 0.6.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `paste` | 1.0.15 | MIT OR Apache-2.0 | ✓ | ✓ |
| `pastey` | 0.2.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `pathdiff` | 0.2.3 | MIT/Apache-2.0 | ✓ | ✓ |
| `pbkdf2` | 0.13.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `pem` | 4.0.0 | MIT | ✓ | ✓ |
| `pem-rfc7468` | 0.7.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pem-rfc7468` | 1.0.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `percent-encoding` | 2.3.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `pgp` | 0.21.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `phc` | 0.6.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `phf` | 0.11.3 | MIT | ✓ | ✓ |
| `phf_generator` | 0.11.3 | MIT | ✓ | ✓ |
| `phf_macros` | 0.11.3 | MIT | ✓ | ✓ |
| `phf_shared` | 0.11.3 | MIT | ✓ | ✓ |
| `picky` | 7.0.0-rc.31 | MIT OR Apache-2.0 | ✓ |  |
| `picky-asn1` | 0.10.1 | MIT OR Apache-2.0 | ✓ |  |
| `picky-asn1-der` | 0.5.7 | MIT OR Apache-2.0 | ✓ |  |
| `picky-asn1-x509` | 0.16.0 | MIT OR Apache-2.0 | ✓ |  |
| `picky-krb` | 0.13.3 | MIT OR Apache-2.0 | ✓ |  |
| `pin-project` | 1.1.13 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pin-project-internal` | 1.1.13 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pin-project-lite` | 0.2.19 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pkcs1` | 0.7.5 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pkcs1` | 0.8.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pkcs5` | 0.8.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pkcs8` | 0.10.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pkcs8` | 0.11.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `pkg-config` | 0.3.34 | MIT OR Apache-2.0 | ✓ | ✓ |
| `poly1305` | 0.9.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `polyval` | 0.6.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `polyval` | 0.7.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `postgresql_archive` | 0.22.0 | (Apache-2.0 OR MIT) AND PostgreSQL | ✓ | ✓ |
| `postgresql_commands` | 0.22.0 | (Apache-2.0 OR MIT) AND PostgreSQL | ✓ | ✓ |
| `postgresql_embedded` | 0.22.0 | (Apache-2.0 OR MIT) AND PostgreSQL | ✓ | ✓ |
| `potential_utf` | 0.1.6 | Unicode-3.0 | ✓ | ✓ |
| `powerfmt` | 0.2.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ppv-lite86` | 0.2.21 | MIT OR Apache-2.0 | ✓ | ✓ |
| `pretty-hex` | 0.4.2 | MIT | ✓ | ✓ |
| `prettyplease` | 0.2.37 | MIT OR Apache-2.0 | ✓ | ✓ |
| `primefield` | 0.14.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `primeorder` | 0.13.6 | Apache-2.0 OR MIT | ✓ | ✓ |
| `primeorder` | 0.14.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `proc-macro2` | 1.0.107 | MIT OR Apache-2.0 | ✓ | ✓ |
| `prodash` | 31.0.1 | MIT | ✓ | ✓ |
| `prost` | 0.14.6 | Apache-2.0 | ✓ | ✓ |
| `prost-derive` | 0.14.6 | Apache-2.0 | ✓ | ✓ |
| `psm` | 0.1.32 | MIT OR Apache-2.0 | ✓ | ✓ |
| `qrcode` | 0.14.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `quick-xml` | 0.42.0 | MIT | ✓ | ✓ |
| `quote` | 1.0.47 | MIT OR Apache-2.0 | ✓ | ✓ |
| `quoted_printable` | 0.5.2 | 0BSD | ✓ | ✓ |
| `radium` | 0.7.0 | MIT | ✓ | ✓ |
| `rand` | 0.8.8 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rand` | 0.9.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rand` | 0.10.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rand_chacha` | 0.3.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rand_chacha` | 0.9.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rand_core` | 0.6.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rand_core` | 0.9.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rand_core` | 0.10.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rcgen` | 0.14.10 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ref-cast` | 1.0.27 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ref-cast-impl` | 1.0.27 | MIT OR Apache-2.0 | ✓ | ✓ |
| `referencing` | 0.64.1 | MIT | ✓ | ✓ |
| `regex` | 1.13.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `regex-automata` | 0.4.19 | MIT OR Apache-2.0 | ✓ | ✓ |
| `regex-lite` | 0.1.9 | MIT OR Apache-2.0 | ✓ | ✓ |
| `regex-syntax` | 0.8.12 | MIT OR Apache-2.0 | ✓ | ✓ |
| `replace_with` | 0.1.8 | MIT OR Apache-2.0 | ✓ | ✓ |
| `reqwest` | 0.13.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `reqwest-middleware` | 0.5.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `reqwest-retry` | 0.9.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `reqwest-tracing` | 0.7.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `resb` | 0.1.2 | Unicode-3.0 | ✓ | ✓ |
| `retry-policies` | 0.5.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rfc6979` | 0.4.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `rfc6979` | 0.6.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ripemd` | 0.1.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rpassword` | 7.5.5 | Apache-2.0 | ✓ | ✓ |
| `rsa` | 0.9.10 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rsa` | 0.10.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rtoolbox` | 0.0.6 | Apache-2.0 | ✓ | ✓ |
| `russh` | 0.66.1 | Apache-2.0 | ✓ | ✓ |
| `russh-cryptovec` | 0.66.0 | Apache-2.0 | ✓ | ✓ |
| `russh-sftp` | 4.0.0 | Apache-2.0 | ✓ | ✓ |
| `russh-util` | 0.66.0 | Apache-2.0 | ✓ | ✓ |
| `rustc_version` | 0.4.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rustc-hash` | 2.1.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `rusticata-macros` | 4.1.0 | MIT/Apache-2.0 | ✓ | ✓ |
| `rustix` | 0.38.44 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | ✓ | ✓ |
| `rustix` | 1.1.5 | Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT | ✓ | ✓ |
| `rustls` | 0.23.48 | Apache-2.0 OR ISC OR MIT | ✓ | ✓ |
| `rustls-native-certs` | 0.8.5 | Apache-2.0 OR ISC OR MIT | ✓ | ✓ |
| `rustls-pki-types` | 1.15.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rustls-platform-verifier` | 0.7.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `rustls-webpki` | 0.103.17 | ISC | ✓ | ✓ |
| `rustversion` | 1.0.23 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ryu` | 1.0.23 | Apache-2.0 OR BSL-1.0 | ✓ | ✓ |
| `ryu-js` | 1.0.3 | Apache-2.0 OR BSL-1.0 | ✓ | ✓ |
| `salsa20` | 0.11.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `same-file` | 1.0.6 | Unlicense/MIT | ✓ | ✓ |
| `saphyr-parser` | 0.4.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `schannel` | 0.1.29 | MIT |  | ✓ |
| `scoped-tls` | 1.0.1 | MIT/Apache-2.0 | ✓ | ✓ |
| `scopeguard` | 1.2.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `scrypt` | 0.12.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sec1` | 0.7.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `sec1` | 0.8.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `secrecy` | 0.10.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `semver` | 1.0.28 | MIT OR Apache-2.0 | ✓ | ✓ |
| `seq-macro` | 0.3.6 | MIT OR Apache-2.0 | ✓ | ✓ |
| `serde` | 1.0.230 | MIT OR Apache-2.0 | ✓ | ✓ |
| `serde_bytes` | 0.11.19 | MIT OR Apache-2.0 | ✓ | ✓ |
| `serde_core` | 1.0.230 | MIT OR Apache-2.0 | ✓ | ✓ |
| `serde_derive` | 1.0.230 | MIT OR Apache-2.0 | ✓ | ✓ |
| `serde_json` | 1.0.157 | MIT OR Apache-2.0 | ✓ | ✓ |
| `serde_path_to_error` | 0.1.20 | MIT OR Apache-2.0 | ✓ | ✓ |
| `serde_spanned` | 1.1.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `serde_urlencoded` | 0.7.1 | MIT/Apache-2.0 | ✓ | ✓ |
| `serde_v8` | 0.322.0 | MIT | ✓ | ✓ |
| `serde_yaml_ng` | 0.10.0 | MIT | ✓ | ✓ |
| `serdect` | 0.2.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `serdect` | 0.3.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `sha1` | 0.10.7 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sha1` | 0.11.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sha1-checked` | 0.10.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sha1dc` | 0.1.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sha2` | 0.10.9 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sha2` | 0.11.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sha3` | 0.10.9 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sha3` | 0.11.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sha3` | 0.12.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `shake` | 0.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sharded-slab` | 0.1.7 | MIT | ✓ | ✓ |
| `shlex` | 1.3.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `shlex` | 2.0.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `signal-hook-registry` | 1.4.8 | MIT OR Apache-2.0 | ✓ | ✓ |
| `signature` | 2.2.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `signature` | 3.0.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `simd-adler32` | 0.3.10 | MIT | ✓ | ✓ |
| `simdutf8` | 0.1.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `siphasher` | 0.3.11 | MIT/Apache-2.0 | ✓ | ✓ |
| `siphasher` | 1.0.4 | MIT OR Apache-2.0 | ✓ | ✓ |
| `slab` | 0.4.12 | MIT | ✓ | ✓ |
| `smallvec` | 1.16.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `smartstring` | 1.0.1 | MPL-2.0+ | ✓ | ✓ |
| `snafu` | 0.9.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `snafu-derive` | 0.9.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `socket2` | 0.6.5 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sourcemap` | 9.3.2 | BSD-3-Clause | ✓ | ✓ |
| `spin` | 0.9.9 | MIT | ✓ | ✓ |
| `spki` | 0.7.3 | Apache-2.0 OR MIT | ✓ | ✓ |
| `spki` | 0.8.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `sponge-cursor` | 0.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sqlx` | 0.9.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sqlx-core` | 0.9.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sqlx-macros` | 0.9.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sqlx-macros-core` | 0.9.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `sqlx-postgres` | 0.9.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `ssh-cipher` | 0.4.0-rc.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ssh-encoding` | 0.4.0-rc.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `ssh-key` | 0.7.0-rc.13 | Apache-2.0 OR MIT | ✓ | ✓ |
| `sspi` | 0.24.0 | MIT OR Apache-2.0 | ✓ |  |
| `stable_deref_trait` | 1.2.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `stacker` | 0.1.25 | MIT OR Apache-2.0 | ✓ | ✓ |
| `static_assertions` | 1.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `strck` | 1.0.0 | MIT | ✓ | ✓ |
| `string_enum` | 1.0.2 | Apache-2.0 | ✓ | ✓ |
| `stringcase` | 0.4.0 | MIT | ✓ | ✓ |
| `stringprep` | 0.1.5 | MIT/Apache-2.0 | ✓ | ✓ |
| `strsim` | 0.11.1 | MIT | ✓ | ✓ |
| `strum` | 0.27.2 | MIT | ✓ | ✓ |
| `strum` | 0.28.0 | MIT | ✓ | ✓ |
| `strum_macros` | 0.27.2 | MIT | ✓ | ✓ |
| `strum_macros` | 0.28.0 | MIT | ✓ | ✓ |
| `subtle` | 2.6.1 | BSD-3-Clause | ✓ | ✓ |
| `swc_allocator` | 4.0.1 | Apache-2.0 | ✓ | ✓ |
| `swc_atoms` | 9.0.0 | Apache-2.0 | ✓ | ✓ |
| `swc_common` | 17.0.1 | Apache-2.0 | ✓ | ✓ |
| `swc_config` | 3.1.2 | Apache-2.0 | ✓ | ✓ |
| `swc_config_macro` | 1.0.1 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_ast` | 18.0.0 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_codegen` | 20.0.2 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_codegen_macros` | 2.0.2 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_lexer` | 26.0.0 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_loader` | 17.0.0 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_parser` | 27.0.7 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_transforms_base` | 30.0.1 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_transforms_classes` | 30.0.0 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_transforms_macros` | 1.0.1 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_transforms_proposal` | 30.0.0 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_transforms_react` | 33.0.0 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_transforms_typescript` | 33.0.0 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_utils` | 24.0.0 | Apache-2.0 | ✓ | ✓ |
| `swc_ecma_visit` | 18.0.1 | Apache-2.0 | ✓ | ✓ |
| `swc_eq_ignore_macros` | 1.0.1 | Apache-2.0 | ✓ | ✓ |
| `swc_macros_common` | 1.0.1 | Apache-2.0 | ✓ | ✓ |
| `swc_sourcemap` | 9.3.4 | BSD-3-Clause | ✓ | ✓ |
| `swc_visit` | 2.0.1 | Apache-2.0 | ✓ | ✓ |
| `symlink` | 0.1.0 | MIT/Apache-2.0 |  | ✓ |
| `syn` | 2.0.119 | MIT OR Apache-2.0 | ✓ | ✓ |
| `syn` | 3.0.10 | MIT OR Apache-2.0 | ✓ | ✓ |
| `syn-match` | 0.3.1 | MIT | ✓ | ✓ |
| `sync_wrapper` | 1.0.2 | Apache-2.0 | ✓ | ✓ |
| `synstructure` | 0.13.2 | MIT | ✓ | ✓ |
| `synstructure` | 0.14.0 | MIT | ✓ | ✓ |
| `sys_traits` | 0.1.29 | MIT | ✓ | ✓ |
| `sys_traits_macros` | 0.1.0 | MIT | ✓ | ✓ |
| `tap` | 1.0.1 | MIT | ✓ | ✓ |
| `tar` | 0.4.46 | MIT OR Apache-2.0 | ✓ | ✓ |
| `target-tuple` | 1.0.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `tempfile` | 3.27.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `temporal_capi` | 0.2.6 | MIT OR Apache-2.0 | ✓ | ✓ |
| `temporal_rs` | 0.2.6 | MIT OR Apache-2.0 | ✓ | ✓ |
| `termcolor` | 1.4.1 | Unlicense OR MIT | ✓ | ✓ |
| `text_lines` | 0.6.0 | MIT | ✓ | ✓ |
| `thiserror` | 2.0.21 | MIT OR Apache-2.0 | ✓ | ✓ |
| `thiserror-impl` | 2.0.21 | MIT OR Apache-2.0 | ✓ | ✓ |
| `thread_local` | 1.1.10 | MIT OR Apache-2.0 | ✓ | ✓ |
| `tiberius` (from https://github.com/thorst/tiberius?rev=23e83c3bec72b01d11347bddd9a954b1e7f3b781) | 0.13.0 | MIT/Apache-2.0 | ✓ | ✓ |
| `time` | 0.3.55 | MIT OR Apache-2.0 | ✓ | ✓ |
| `time-core` | 0.1.9 | MIT OR Apache-2.0 | ✓ | ✓ |
| `time-macros` | 0.2.32 | MIT OR Apache-2.0 | ✓ | ✓ |
| `timezone_provider` | 0.2.6 | MIT OR Apache-2.0 | ✓ | ✓ |
| `tinystr` | 0.8.4 | Unicode-3.0 | ✓ | ✓ |
| `tinyvec` | 1.13.3 | Zlib OR Apache-2.0 OR MIT | ✓ | ✓ |
| `tokio` | 1.54.1 | MIT | ✓ | ✓ |
| `tokio-macros` | 2.7.2 | MIT | ✓ | ✓ |
| `tokio-rustls` | 0.26.6 | MIT OR Apache-2.0 | ✓ | ✓ |
| `tokio-stream` | 0.1.19 | MIT | ✓ | ✓ |
| `tokio-tungstenite` | 0.29.0 | MIT | ✓ | ✓ |
| `tokio-util` | 0.7.20 | MIT | ✓ | ✓ |
| `toml` | 1.1.8+spec-1.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `toml_datetime` | 1.1.2+spec-1.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `toml_parser` | 1.1.5+spec-1.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `toml_writer` | 1.1.3+spec-1.1.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `tower` | 0.5.3 | MIT | ✓ | ✓ |
| `tower-http` | 0.6.11 | MIT | ✓ | ✓ |
| `tower-layer` | 0.3.3 | MIT | ✓ | ✓ |
| `tower-service` | 0.3.3 | MIT | ✓ | ✓ |
| `tracing` | 0.1.44 | MIT | ✓ | ✓ |
| `tracing-appender` | 0.2.5 | MIT |  | ✓ |
| `tracing-attributes` | 0.1.31 | MIT | ✓ | ✓ |
| `tracing-core` | 0.1.36 | MIT | ✓ | ✓ |
| `tracing-log` | 0.2.0 | MIT | ✓ | ✓ |
| `tracing-subscriber` | 0.3.23 | MIT | ✓ | ✓ |
| `triomphe` | 0.1.16 | MIT OR Apache-2.0 | ✓ | ✓ |
| `try-lock` | 0.2.5 | MIT | ✓ | ✓ |
| `tungstenite` | 0.29.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `twofish` | 0.7.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `typed-path` | 0.13.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `typenum` | 1.20.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `uluru` | 3.1.0 | MPL-2.0 | ✓ | ✓ |
| `unicode-bidi` | 0.3.18 | MIT OR Apache-2.0 | ✓ | ✓ |
| `unicode-bom` | 2.0.3 | Apache-2.0 | ✓ | ✓ |
| `unicode-general-category` | 1.1.0 | Apache-2.0 | ✓ | ✓ |
| `unicode-id-start` | 1.5.0 | (MIT OR Apache-2.0) AND Unicode-3.0 | ✓ | ✓ |
| `unicode-ident` | 1.0.26 | (MIT OR Apache-2.0) AND Unicode-3.0 | ✓ | ✓ |
| `unicode-normalization` | 0.1.25 | MIT OR Apache-2.0 | ✓ | ✓ |
| `unicode-properties` | 0.1.4 | MIT/Apache-2.0 | ✓ | ✓ |
| `unicode-segmentation` | 1.13.3 | MIT OR Apache-2.0 | ✓ | ✓ |
| `unicode-width` | 0.2.2 | MIT OR Apache-2.0 | ✓ | ✓ |
| `unicode-xid` | 0.2.6 | MIT OR Apache-2.0 | ✓ | ✓ |
| `universal-hash` | 0.5.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `universal-hash` | 0.6.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `unsafe-libyaml` | 0.2.11 | MIT | ✓ | ✓ |
| `untrusted` | 0.7.1 | ISC | ✓ | ✓ |
| `untrusted` | 0.9.0 | ISC | ✓ | ✓ |
| `url` | 2.5.9 | MIT OR Apache-2.0 | ✓ | ✓ |
| `utf8_iter` | 1.0.4 | Apache-2.0 OR MIT | ✓ | ✓ |
| `utf8parse` | 0.2.2 | Apache-2.0 OR MIT | ✓ | ✓ |
| `utoipa` | 6.0.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `utoipa-axum` | 0.3.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `utoipa-gen` | 6.0.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `uuid` | 1.27.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `uuid-simd` | 0.8.0 | MIT | ✓ | ✓ |
| `v8` | 150.4.0 | MIT | ✓ | ✓ |
| `version_check` | 0.9.5 | MIT/Apache-2.0 | ✓ | ✓ |
| `vsimd` | 0.8.0 | MIT | ✓ | ✓ |
| `walkdir` | 2.5.0 | Unlicense/MIT | ✓ | ✓ |
| `want` | 0.3.2 | MIT | ✓ | ✓ |
| `wasm_dep_analyzer` | 0.4.0 | MIT | ✓ | ✓ |
| `webpki-roots` | 1.0.12 | CDLA-Permissive-2.0 | ✓ | ✓ |
| `which` | 6.0.3 | MIT | ✓ | ✓ |
| `whoami` | 2.1.3 | Apache-2.0 OR BSL-1.0 OR MIT | ✓ | ✓ |
| `widestring` | 1.2.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `winapi-util` | 0.1.11 | Unlicense OR MIT |  | ✓ |
| `windows` | 0.62.2 | MIT OR Apache-2.0 |  | ✓ |
| `windows_x86_64_msvc` | 0.52.6 | MIT OR Apache-2.0 |  | ✓ |
| `windows-collections` | 0.3.2 | MIT OR Apache-2.0 |  | ✓ |
| `windows-core` | 0.62.2 | MIT OR Apache-2.0 |  | ✓ |
| `windows-future` | 0.3.2 | MIT OR Apache-2.0 |  | ✓ |
| `windows-implement` | 0.60.2 | MIT OR Apache-2.0 |  | ✓ |
| `windows-interface` | 0.59.3 | MIT OR Apache-2.0 |  | ✓ |
| `windows-link` | 0.2.1 | MIT OR Apache-2.0 |  | ✓ |
| `windows-numerics` | 0.3.1 | MIT OR Apache-2.0 |  | ✓ |
| `windows-result` | 0.4.1 | MIT OR Apache-2.0 |  | ✓ |
| `windows-service` | 0.8.1 | MIT OR Apache-2.0 |  | ✓ |
| `windows-strings` | 0.5.1 | MIT OR Apache-2.0 |  | ✓ |
| `windows-sys` | 0.59.0 | MIT OR Apache-2.0 |  | ✓ |
| `windows-sys` | 0.61.2 | MIT OR Apache-2.0 |  | ✓ |
| `windows-targets` | 0.52.6 | MIT OR Apache-2.0 |  | ✓ |
| `windows-threading` | 0.2.1 | MIT OR Apache-2.0 |  | ✓ |
| `winnow` | 1.0.4 | MIT | ✓ | ✓ |
| `winreg` | 0.56.0 | MIT |  | ✓ |
| `wnaf` | 0.14.1 | Apache-2.0 OR MIT | ✓ | ✓ |
| `writeable` | 0.6.4 | Unicode-3.0 | ✓ | ✓ |
| `wyz` | 0.5.1 | MIT | ✓ | ✓ |
| `x25519-dalek` | 2.0.1 | BSD-3-Clause | ✓ | ✓ |
| `x25519-dalek` | 3.0.0 | BSD-3-Clause | ✓ |  |
| `x509-parser` | 0.18.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `xattr` | 1.6.1 | MIT OR Apache-2.0 | ✓ | ✓ |
| `yasna` | 0.6.0 | MIT OR Apache-2.0 | ✓ | ✓ |
| `yoke` | 0.8.3 | Unicode-3.0 | ✓ | ✓ |
| `yoke-derive` | 0.8.4 | Unicode-3.0 | ✓ | ✓ |
| `zerocopy` | 0.8.60 | BSD-2-Clause OR Apache-2.0 OR MIT | ✓ | ✓ |
| `zerofrom` | 0.1.8 | Unicode-3.0 | ✓ | ✓ |
| `zerofrom-derive` | 0.1.8 | Unicode-3.0 | ✓ | ✓ |
| `zeroize` | 1.9.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `zeroize_derive` | 1.5.0 | Apache-2.0 OR MIT | ✓ | ✓ |
| `zerotrie` | 0.2.5 | Unicode-3.0 | ✓ | ✓ |
| `zerovec` | 0.11.8 | Unicode-3.0 | ✓ | ✓ |
| `zerovec-derive` | 0.11.6 | Unicode-3.0 | ✓ | ✓ |
| `zip` | 9.9.0 | MIT | ✓ | ✓ |
| `zlib-rs` | 0.6.8 | Zlib | ✓ | ✓ |
| `zmij` | 1.0.23 | MIT | ✓ | ✓ |
| `zoneinfo64` | 0.3.0 | Unicode-3.0 | ✓ | ✓ |
| `zopfli` | 0.8.4 | Apache-2.0 | ✓ | ✓ |
| `zstd` | 0.13.6 | BSD-3-Clause | ✓ | ✓ |
| `zstd-safe` | 7.4.2 | BSD-3-Clause | ✓ | ✓ |
| `zstd-sys` | 2.2.1+zstd.1.6.0 | BSD-3-Clause AND BSD-2-Clause | ✓ | ✓ |

## Every npm package in the web UI

The packages its production build bundles (the build tools and test tools aren't shipped).

| Package | Version | License |
|---|---|---|
| `@floating-ui/core` | 1.8.0 | MIT |
| `@floating-ui/dom` | 1.8.0 | MIT |
| `@floating-ui/react-dom` | 2.1.9 | MIT |
| `@floating-ui/utils` | 0.2.12 | MIT |
| `@radix-ui/number` | 1.1.3 | MIT |
| `@radix-ui/primitive` | 1.2.0 | MIT |
| `@radix-ui/react-accessible-icon` | 1.2.0 | MIT |
| `@radix-ui/react-accordion` | 1.3.1 | MIT |
| `@radix-ui/react-alert-dialog` | 1.2.1 | MIT |
| `@radix-ui/react-arrow` | 1.1.17 | MIT |
| `@radix-ui/react-aspect-ratio` | 1.2.0 | MIT |
| `@radix-ui/react-avatar` | 1.3.1 | MIT |
| `@radix-ui/react-checkbox` | 1.4.1 | MIT |
| `@radix-ui/react-collapsible` | 1.2.1 | MIT |
| `@radix-ui/react-collection` | 1.2.0 | MIT |
| `@radix-ui/react-compose-refs` | 1.1.5 | MIT |
| `@radix-ui/react-context` | 1.3.0 | MIT |
| `@radix-ui/react-context-menu` | 2.4.1 | MIT |
| `@radix-ui/react-dialog` | 1.3.1 | MIT |
| `@radix-ui/react-direction` | 1.2.0 | MIT |
| `@radix-ui/react-dismissable-layer` | 1.2.1 | MIT |
| `@radix-ui/react-dropdown-menu` | 2.2.1 | MIT |
| `@radix-ui/react-focus-guards` | 1.2.0 | MIT |
| `@radix-ui/react-focus-scope` | 1.3.1 | MIT |
| `@radix-ui/react-form` | 0.3.0 | MIT |
| `@radix-ui/react-hover-card` | 1.2.1 | MIT |
| `@radix-ui/react-id` | 1.1.4 | MIT |
| `@radix-ui/react-label` | 2.1.17 | MIT |
| `@radix-ui/react-menu` | 2.2.1 | MIT |
| `@radix-ui/react-menubar` | 1.2.1 | MIT |
| `@radix-ui/react-navigation-menu` | 1.4.1 | MIT |
| `@radix-ui/react-one-time-password-field` | 0.2.1 | MIT |
| `@radix-ui/react-password-toggle-field` | 0.2.1 | MIT |
| `@radix-ui/react-popover` | 1.3.1 | MIT |
| `@radix-ui/react-popper` | 1.4.0 | MIT |
| `@radix-ui/react-portal` | 1.2.0 | MIT |
| `@radix-ui/react-presence` | 1.1.11 | MIT |
| `@radix-ui/react-primitive` | 2.2.0 | MIT |
| `@radix-ui/react-progress` | 1.2.1 | MIT |
| `@radix-ui/react-radio-group` | 1.5.1 | MIT |
| `@radix-ui/react-roving-focus` | 1.2.1 | MIT |
| `@radix-ui/react-scroll-area` | 1.4.0 | MIT |
| `@radix-ui/react-select` | 2.4.1 | MIT |
| `@radix-ui/react-separator` | 1.2.0 | MIT |
| `@radix-ui/react-slider` | 1.6.1 | MIT |
| `@radix-ui/react-slot` | 1.5.0 | MIT |
| `@radix-ui/react-switch` | 1.4.1 | MIT |
| `@radix-ui/react-tabs` | 1.2.1 | MIT |
| `@radix-ui/react-toast` | 1.3.1 | MIT |
| `@radix-ui/react-toggle` | 1.2.1 | MIT |
| `@radix-ui/react-toggle-group` | 1.2.1 | MIT |
| `@radix-ui/react-toolbar` | 1.2.1 | MIT |
| `@radix-ui/react-tooltip` | 1.4.1 | MIT |
| `@radix-ui/react-use-callback-ref` | 1.1.5 | MIT |
| `@radix-ui/react-use-controllable-state` | 1.3.0 | MIT |
| `@radix-ui/react-use-effect-event` | 0.0.5 | MIT |
| `@radix-ui/react-use-escape-keydown` | 1.1.6 | MIT |
| `@radix-ui/react-use-is-hydrated` | 0.1.3 | MIT |
| `@radix-ui/react-use-layout-effect` | 1.1.4 | MIT |
| `@radix-ui/react-use-previous` | 1.1.4 | MIT |
| `@radix-ui/react-use-rect` | 1.1.4 | MIT |
| `@radix-ui/react-use-size` | 1.1.5 | MIT |
| `@radix-ui/react-visually-hidden` | 1.2.13 | MIT |
| `@radix-ui/rect` | 1.1.3 | MIT |
| `@tanstack/history` | 1.162.5 | MIT |
| `@tanstack/query-core` | 5.108.4 | MIT |
| `@tanstack/react-query` | 5.108.4 | MIT |
| `@tanstack/react-router` | 1.170.46 | MIT |
| `@tanstack/react-store` | 0.11.2 | MIT |
| `@tanstack/react-table` | 9.3.1 | MIT |
| `@tanstack/react-virtual` | 3.14.32 | MIT |
| `@tanstack/router-core` | 1.171.39 | MIT |
| `@tanstack/store` | 0.11.2 | MIT |
| `@tanstack/table-core` | 9.3.1 | MIT |
| `@tanstack/virtual-core` | 3.19.17 | MIT |
| `@types/react` | 19.3.3 | MIT |
| `@types/react-dom` | 19.3.0 | MIT |
| `aria-hidden` | 1.2.6 | MIT |
| `class-variance-authority` | 0.7.1 | Apache-2.0 |
| `clsx` | 2.1.1 | MIT |
| `cookie-es` | 3.1.1 | MIT |
| `csstype` | 3.2.3 | MIT |
| `detect-node-es` | 1.1.0 | MIT |
| `get-nonce` | 1.0.1 | MIT |
| `isbot` | 5.2.2 | Unlicense |
| `lucide-react` | 1.87.0 | ISC |
| `openapi-fetch` | 0.17.0 | MIT |
| `openapi-typescript-helpers` | 0.1.0 | MIT |
| `radix-ui` | 1.8.1 | MIT |
| `react` | 19.3.1 | MIT |
| `react-dom` | 19.3.1 | MIT |
| `react-remove-scroll` | 2.7.2 | MIT |
| `react-remove-scroll-bar` | 2.3.8 | MIT |
| `react-style-singleton` | 2.2.3 | MIT |
| `scheduler` | 0.28.0 | MIT |
| `seroval` | 1.8.4 | MIT |
| `seroval-plugins` | 1.8.1 | MIT |
| `tailwind-merge` | 3.7.3 | MIT |
| `tslib` | 2.9.1 | 0BSD |
| `use-callback-ref` | 1.3.3 | MIT |
| `use-sidecar` | 1.1.3 | MIT |
| `use-sync-external-store` | 1.7.0 | MIT |

---

Made by `scripts/dev/dependencies.sh` from these files (a test fails when either changes and this page
isn't made again):

<!-- made from: Cargo.lock e63397c772dc24324c0f33d57a9c75a91db756142491dd6952961e595c83b248 ui/package-lock.json 84f2fa115ce842a48e2d22d8e96c16d7d7b6607ed6b243e8da6f9fd9d33dd483 -->
- `Cargo.lock`, SHA-256 `e63397c772dc24324c0f33d57a9c75a91db756142491dd6952961e595c83b248`
- `ui/package-lock.json`, SHA-256 `84f2fa115ce842a48e2d22d8e96c16d7d7b6607ed6b243e8da6f9fd9d33dd483`
