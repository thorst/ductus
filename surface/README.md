# The public surface

Every name a project, a script, a dashboard or another program can depend on, frozen at 1.0. One
name per line, with what it is:

| File | What it lists | A line |
|---|---|---|
| `config.txt` | Every setting of every configuration file, its type, and each value of a choice | `interfaces/**/interface.yaml destinations.<name>.mllp.timeout: duration` |
| `api.txt` | Every REST API operation (method, path, id), its parameters, bodies and answers, and every field of every shape | `GET /interfaces list_interfaces` (paths under `/api/v1`) |
| `cli.txt` | Every command, option, short form, environment variable and choice | `ductus deploy -m = --reason` |
| `codes.txt` | Prometheus metrics with their type and labels, audit actions, `validate` and `doctor` codes, Event Log IDs | `metric ductus_messages_received_total: counter` |
| `sdk.txt` | The SDK's declarations as the editor sees them (`ductus types`), under the declaration that holds each | `@ductus/sdk > PID > get 3(): CX;` |

**Why:** from 1.0, a minor release only adds ([docs/upgrade.md](../docs/upgrade.md), "Versions
and what's supported"): a project that runs on 1.2 runs on 1.9. A rename that slips into a minor
breaks someone's files, and reviews miss renames. These lists make it a failing test.

**How:** the test `the_public_surface_only_grows` (`crates/ductus-cli/src/surface.rs`, part of
`cargo test` and `scripts/dev/check.sh`) builds the lists from the same sources as the reference
pages and compares:

- a line here that the build no longer has (a name removed, renamed or given another type) fails
  the test, naming it. Put it back, or add the new name beside the old one and deprecate the old;
- a new line is written into the file and passes. Commit it with the change that added it: the
  diff of `surface/` is the release's additions.

Only for a major (2.0), `DUCTUS_SURFACE_BREAK=1 cargo test -p ductus --bin ductus
the_public_surface_only_grows` rewrites the lists as they are.

Never edit these files by hand.
