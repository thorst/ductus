# `ductus run`

Run every interface in a project.

```text
ductus run [OPTIONS]
```

**Options**

| | What it does | Default | Environment |
|---|---|---|---|
| `--root <ROOT>` | Project folder containing `interfaces/` (folder mode; default: the current folder). |  | `DUCTUS_PROJECT` |
| `--releases <FOLDER>` | Release mode: run the release deployed to this environment (`ductus deploy`), unpacked from the database into this folder, instead of a project folder. Not with `--root` (DUCTUS_PROJECT). Example: `/var/lib/ductus/releases`. |  | `DUCTUS_RELEASES` |
| `--release-project <NAME>` | Release mode: the project this engine runs, when several are deployed to its environment on one database (default: the only one). |  | `DUCTUS_RELEASE_PROJECT` |
| `--deploy-reuse-check <DURATION>` | Release mode: how long a deploy may reuse a passing check of the same release here instead of running the gate again (only when nothing was deployed since, by the same Ductus version); `0` runs the gate at every deploy. | `1h` | `DUCTUS_DEPLOY_REUSE_CHECK` |
| `--deploy-requires <ENVIRONMENTS>` | Release mode: environments a release must have been deployed to before this one takes it (`test`, or `test,uat`), read from the record the release carries (`ductus deploy --from` brings it) and this database's deployments. `--force` doesn't skip it; a rollback (a release that ran here before) does. The record is unsigned: see the releases guide. |  | `DUCTUS_DEPLOY_REQUIRES` |
| `--deploy-branches <BRANCHES>` | Release mode: the branches a release may be made on to be deployed here (`main`, or `main,release/*`: a trailing `*` matches the start). A release made on another branch, on none (a detached HEAD without `ductus release --branch`) or without git is refused. `--force` doesn't skip it; a rollback does. The branch is a label the release carries, unsigned: the releases guide says what to rely on. |  | `DUCTUS_DEPLOY_BRANCHES` |
| `--promote-from <URL>` | Release mode: another engine to pull releases from, as `ductus deploy --to` takes it (`https://ductus-test:8443`): prod's engine names test's, and the Releases page lists test's releases to bring here with where they went. HTTPS is verified against the system's trusted CAs. Needs DUCTUS_PROMOTE_FROM_TOKEN. |  | `DUCTUS_PROMOTE_FROM` |
| `--promote-from-token <TOKEN>` | A token on the engine named by DUCTUS_PROMOTE_FROM, with the `download` permission (it can fetch release files there and nothing else). Keep it in the env file, readable by the service only, as the database's password. |  | `DUCTUS_PROMOTE_FROM_TOKEN` |
| `--database-url <DATABASE_URL>` | The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`. |  | `DUCTUS_DATABASE_URL` |
| `--threads <THREADS>` | Threads in the shared worker pool (default: one per CPU core). |  | `DUCTUS_THREADS` |
| `--database-connections <DATABASE_CONNECTIONS>` | Maximum PostgreSQL connections. | `32` | `DUCTUS_DATABASE_CONNECTIONS` |
| `--env <ENV>` | Environment: variables from environments/<env>.yaml, secrets from secrets/<env>.json. | `dev` | `DUCTUS_ENV` |
| `--api-listen <API_LISTEN>` | Where the REST API listens (`host:port`, or `off`), instead of `api.listen` in ductus.yaml (default 127.0.0.1:7700). |  | `DUCTUS_API_LISTEN` |
| `--stop-timeout <DURATION>` | On Ctrl-C or SIGTERM, how long to finish the messages in hand before exiting anyway (they stay pending for the next start). Service managers should wait longer. | `30s` | `DUCTUS_STOP_TIMEOUT` |
| `--service` | Run as the Windows service's engine: ductus-service.exe, which the installer sets up, starts it this way. Never by hand. |  |  |
| `--standby` | Automatic failover (the official build): while another engine runs this environment, wait (no API, no listener, no database work), and take its interfaces over when it ends. Run every server of the pair with it, with the same project and database: the first to start runs, the others wait. Under systemd and the Windows service a waiting standby counts as started (status "standing by"), and an upgrade or a reload replaces it with a standby on the version installed now. |  | `DUCTUS_STANDBY` |
| `--cluster <NAME>` | Clustering (the official build): run as a member of the cluster NAME. Every member started with the same name, project and database listens and stores what it receives, and the interfaces' lanes are shared between the members, each read by one of them; when a member ends, the others read its lanes within seconds. Members may be added or stopped at any time. Example: `--cluster east`. Default: none (one engine runs each interface). |  | `DUCTUS_CLUSTER` |
| `--pool <POOLS>` | Node pools (the official build's clustering, with `--cluster`): this member runs only the interfaces whose `pool:` is one of these, so a busy or critical feed can have machines of its own. `default` is the pool of interfaces without `pool:`. Repeat it, or list them with commas, for a member of several. Example: `--pool epic` (only `pool: epic` interfaces); `--pool epic,default` (those and every interface without a pool). Default: `default`. |  | `DUCTUS_POOL` |
| `--role <ROLE>` | What this cluster member does (the official build's clustering, with `--cluster`): `intake` listens and stores what its interfaces receive (and runs their file pickup and schedules) but sends nothing; `deliver` reads the lanes the coordinator leases it and sends, but listens for nothing; `both` does both. Separate intake and delivery tiers are members with these roles: intake members behind the senders' address, delivery members wherever the receivers are best reached. Each interface needs at least one live member of each kind in its pool. Default: `both`. | `both` | `DUCTUS_ROLE` |

