mod admin;
mod apis;
mod bench;
mod cert;
mod deploy;
mod dev;
mod doctor;
mod envfile;
mod findings;
mod history;
mod init;
mod moving;
mod new;
mod owners;
mod project;
mod reference;
mod release;
mod reload;
mod replay;
mod report;
mod service;
mod sinks;
mod spread;
mod surface;
mod tools;
mod traffic;
mod trying;
mod upgrade;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::path::PathBuf;
use tracing_subscriber::fmt::writer::BoxMakeWriter;

#[derive(Parser)]
#[command(name = "ductus", version, about = "Code-first healthcare integration engine")]
struct Cli {
    #[command(subcommand)]
    command: Command,
    /// Read settings from this file (`NAME=value` lines, the names of the DUCTUS_* variables);
    /// variables already set win. Read before anything else, in `main`.
    #[arg(long, global = true, env = "DUCTUS_ENV_FILE", value_name = "FILE")]
    #[allow(dead_code)]
    env_file: Option<PathBuf>,
}

/// What `ductus run` takes (and the Windows service, which is `ductus run --service`).
#[derive(clap::Args, Clone)]
struct RunArgs {
    /// Project folder containing `interfaces/` (folder mode; default: the current folder).
    #[arg(long, env = "DUCTUS_PROJECT")]
    root: Option<PathBuf>,
    /// Release mode: run the release deployed to this environment (`ductus deploy`), unpacked
    /// from the database into this folder, instead of a project folder. Not with `--root`
    /// (DUCTUS_PROJECT). Example: `/var/lib/ductus/releases`.
    #[arg(long, env = "DUCTUS_RELEASES", value_name = "FOLDER")]
    releases: Option<PathBuf>,
    /// Release mode: the project this engine runs, when several are deployed to its environment on
    /// one database (default: the only one).
    #[arg(long, env = "DUCTUS_RELEASE_PROJECT", value_name = "NAME", requires = "releases")]
    release_project: Option<String>,
    /// Release mode: how long a deploy may reuse a passing check of the same release here instead
    /// of running the gate again (only when nothing was deployed since, by the same Ductus
    /// version); `0` runs the gate at every deploy.
    #[arg(long, value_name = "DURATION", env = "DUCTUS_DEPLOY_REUSE_CHECK", default_value = "1h", value_parser = parse_duration)]
    deploy_reuse_check: std::time::Duration,
    /// Release mode: environments a release must have been deployed to before this one takes it
    /// (`test`, or `test,uat`), read from the record the release carries (`ductus deploy --from`
    /// brings it) and this database's deployments. `--force` doesn't skip it; a rollback (a
    /// release that ran here before) does. The record is unsigned: see the releases guide.
    #[arg(long, env = "DUCTUS_DEPLOY_REQUIRES", value_name = "ENVIRONMENTS", value_delimiter = ',')]
    deploy_requires: Vec<String>,
    /// Release mode: the branches a release may be made on to be deployed here (`main`, or
    /// `main,release/*`: a trailing `*` matches the start). A release made on another branch, on
    /// none (a detached HEAD without `ductus release --branch`) or without git is refused.
    /// `--force` doesn't skip it; a rollback does. The branch is a label the release carries,
    /// unsigned: the releases guide says what to rely on.
    #[arg(long, env = "DUCTUS_DEPLOY_BRANCHES", value_name = "BRANCHES", value_delimiter = ',')]
    deploy_branches: Vec<String>,
    /// Release mode: another engine to pull releases from, as `ductus deploy --to` takes it
    /// (`https://ductus-test:8443`): prod's engine names test's, and the Releases page lists
    /// test's releases to bring here with where they went. HTTPS is verified against the system's
    /// trusted CAs. Needs DUCTUS_PROMOTE_FROM_TOKEN.
    #[arg(long, env = "DUCTUS_PROMOTE_FROM", value_name = "URL", requires = "releases")]
    promote_from: Option<String>,
    /// A token on the engine named by DUCTUS_PROMOTE_FROM, with the `download` permission (it
    /// can fetch release files there and nothing else). Keep it in the env file, readable by the
    /// service only, as the database's password.
    #[arg(long, env = "DUCTUS_PROMOTE_FROM_TOKEN", value_name = "TOKEN", hide_env_values = true)]
    promote_from_token: Option<String>,
    /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
    #[arg(long, env = "DUCTUS_DATABASE_URL")]
    database_url: Option<String>,
    /// Threads in the shared worker pool (default: one per CPU core).
    #[arg(long, env = "DUCTUS_THREADS")]
    threads: Option<usize>,
    /// Maximum PostgreSQL connections.
    #[arg(long, env = "DUCTUS_DATABASE_CONNECTIONS", default_value_t = 32)]
    database_connections: u32,
    /// Environment: variables from environments/<env>.yaml, secrets from secrets/<env>.json.
    #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
    env: String,
    /// Where the REST API listens (`host:port`, or `off`), instead of `api.listen` in
    /// ductus.yaml (default 127.0.0.1:7700).
    #[arg(long, env = "DUCTUS_API_LISTEN")]
    api_listen: Option<String>,
    /// On Ctrl-C or SIGTERM, how long to finish the messages in hand before exiting anyway
    /// (they stay pending for the next start). Service managers should wait longer.
    #[arg(long, value_name = "DURATION", env = "DUCTUS_STOP_TIMEOUT", default_value = "30s", value_parser = parse_duration)]
    stop_timeout: std::time::Duration,
    /// Run as the Windows service's engine: ductus-service.exe, which the installer sets up, starts
    /// it this way. Never by hand.
    #[arg(long)]
    service: bool,
    /// Take over from the running engine that started this one: its handover (`ductus
    /// handover`) passes the descriptor. Never by hand.
    #[arg(long, env = "DUCTUS_TAKEOVER", hide = true)]
    takeover: Option<i32>,
    /// Automatic failover (the official build): while another engine runs this environment, wait
    /// (no API, no listener, no database work), and take its interfaces over when it ends. Run
    /// every server of the pair with it, with the same project and database: the first to start
    /// runs, the others wait. Under systemd and the Windows service a waiting standby counts as
    /// started (status "standing by"), and an upgrade or a reload replaces it with a standby on
    /// the version installed now.
    #[arg(long, env = "DUCTUS_STANDBY")]
    standby: bool,
    /// Clustering (the official build): run as a member of the cluster NAME. Every member started
    /// with the same name, project and database listens and stores what it receives, and the
    /// interfaces' lanes are shared between the members, each read by one of them; when a member
    /// ends, the others read its lanes within seconds. Members may be added or stopped at any time.
    /// Example: `--cluster east`. Default: none (one engine runs each interface).
    #[arg(long, value_name = "NAME", env = "DUCTUS_CLUSTER", value_parser = parse_cluster_name)]
    cluster: Option<String>,
    /// Node pools (the official build's clustering, with `--cluster`): this member runs only the
    /// interfaces whose `pool:` is one of these, so a busy or critical feed can have machines of
    /// its own. `default` is the pool of interfaces without `pool:`. Repeat it, or list them with
    /// commas, for a member of several. Example: `--pool epic` (only `pool: epic` interfaces);
    /// `--pool epic,default` (those and every interface without a pool). Default: `default`.
    #[arg(long, value_name = "POOLS", env = "DUCTUS_POOL", value_delimiter = ',', value_parser = parse_pool)]
    pool: Vec<String>,
    /// What this cluster member does (the official build's clustering, with `--cluster`): `intake`
    /// listens and stores what its interfaces receive (and runs their file pickup and schedules)
    /// but sends nothing; `deliver` reads the lanes the coordinator leases it and sends, but
    /// listens for nothing; `both` does both. Separate intake and delivery tiers are members with
    /// these roles: intake members behind the senders' address, delivery members wherever the
    /// receivers are best reached. Each interface needs at least one live member of each kind in
    /// its pool. Default: `both`.
    #[arg(long, value_name = "ROLE", env = "DUCTUS_ROLE", default_value = "both")]
    role: ductus_runtime::cluster::Role,
}

/// A pool's name (`--pool`): as an interface's `pool:` names it.
fn parse_pool(name: &str) -> Result<String, String> {
    let name = name.trim();
    match ductus_core::config::is_pool_name(name) {
        true => Ok(name.to_string()),
        false => Err(ductus_core::config::POOL_NAME.into()),
    }
}

/// `--kind` of `ductus assets`.
fn asset_kind(text: &str) -> Result<ductus_core::assets::AssetKind, String> {
    use ductus_core::assets::AssetKind;
    AssetKind::parse(text).ok_or_else(|| format!("one of {}", AssetKind::ALL.map(AssetKind::slug).join(", ")))
}

/// `--in` of `ductus find`.
fn find_group(text: &str) -> Result<ductus_core::find::Group, String> {
    use ductus_core::find::Group;
    Group::parse(text).ok_or_else(|| format!("one of {}", Group::ALL.map(Group::slug).join(", ")))
}

/// A cluster's name: what operators tell its members apart by in logs and on the Overview.
fn parse_cluster_name(name: &str) -> Result<String, String> {
    let ok = !name.is_empty()
        && name.len() <= 63
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    match ok {
        true => Ok(name.to_string()),
        false => Err("a cluster's name is 1 to 63 letters, digits, `-`, `_` or `.` (e.g. `east`)".into()),
    }
}

impl RunArgs {
    /// Where the project is, which database, and the engine's settings.
    fn parts(self) -> Result<(PathBuf, String, ductus_runtime::EngineOptions)> {
        let defaults = ductus_runtime::EngineOptions::default();
        if let (Some(project), Some(_)) = (&self.root, &self.releases) {
            anyhow::bail!(
                "both a project folder ({}, `--root` or DUCTUS_PROJECT) and release mode (`--releases` or DUCTUS_RELEASES) \
                 are set: remove DUCTUS_PROJECT to run releases, or DUCTUS_RELEASES to run the folder",
                project.display()
            );
        }
        if self.cluster.is_none() && (!self.pool.is_empty() || self.role != ductus_runtime::cluster::Role::Both) {
            anyhow::bail!(
                "`--pool` and `--role` are for members of a cluster: add `--cluster NAME` (an engine on its own runs \
                 every interface of its project, and both listens and delivers)"
            );
        }
        let names = |list: Vec<String>| -> Vec<String> {
            list.into_iter().map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect()
        };
        let promote_from = match (self.promote_from.as_deref().map(str::trim), self.promote_from_token) {
            (None | Some(""), _) => None,
            (Some(url), _) if !url.starts_with("http://") && !url.starts_with("https://") => anyhow::bail!(
                "DUCTUS_PROMOTE_FROM must be the other engine's address with its scheme: https://ductus-test:8443 (got `{url}`)"
            ),
            (Some(url), Some(token)) if !token.trim().is_empty() => {
                Some(ductus_runtime::deploy::Upstream { url: url.to_string(), token: token.trim().to_string() })
            }
            (Some(url), _) => anyhow::bail!(
                "DUCTUS_PROMOTE_FROM names {url}, and no token on it is set: make one there with the `download` permission \
                 (`ductus token create prod-pulls --role viewer --permission download`) and set DUCTUS_PROMOTE_FROM_TOKEN"
            ),
        };
        let releases = self.releases.map(|dir| ductus_runtime::deploy::Mode {
            dir,
            project: self.release_project,
            reuse_check: self.deploy_reuse_check,
            requires: names(self.deploy_requires),
            branches: names(self.deploy_branches),
            promote_from,
        });
        let options = ductus_runtime::EngineOptions {
            pool_threads: self.threads.unwrap_or(defaults.pool_threads),
            db_connections: self.database_connections,
            env: self.env,
            api_listen: self.api_listen,
            stop_timeout: self.stop_timeout,
            control: true,
            rebuild: Some(Self::rebuild()),
            takeover: self.takeover.map(ductus_runtime::handover::Takeover::new).transpose()?,
            releases,
            standby: self.standby,
            cluster: self.cluster.clone(),
            pools: {
                let mut pools = self.pool.clone();
                pools.sort();
                pools.dedup();
                pools
            },
            role: self.role,
            ..defaults
        };
        Ok((self.root.unwrap_or_else(|| PathBuf::from(".")), tools::database_url(self.database_url)?, options))
    }

    /// How an engine started again in this process gets its settings (an in-process handover: a
    /// deploy or reload in a container or under a plain `ductus run`): `run`'s arguments
    /// read again, with the env file as it is now (`envfile::run_args_again`).
    fn rebuild() -> ductus_runtime::handover::Rebuild {
        std::sync::Arc::new(|| {
            let mut args = envfile::run_args_again()?;
            args.takeover = None; // the handover gives the new engine its own
            let (root, database_url, options) = args.parts()?;
            Ok(ductus_runtime::handover::Restart { root, database_url, options })
        })
    }
}

#[derive(Subcommand)]
enum Command {
    /// Start a new project: settings, environments, resources and a first interface, ready for
    /// `ductus test`. The folder must be empty (a fresh Git clone is fine).
    Init {
        /// The folder to make the project in (made if missing).
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
    /// Run every interface in a project.
    Run(RunArgs),
    /// Run the project with a Postgres of its own, for local development: nothing to install.
    /// The first run downloads Postgres (once per user); its data lives in `.ductus/postgres`
    /// and it stops with the engine. Prints the connection URL. A change to the project is
    /// applied in place by `ductus reload` in the project's folder (or an editor's "Deploy to
    /// dev"): the changed interfaces take it, the others never pause; a change only a start
    /// applies (ductus.yaml, resources.yaml) or to an interface under `--inspect` needs a restart,
    /// as the reload says. Editors find it through `.ductus/dev-engine.json` and `.ductus/dev-token`.
    Dev {
        /// Project folder containing `interfaces/`.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// Threads in the shared worker pool (default: one per CPU core).
        #[arg(long, env = "DUCTUS_THREADS")]
        threads: Option<usize>,
        /// Environment: variables from environments/<env>.yaml, secrets from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
        /// Where the REST API listens (`host:port`, or `off`).
        #[arg(long, env = "DUCTUS_API_LISTEN")]
        api_listen: Option<String>,
        /// On Ctrl-C, how long to finish the messages in hand before exiting anyway.
        #[arg(long, value_name = "DURATION", env = "DUCTUS_STOP_TIMEOUT", default_value = "30s", value_parser = parse_duration)]
        stop_timeout: std::time::Duration,
        /// Postgres's port (default: the one kept from the last run, else a free one).
        #[arg(long)]
        port: Option<u16>,
        /// Delete this project's dev database and start again.
        #[arg(long)]
        reset: bool,
        /// Don't ask before --reset deletes it.
        #[arg(long, requires = "reset")]
        yes: bool,
        /// Start only the Postgres, without the engine, and print its URL.
        #[arg(long, conflicts_with = "inspect")]
        database_only: bool,
        /// Let a debugger attach to this interface's code (its name, or a file or folder inside
        /// its folder; again for another). It runs on a thread of its own for the run, so while
        /// it's paused at a breakpoint (or looping under the debugger) only its messages wait:
        /// receiving, ACKs and every other interface go on. No time limit while a debugger is
        /// attached; it applies again when it detaches. The debugging guide shows VS Code's and
        /// Chrome's setup.
        #[arg(long, value_name = "INTERFACE")]
        inspect: Vec<String>,
        /// Where the debugger listens with `--inspect`: a port, or this machine's address and a
        /// port (never another machine's).
        #[arg(long, value_name = "ADDRESS", default_value = ductus_runtime::inspect::DEFAULT, requires = "inspect")]
        inspect_address: String,
    },
    /// Run each interface's `*.test.ts` files.
    ///
    /// Each test runs inside the engine's own JavaScript runtime with the SDK it uses, one at a
    /// time, with no database, network or engine. A failed test prints where it is, where it failed
    /// (the `expect`'s line, or the stack of what was thrown) and why; exits 1 when one fails, or
    /// when `--filter` or `--test` matches no test. A test that runs past `--timeout` (5 s) without
    /// pausing (an endless loop) or fills the script heap is stopped and fails by name; the tests
    /// after it run in a fresh runtime.
    Test {
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// Only this interface: its name, or a file or folder inside its folder
        /// (`interfaces/adt-in/route.test.ts`), as an editor passes the open file. Again for
        /// another (`--interface adt-in --interface lab-out`).
        #[arg(long)]
        interface: Vec<String>,
        /// Only the tests whose name contains this text (case matters): `--filter "A31"`.
        #[arg(long)]
        filter: Option<String>,
        /// Only the test with this name, exactly as written in `test("...")` (case matters), in
        /// every interface (or those `--interface` names); again for another. A name no test has
        /// exits 1. With `--filter`, a test must match both.
        #[arg(long, value_name = "NAME")]
        test: Vec<String>,
        /// How long each test may run without pausing before it's stopped as a runaway (an
        /// endless loop) and fails: e.g. 500ms, 30s. Raise it for a test that's meant to take long
        /// or a CI machine busy with other jobs; lower it so a looping test fails sooner. Every
        /// interface's tests get the same limit; the interface's own `timeout` applies to the
        /// engine, not here. Off while a debugger is attached (`--inspect`).
        #[arg(long, value_name = "DURATION", default_value = "5s", value_parser = parse_duration)]
        timeout: std::time::Duration,
        /// List the tests, with the file and line of each, without running them.
        #[arg(long)]
        list: bool,
        /// Run the tests under a debugger (VS Code, Chrome DevTools, anything that speaks the
        /// Chrome DevTools Protocol): listen on 127.0.0.1:9229 (or the address given, on this
        /// machine only), wait for one to attach, then run one interface's tests (`--interface`,
        /// or the only one with tests). Breakpoints and `debugger;` statements pause there; the
        /// time limit is off while it's attached. The debugging guide shows VS Code's and
        /// Chrome's setup.
        #[arg(long, value_name = "ADDRESS", num_args = 0..=1, require_equals = true, default_missing_value = "127.0.0.1:9229")]
        inspect: Option<String>,
        /// JSON Lines for tools (an editor, CI): one object per test (its interface, name, file,
        /// line, column, and when run `ok`, `ms`, the error, where it failed and the expected and
        /// actual values), then a summary. The testing guide describes every field.
        #[arg(long)]
        json: bool,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
        /// Write nothing into the project (no editor typings): for `ductus upgrade --check`.
        #[arg(long, hide = true)]
        read_only: bool,
    },
    /// Run one message through an interface's code, every destination, and show what each would
    /// do with it now: sent (and what), filtered and why, quarantined and why. Sends nothing and
    /// writes nothing: lookups (`db().query`, GET requests) are made, writes (`db().execute`, other
    /// requests) are refused and reported. The message comes from a file, a fixture, or the store
    /// (`--message`), then with what each destination did with it then, and, when other code decided
    /// that, which code version did (the first line names the version tried). With `--inspect`,
    /// under a debugger, as `ductus test --inspect`.
    Try {
        /// The interface: its name, or a file or folder inside its folder.
        interface: String,
        /// A file holding the message as the sender sends it. With `pgp:` on the interface's
        /// source, an encrypted file is decrypted and its signature checked first, with
        /// resources.yaml's keys, as the engine would (or refused saying why).
        file: Option<PathBuf>,
        /// A file in the interface's `fixtures/` folder instead.
        #[arg(long, conflicts_with = "file")]
        fixture: Option<String>,
        /// A stored message, by id: read from the database (DUCTUS_DATABASE_URL), or from the
        /// running engine at `--from` through its API.
        #[arg(long, conflicts_with_all = ["file", "fixture"])]
        message: Option<i64>,
        /// With `--message`: the engine's REST API to read it from (`https://ductus-prod:7700`):
        /// a token with the `payloads` permission (DUCTUS_API_TOKEN), and the read is in that
        /// engine's audit log.
        #[arg(long, requires = "message")]
        from: Option<String>,
        /// Only this destination's code (by its name in interface.yaml), when the others don't matter
        /// or aren't ready: the rest aren't run.
        #[arg(long)]
        destination: Option<String>,
        /// The token for `--from`.
        #[arg(long, env = "DUCTUS_API_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// With `--message` and no `--from`: the database.
        #[arg(long, env = "DUCTUS_DATABASE_URL", hide_env_values = true)]
        database_url: Option<String>,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment whose values and resources the code uses (lookups go to its databases).
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
        /// Under a debugger, as `ductus test --inspect`: listen on 127.0.0.1:9229 (or the address
        /// given, on this machine only) and wait for one before the code loads.
        #[arg(long, value_name = "ADDRESS", num_args = 0..=1, require_equals = true, default_missing_value = "127.0.0.1:9229")]
        inspect: Option<String>,
        /// One JSON document: each destination's decision, output, console lines and what it
        /// recorded then.
        #[arg(long)]
        json: bool,
    },
    /// One timeline of who changed an interface, what and why, newest first: the git commits that
    /// changed its files (its interface.yaml, its code and the shared files it imports, every
    /// version's), the deployments that changed its code (who, why, from which commit, and a ⚠
    /// when one may have undone someone else's change), the audit log's entries naming it (pauses,
    /// resends, retention) and its documentation's changes. Each line ends with the parts it touches
    /// (`[source, lab]`); `--source` or `--destination NAME` shows only one part's. Reads the
    /// project and, with DUCTUS_DATABASE_URL, the database (read-only); without it, git only.
    History {
        /// The interface: its name, or a file or folder inside its folder. One no longer in the
        /// project is found by name in what was recorded.
        interface: String,
        /// Only what touches its source: `source:`, `format`, `ordering`, `dedupe`, `durability`,
        /// `about.from`, `monitor`'s times (and an HTTP `respond` interface's code).
        #[arg(long, conflicts_with = "destination")]
        source: bool,
        /// Only what touches this destination: its block in interface.yaml, the interface's
        /// settings it has none of its own for, the files its code loads (a shared file touches
        /// each destination that loads it), its pauses, resends and alerts, its documentation.
        #[arg(long, value_name = "NAME")]
        destination: Option<String>,
        /// Everything: also the starts that ran it unchanged, payload reads and refused attempts.
        #[arg(long)]
        all: bool,
        /// How many entries, newest first.
        #[arg(long, default_value_t = 50)]
        limit: usize,
        /// Entries older than this one: the `--before` the previous page ends with.
        #[arg(long)]
        before: Option<String>,
        /// One JSON document: every entry with its time, kind, who, what, and its details (the
        /// commit and files, the deployment, the audit row, the documentation fields changed).
        #[arg(long)]
        json: bool,
        /// The database (read-only) for deployments, the audit log and documentation; git only
        /// without it.
        #[arg(long, env = "DUCTUS_DATABASE_URL", hide_env_values = true)]
        database_url: Option<String>,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment its interface.yaml is read in.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
    /// Check configs, code loading and TypeScript types for an environment (exits 1 on problems).
    Validate {
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
        /// Also check the project against this database, reading only: lane changes the next start
        /// would make, retention changes still running or waiting for a confirmation.
        #[arg(long, env = "DUCTUS_DATABASE_URL")]
        database_url: Option<String>,
        /// One JSON document for tools (an editor, CI) instead of the text: every finding with its
        /// severity, code (reference/validate.md), file, line and column, whether TypeScript or
        /// Ductus found it, and a fix where there is one; and `uses`, each function the engine
        /// calls with where interface.yaml names it and where its code declares it.
        #[arg(long)]
        json: bool,
        /// Write nothing into the project (no editor typings): for `ductus upgrade --check`.
        #[arg(long, hide = true)]
        read_only: bool,
    },
    /// Before an upgrade, run with the new version's binary (from the portable archive, on the
    /// server or beside it), reading only: the migrations its start would apply and how big the
    /// tables they work through are, the engines on the database and their versions, the project
    /// validated against the database and its tests run with the new SDK, deprecated settings in
    /// use. Exits 1 on anything that would refuse the start or fail the project. A read-only login
    /// is enough (`pg_read_all_data`).
    Upgrade {
        /// Check, change nothing (the only mode for now).
        #[arg(long, required = true)]
        check: bool,
        /// One JSON document instead of the report.
        #[arg(long)]
        json: bool,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
        /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL")]
        database_url: Option<String>,
        /// Also replay this much of the latest traffic (`1d`, `12h`) through the new version and
        /// compare it with the installed one (`ductus replay`).
        #[arg(long, value_name = "DURATION")]
        replay: Option<String>,
    },
    /// Make a release of the project: one file (a .tar.gz) holding exactly what HEAD's commit has
    /// (the project's folder of it), every interface's code version, the project version, who
    /// made it, why, from which commit (with its whole history) and the tests' result. Its id is
    /// a hash of the files it carries, so the same commit gives the same id anywhere. Refuses files
    /// that aren't committed (unless `--uncommitted`), a private key, and code imported from
    /// outside the project; runs the tests first (on what the release carries) and refuses when one
    /// fails. Writes `.ductus/releases/<project>-<id>.tar.gz`. `ductus release check` is the gate
    /// before a deploy.
    #[command(args_conflicts_with_subcommands = true, subcommand_negates_reqs = true)]
    Release {
        #[command(subcommand)]
        action: Option<ReleaseAction>,
        #[command(flatten)]
        make: ReleaseArgs,
    },
    /// Deploy a release to an engine in release mode (`ductus run --releases`): the engine holds
    /// it against what runs there (the "replaces" check: refused when it would undo someone
    /// else's work), runs the gate (`ductus release check`) against its environment unless a
    /// recent passing check can be reused, then applies it **in place** when only interfaces'
    /// code, destinations and destination settings change, or interfaces are added or removed
    /// (those interfaces take their new code, start or stop between two messages; the others
    /// never pause), else hands over to an engine running it
    /// (receiving never stops; the answer says which change needed it). Exits 1 when it wasn't
    /// deployed. Needs a token with the `deploy` permission.
    /// A file deployed gets the record of where it went written into it (its id unchanged), which
    /// an environment requiring this one first reads (DUCTUS_DEPLOY_REQUIRES). Promote from one
    /// engine to the next with `--from`; go back with `--rollback`. Example: `ductus deploy
    /// .ductus/releases/integrations-0a1b2c3d4e5f.tar.gz --to https://ductus-test:7700 -m "lab
    /// wants PV1-3 mapped"`, then `ductus deploy 0a1b2c3d4e5f --from https://ductus-test:7700 --to
    /// https://ductus-prod:7700 -m "tested in test"`.
    Deploy {
        /// The release: a file `ductus release` wrote (stored on the engine first when it isn't),
        /// or the id of a release stored there (its first 12 characters are enough). With
        /// `--rollback`, optional: the last release run there before the current one.
        #[arg(required_unless_present_any = ["rollback", "as_of", "scheduled", "cancel"])]
        release: Option<String>,
        /// The engine's REST API.
        #[arg(long, env = "DUCTUS_API_URL", default_value = "http://127.0.0.1:7700")]
        to: String,
        /// A token with the `deploy` permission (`ductus token create ci --role operator
        /// --permission deploy`).
        #[arg(long, env = "DUCTUS_API_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Promote: fetch the release (by its id) from this engine's API with its record of where
        /// it was deployed (`GET /releases/{id}/file`), store it on `--to`'s engine, and deploy it
        /// there. Example: `--from https://ductus-test:7700`.
        #[arg(long, value_name = "URL", conflicts_with = "rollback")]
        from: Option<String>,
        /// The token for `--from` (its engine's: a token with the `deploy` permission there);
        /// default: `--token`'s.
        #[arg(long, env = "DUCTUS_FROM_TOKEN", hide_env_values = true, requires = "from")]
        from_token: Option<String>,
        /// Roll back to a release that ran on that engine's environment before: the one named, or
        /// the last one before the current run (skipping any a rollback left). Not held to the
        /// environment's DUCTUS_DEPLOY_REQUIRES or DUCTUS_DEPLOY_BRANCHES; names whose newer work it
        /// undoes without refusing; the gate runs. Needs `-m`, except to `dev`.
        #[arg(long)]
        rollback: bool,
        /// Why: required, except to an environment named `dev`; recorded with the deployment,
        /// in its history and in the audit log.
        #[arg(short = 'm', long = "reason", value_name = "REASON")]
        reason: Option<String>,
        /// Deploy over someone else's work the "replaces" check names: their change is undone
        /// (recorded in the audit log as `release.force`, and in the history). Needs `-m`. Doesn't
        /// skip the environment's DUCTUS_DEPLOY_REQUIRES or DUCTUS_DEPLOY_BRANCHES.
        #[arg(long, conflicts_with = "rollback")]
        force: bool,
        /// Run every interface's tests in the gate, not only those of what the release changes
        /// there (never reuses a check).
        #[arg(long)]
        all_tests: bool,
        /// Only in place: refuse (before the gate runs) when the release changes something only a
        /// handover applies (how messages are stored, lanes, the project's own files, a port moving
        /// from one interface to another), and when applying in place fails, instead of handing over.
        /// For sites that schedule handovers.
        #[arg(long)]
        in_place_only: bool,
        /// Deploy only this interface's work from the release (repeat for several): the engine
        /// makes a release of its own from what runs there with this interface's folder and the
        /// shared code it loads taken from the release named, and deploys that (an interface the
        /// release lacks is removed, one only it has is added). Every other interface, and the
        /// project's own files, stay as they run. Refused when a shared file it needs differs and
        /// other interfaces run it (named: take them too). Example: `ductus deploy 0a1b2c3d4e5f
        /// --interface adt-to-lab -m "lab's fix, without billing's change"`.
        #[arg(long = "interface", value_name = "NAME", conflicts_with = "rollback")]
        interfaces: Vec<String>,
        /// Instead of naming the release: the one that ran there at this time (`2026-12-14T08:00:00Z`)
        /// or this long ago (`2d`), "how it was then". With --interface, only that interface's work
        /// from it (one interface put back); with --rollback, the whole of it as a rollback.
        #[arg(long, value_name = "TIME", conflicts_with_all = ["release", "from"])]
        as_of: Option<String>,
        /// Schedule it instead of deploying now: at this time (`2026-12-19T02:00:00-05:00`) or this
        /// long from now (`3h`), at most 90 days ahead. The release is chosen and the gate runs now;
        /// at the time the engine deploys it as you (your account read again), everything checked
        /// again as for a deploy sent then. Missed, never deployed late, when no engine runs there
        /// then (15 minutes late at most). Example: `ductus deploy 0a1b2c3d4e5f --at
        /// 2026-12-19T02:00:00-05:00 -m "lab cutover, in the quiet hour"`.
        #[arg(long, value_name = "TIME")]
        at: Option<String>,
        /// List the deploys scheduled there (waiting, then the last 20 that ended, with what came of
        /// each) and stop.
        #[arg(long, conflicts_with_all = ["release", "rollback", "as_of", "at", "cancel", "from"])]
        scheduled: bool,
        /// Cancel the scheduled deploy with this id (`--scheduled` lists them) and stop.
        #[arg(long, value_name = "ID", conflicts_with_all = ["release", "rollback", "as_of", "at", "from"])]
        cancel: Option<i32>,
        /// The engine's report as JSON.
        #[arg(long)]
        json: bool,
        /// How long to wait for the engine's answer (its turn behind other deploys, up to 5
        /// minutes; the gate, up to 30; then applying it).
        #[arg(long, value_name = "DURATION", default_value = "40m", value_parser = parse_duration)]
        timeout: std::time::Duration,
    },
    /// Run a period's messages through this version's code again, sending nothing, and compare what
    /// each destination's code decides (sent and what, filtered, quarantined) with the installed
    /// version run beside it, with what was recorded, and with kept outputs (`save_output`): the
    /// evidence a change board asks for before an upgrade or a code change. Messages past their
    /// retention are read from the archive (`archive:`) when another version runs beside this one:
    /// last year's traffic through today's code. Reads only (a read-only login or a replica is
    /// enough). Exits 1 when anything differs. Example:
    /// `ductus replay --baseline v12 --since 2026-03-01 --until 2026-04-01`.
    Replay {
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
        /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL")]
        database_url: Option<String>,
        /// The period's start: a duration back from its end (`24h`, `7d`), a date (`2026-03-01`,
        /// midnight UTC) or a time (RFC 3339).
        #[arg(long, default_value = "24h")]
        since: String,
        /// The period's end, a date or a time, as `--since`; default now.
        #[arg(long)]
        until: Option<String>,
        /// Only this interface (repeat it for more).
        #[arg(long)]
        interface: Vec<String>,
        /// At most this many messages per interface, the first in the period: a sample.
        #[arg(long)]
        limit: Option<u64>,
        /// What it's compared with besides the record: `installed` (the version installed on this
        /// server, run beside this one: the default), `stored` (kept outputs only), or the path of
        /// another ductus binary.
        #[arg(long)]
        against: Option<String>,
        /// Compare with another version of the project instead: a folder, or a Git revision of this
        /// one (`main`, `v12`, `HEAD~1`): the same report for a code change. It runs with this binary
        /// unless --against names one.
        #[arg(long)]
        baseline: Option<String>,
        /// Also write the report to this file: a page a change board can read and sign (.html), or
        /// JSON (.json).
        #[arg(long)]
        report: Option<PathBuf>,
        /// The report as JSON on stdout instead of text.
        #[arg(long)]
        json: bool,
        /// Leave field values out of the examples: the report then holds no patient data.
        #[arg(long)]
        hide_values: bool,
        /// Write this version's decisions as JSON lines: what the comparing version reads.
        #[arg(long, hide = true)]
        emit: bool,
    },
    /// Hand the running engine over to a new one on the project (or release) as it is now,
    /// refusing no connection: a reload. The new engine starts beside the running one on the same
    /// listening sockets; once it's ready, the running one stops and lets go. Linux: the package's
    /// `systemctl reload ductus` runs it, and the new engine is the binary now on disk (an
    /// upgrade too); exit 0 once it sends, 1 when it couldn't take over (the running engine goes
    /// on: the reason is printed). The Windows service: the same, from an elevated shell; the new
    /// engine is the version now installed and reads ductus.env again.
    Handover {
        /// The running engine's control socket (default: `$RUNTIME_DIRECTORY/control`, which
        /// systemd sets for the service and its reload, else /run/ductus/control; on Windows the
        /// service's pipe, `\\.\pipe\ductus-control`).
        #[arg(long, env = "DUCTUS_CONTROL")]
        control: Option<PathBuf>,
        /// How long the new engine may take to be ready: it migrates the database first.
        #[arg(long, value_name = "DURATION", default_value = "5m", value_parser = parse_duration)]
        timeout: std::time::Duration,
        /// Start the new engine with this command's environment rather than the running
        /// engine's: under systemd, ductus.env as it is now (the unit's reload passes this). Not on
        /// Windows, where the new engine reads ductus.env itself.
        #[arg(long)]
        with_environment: bool,
        /// Why: recorded with the new engine's deployment, beside who asked (the person behind
        /// `sudo`, else this account; `systemctl reload` is recorded as systemd's, with no reason).
        /// Example: `sudo ductus handover -m "lab wants PV1-3 mapped"`.
        #[arg(short = 'm', long = "reason", value_name = "REASON")]
        reason: Option<String>,
    },
    /// Apply the project folder as it is now to the running engine (folder mode), in place: only
    /// the interfaces whose files or settings changed take the change (between two messages, or
    /// restarting alone; added ones start, removed ones stop), every other interface goes on
    /// untouched. What only a start reads (ductus.yaml, resources.yaml, docs-schema.yaml, the
    /// environment's secrets file, a new binary, ductus.env with `--with-environment`) is applied
    /// by the handover instead, said in the answer. Recorded as a deployment (`ductus history`).
    /// Asks over the control socket where there is one (Linux under the package, containers, the
    /// Windows service from an elevated shell), else the engine's API with a `deploy` token (a
    /// plain `ductus run`). `systemctl
    /// reload ductus` runs it. In a project's folder whose `ductus dev` runs, with no token given,
    /// it reloads that engine (with the token `ductus dev` keeps in `.ductus/dev-token`); a dev
    /// engine applies in place only and says to restart it for the rest. Exit 0 once the engine
    /// runs the folder, 1 when it was refused (nothing changed: the reason is printed). Example:
    /// `git pull && sudo ductus reload -m "lab codes from LAB-142"`.
    Reload {
        /// The running engine's control socket (default: `$RUNTIME_DIRECTORY/control`, else
        /// /run/ductus/control when it's there; without one, the API is asked).
        #[arg(long, env = "DUCTUS_CONTROL")]
        control: Option<PathBuf>,
        /// The engine's API, asked when there's no control socket.
        #[arg(long, env = "DUCTUS_API_URL", default_value = "http://127.0.0.1:7700")]
        api: String,
        /// A token with the `deploy` permission, for the API (`ductus token create reload --role
        /// operator --permission deploy`).
        #[arg(long, env = "DUCTUS_API_TOKEN", hide_env_values = true)]
        token: Option<String>,
        /// Why: recorded with the deployment, beside who asked.
        #[arg(short = 'm', long = "reason", value_name = "REASON")]
        reason: Option<String>,
        /// Refuse what only the handover applies, instead of handing over (nothing changes then).
        #[arg(long)]
        in_place_only: bool,
        /// Pass this command's environment along (the unit's reload: ductus.env read again): a
        /// `DUCTUS_*` value that differs from the running engine's is applied by the handover.
        /// Control socket only.
        #[arg(long)]
        with_environment: bool,
        /// How long a handover's new engine may take to be ready.
        #[arg(long, value_name = "DURATION", default_value = "5m", value_parser = parse_duration)]
        timeout: std::time::Duration,
        /// Print the report as JSON (what `POST /engine/reload` answers).
        #[arg(long)]
        json: bool,
    },
    /// Create something new in a project.
    New {
        #[command(subcommand)]
        what: NewCommand,
    },
    /// List the ports and HTTP routes a project listens on, the hosts it connects to, and port
    /// conflicts, for an environment (exits 1 on conflicts).
    Ports {
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
    /// The things interfaces share, and what uses each: databases, APIs, SFTP servers, directories,
    /// certificates and keys (resources.yaml), and shared code. With a name: that one in full, with
    /// every interface that uses it, how, who to ask, and the interfaces those feed. Reads the
    /// project's files (exits 1 when an interface's config doesn't load, or nothing has the name).
    Assets {
        /// One asset by its name: an entry of resources.yaml (`patient_db`), or a shared file's path
        /// (`lib/codes.ts`).
        name: Option<String>,
        /// Only one kind: database, api, sftp, ldap, certificate, pgp or code.
        #[arg(long, value_name = "KIND", value_parser = asset_kind)]
        kind: Option<ductus_core::assets::AssetKind>,
        /// Only those nothing in the project uses.
        #[arg(long)]
        unused: bool,
        /// Print them as one JSON array, each with its uses.
        #[arg(long)]
        json: bool,
        /// Print only the first N assets (with a name: its first N interfaces), then how many more;
        /// 0 prints all.
        #[arg(long, value_name = "N", default_value_t = 0)]
        limit: usize,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
    /// Everything the project says with some words in it: interfaces, destinations, assets, owners,
    /// applications and vendors by name; variables and secrets by name (never a value); settings and
    /// code by line, with the file and line. Every word must be there, ignoring case. A value written
    /// out where a secret belongs shows as `…` and is never searched; messages, tests and fixtures
    /// aren't either. Reads the project's files; exits 1 when nothing is found.
    Find {
        /// What to find: `lab01`, `mllp 6661`, `"Dr Smith"`. More than one word: all of them, in any order.
        #[arg(required = true, value_name = "WORDS")]
        words: Vec<String>,
        /// Only one group: interface, destination, asset, owner, application, vendor, variable,
        /// secret, setting or code.
        #[arg(long = "in", value_name = "GROUP", value_parser = find_group)]
        group: Option<ductus_core::find::Group>,
        /// Print them as one JSON array.
        #[arg(long)]
        json: bool,
        /// Print only the first N of each group, then how many more; 0 prints all.
        #[arg(long, value_name = "N", default_value_t = 0)]
        limit: usize,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment whose variables and secrets are searched: environments/<env>.yaml and
        /// secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
    /// Which interfaces a vendor, application or host touches, how, and who owns them: for a
    /// vendor breach or a VPN/IP change. Reads `about:`, destinations, resources.yaml, and the
    /// databases and APIs code uses.
    #[command(group(clap::ArgGroup::new("what").required(true).args(["vendor", "application", "host"])))]
    Impact {
        /// e.g. "Epic Systems" (ignores case).
        #[arg(long)]
        vendor: Option<String>,
        /// e.g. "Sunquest Lab" (ignores case).
        #[arg(long)]
        application: Option<String>,
        /// An address, subnet (10.20.30.0/24) or host name.
        #[arg(long)]
        host: Option<String>,
        /// Look host names up in DNS, so names in the config match addresses (and the other way round).
        #[arg(long)]
        resolve: bool,
        /// Print only the first N interfaces affected, then how many more (the counts stay over
        /// all of them); 0 prints all.
        #[arg(long, value_name = "N", default_value_t = 0)]
        limit: usize,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
    /// Check every connection the project needs, from this server: DNS, TCP (with the address
    /// a firewall request needs), TLS (certificate, expiry), then each system's own login.
    /// For the engine's database also how long a durable commit takes and the Postgres
    /// settings that matter to the engine (`DOC` findings: durability, caching, connections
    /// for a handover, autovacuum). Explains failures in plain words. Never sends anything to
    /// a destination. Exits 1 if something failed.
    Doctor {
        /// Only what these interfaces use (repeat for several); the engine's database always.
        #[arg(long)]
        interface: Vec<String>,
        /// Longest wait per step, e.g. 5s or 500ms.
        #[arg(long, value_name = "DURATION", default_value = "5s", value_parser = parse_duration)]
        timeout: std::time::Duration,
        /// Also save the report (for a network team or vendor): JSON if the name ends in .json.
        #[arg(long)]
        report: Option<PathBuf>,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
        /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL")]
        database_url: Option<String>,
    },
    /// The company-defined documentation fields (`docs-schema.yaml`) and their values (`custom:`)
    /// for every interface, destination and resource. Exits 1 if a required value is missing.
    Docs {
        /// Only what's missing.
        #[arg(long)]
        missing: bool,
        /// As JSON, for a report or another tool (always every entry: `--limit` is for a terminal).
        #[arg(long)]
        json: bool,
        /// Print only the first N entries, then how many more (whether something is missing,
        /// and the exit code, stay over all of them); 0 prints all.
        #[arg(long, value_name = "N", default_value_t = 0)]
        limit: usize,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
    /// Who owns which interface, destination and resources.yaml entry (`about.owner`, `owner` on
    /// a destination someone else owns, `owner` in resources.yaml), and, with a database, whether
    /// each owner is an account (username, email or display name), a team in `owners:` or nobody.
    /// `ductus owners reassign` moves ownership.
    #[command(args_conflicts_with_subcommands = true)]
    Owners {
        #[command(subcommand)]
        action: Option<OwnersAction>,
        /// Fail (exit 1) if an owner is no account, team or address, a disabled account, or names
        /// several accounts. Needs the database.
        #[arg(long)]
        check: bool,
        /// Print only the first N owners, then how many more (`--check` and the counts stay over
        /// all of them); 0 prints all.
        #[arg(long, value_name = "N", default_value_t = 0)]
        limit: usize,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
        /// Where the accounts are (without it, owners aren't matched to them).
        #[arg(long, env = "DUCTUS_DATABASE_URL")]
        database_url: Option<String>,
    },
    /// Manage the people who sign in (in the engine's database; that is how the first admin is
    /// made). Roles: viewer reads, operator also drains, resends and runs connection checks, admin
    /// also manages users and tokens. Permissions beyond a role: `payloads` (read message
    /// payloads), `audit`.
    User {
        #[command(subcommand)]
        action: UserAction,
        /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL", global = true)]
        database_url: Option<String>,
        /// The project folder (its ductus.yaml sets the password rules).
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".", global = true)]
        root: PathBuf,
    },
    /// The license: which build this is and what its installed license file grants, or install
    /// one (`ductus license install FILE`). Straight from the engine's database, which keeps the
    /// file for every engine on it. The community edition takes none (it has no paid features);
    /// the official build runs as the community edition until one is installed, and a lapsed one
    /// only locks changes to paid features' settings: nothing stops messages.
    License {
        #[command(subcommand)]
        action: Option<LicenseAction>,
        /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL", global = true)]
        database_url: Option<String>,
    },
    /// Manage REST API tokens (in the engine's database). Roles: viewer reads, operator also
    /// drains and runs connection checks, admin also manages users and tokens. A token can't read
    /// message payloads unless it is given `--permission payloads`.
    Token {
        #[command(subcommand)]
        action: TokenAction,
        /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL", global = true)]
        database_url: Option<String>,
    },
    /// The audit log (who did what), straight from the engine's database.
    Audit {
        #[command(subcommand)]
        action: AuditAction,
        /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL", global = true)]
        database_url: Option<String>,
    },
    /// Write this engine's database, without its messages, to one file for a new database
    /// (`ductus import`): people, tokens, pauses, file pickup's progress, dedupe keys, alerts, the
    /// deploy history and the audit log. Sealed with DUCTUS_SECRET_KEY. Refuses while messages
    /// wait or sit quarantined (`ductus drain --wait --stop` first). Straight from the database.
    Export {
        /// The file to write (refused if it exists): `--out adt-prod.dex`.
        #[arg(long, short)]
        out: PathBuf,
        /// Export even though messages wait, are held or sit quarantined: they stay in this
        /// database, unsent.
        #[arg(long)]
        leave_messages: bool,
        /// Write the file in the clear, without DUCTUS_SECRET_KEY. It holds password hashes and
        /// message keys (patient ids): keep it like a password file.
        #[arg(long)]
        unsealed: bool,
        /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL")]
        database_url: Option<String>,
    },
    /// Write a `ductus export` file into a new, empty database, before any engine starts on it:
    /// its tables as the export's version had them, the rows, then this version's later
    /// migrations. Needs the old engine's DUCTUS_SECRET_KEY.
    Import {
        /// The file `ductus export` wrote.
        file: PathBuf,
        /// Read and check the whole file (whole, opens with this key, what it holds), writing
        /// nothing: no database needed.
        #[arg(long)]
        check: bool,
        /// The new database, as a PostgreSQL URL: `postgres://ductus@db2/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL")]
        database_url: Option<String>,
    },
    /// An `isolation: process` interface's code, run by the engine in a child of its own: not for
    /// starting by hand. It talks to the engine in JSON lines on stdin and stdout.
    #[command(hide = true)]
    Isolate {
        /// The project folder.
        #[arg(long)]
        root: PathBuf,
        /// The environment's name.
        #[arg(long)]
        env: String,
        /// The interface whose code it runs.
        #[arg(long)]
        interface: String,
    },
    /// Stop taking new messages and deliver what's stored (for upgrades without a handover and
    /// server moves): MLLP listeners close, queued HTTP answers 503, file pickup and schedules
    /// pause. Through the running engine's REST API.
    Drain {
        /// Exit the engine once nothing is pending.
        #[arg(long)]
        stop: bool,
        /// Wait until drained, showing what's left.
        #[arg(long)]
        wait: bool,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// Take new messages again after `ductus drain`; or, with an interface, resume its paused
    /// destination (it sends its backlog in order), with --key one paused key (what it held is
    /// sent first, in order), or with --link its paused links.
    Resume {
        /// Resume this interface's paused destination (instead of ending a drain).
        interface: Option<String>,
        /// Which destination (needed when the interface has several).
        destination: Option<String>,
        /// Resume the interface's links (`source: link`) instead: its sending engines send again.
        #[arg(long, requires = "interface", conflicts_with = "destination")]
        link: bool,
        /// Resume only this ordering key's pause (`ductus pause --key`).
        #[arg(long, requires = "interface", conflicts_with = "link")]
        key: Option<String>,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// Pause a destination at once: nothing is sent or retried until `ductus resume <interface>
    /// [destination]`; messages keep queueing. Act first, explain after: the reason is optional,
    /// and running it again with --reason adds one. With --link, pause a `source: link`
    /// interface's links instead: its sending engines hold their messages (planned maintenance
    /// here) until --until or `ductus resume <interface> --link`. With --key, pause one ordering
    /// key for the destination instead (one patient's or one order's messages held, or
    /// quarantined with --quarantine, while every other key's are sent) until --until or
    /// `ductus resume <interface> [destination] --key`. Through the running engine's REST API.
    Pause {
        /// The interface whose destination to pause (with --link: whose links).
        interface: String,
        /// Which destination (needed when the interface has several).
        destination: Option<String>,
        /// Why (can be added later). With --link, the sending engines show it on their
        /// destination's page.
        #[arg(long)]
        reason: Option<String>,
        /// Pause the interface's links (`source: link`): its sending engines hold their messages,
        /// say so on their destination's page and don't alert until --until (plus a minute).
        /// Messages already on their way are stored; its destinations and other interfaces go on.
        #[arg(long, conflicts_with = "destination")]
        link: bool,
        /// Pause only this ordering key's messages (its value as the engine stores it: what the
        /// interface's `ordering.key` reads, such as the MRN), not the whole destination.
        #[arg(long, conflicts_with = "link")]
        key: Option<String>,
        /// With --key: quarantine the key's messages for a person to look at, instead of holding
        /// them to send in order when the key is resumed.
        #[arg(long, requires = "key")]
        quarantine: bool,
        /// With --link or --key: when the pause ends by itself, as a duration from now (`2h`) or a
        /// time (`2026-12-03T02:30:00Z`). Without it, the pause lasts until `ductus resume`.
        #[arg(long)]
        until: Option<String>,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// Send a period's messages again to one destination: what it quarantined (the default),
    /// what it didn't get (--missing: also filtered, and messages from before the destination was
    /// added, the backfill), or everything (--all: a receiver lost what it got). Prints what would
    /// go first; --dry-run stops there. Each message keeps its id and goes ahead of what waits in
    /// its lane; at most 100,000 messages per resend. Through the running engine's REST API
    /// (operator; --key also needs `payloads`).
    Resend {
        /// The interface whose messages to send again.
        interface: String,
        /// Which destination (needed when the interface has several).
        destination: Option<String>,
        /// From: a duration back from --until (`24h`, `7d`) or a time (`2026-12-14T02:00:00Z`).
        #[arg(long)]
        since: String,
        /// Until this time (exclusive). Default: now.
        #[arg(long)]
        until: Option<String>,
        /// What the destination quarantined (the default).
        #[arg(long, conflicts_with_all = ["missing", "all"])]
        quarantined: bool,
        /// Everything the destination didn't get: quarantined, filtered, or no delivery at all.
        #[arg(long, conflicts_with = "all")]
        missing: bool,
        /// Everything, sent too.
        #[arg(long)]
        all: bool,
        /// Only this ordering key's messages (its value as the engine stores it, such as the MRN).
        #[arg(long)]
        key: Option<String>,
        /// Print what would go and change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Why (kept with each message's actions and in the audit log).
        #[arg(long)]
        reason: Option<String>,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// Give one interface a `console` level of its own for a while, to look into something in
    /// production without a deploy: which of its code's `console` lines reach the engine's log. It
    /// ends by itself (--for), and when the engine restarts. At `debug` its errors are logged in
    /// full too, so the log can hold patient data: the token needs the `payloads` permission, and
    /// the audit log says who asked. Through the running engine's REST API.
    Console {
        /// The interface whose code's lines to log.
        interface: String,
        /// `debug` (every line, and errors in full), `info`, `warn` or `off`.
        #[arg(value_parser = ["debug", "info", "warn", "off"], required_unless_present = "end")]
        level: Option<String>,
        /// How long: `15m`, `2h`; at most a day.
        #[arg(long = "for", value_name = "DURATION", default_value = "15m")]
        lasting: String,
        /// Why (kept in the audit log).
        #[arg(long)]
        reason: Option<String>,
        /// End it now: the environment's `console:` applies again.
        #[arg(long, conflicts_with_all = ["level", "reason"])]
        end: bool,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// How long each interface keeps its messages (`retention:` in interface.yaml), changes in
    /// progress, shorter values waiting for a confirmation, each archiving interface's archive
    /// (`archive:`: how much, how small, how far behind, its windows and any waiting for a
    /// confirmation), expired partitions that had to stay, and what goes in the next 7 days (1.3.5:
    /// partitions that drop, and what each archive purges). Through the running engine's REST API.
    Retention {
        #[command(subcommand)]
        action: Option<RetentionAction>,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// What each interface stores (1.3.5): messages and bytes a day over the last 7 and 28 days,
    /// by message type; the hot store on disk now and the size it settles at at that rate; each
    /// archive's size now and in 30, 90 and 365 days. From counts the engine keeps as it stores
    /// (since the upgrade to 1.3.5) and the database's catalog: nothing is scanned. Through the
    /// running engine's REST API.
    Storage {
        /// The report as JSON (`GET /api/v1/storage`), every field.
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// Find messages in the hot store and the archive (1.3.4), newest first: when, which interface,
    /// status, where it is (`hot`, `archived`, or both) and whether its payload is still kept. By
    /// key (the MRN, for HL7: `ordering.key`) or control id (MSH-10), an index lookup over any
    /// dates; by `--text`, `--type`, or interface, status and dates alone, a scan of at most 31
    /// days, printed as the engine reads (about a second a page). Through the running engine's
    /// REST API; a key, control id or text needs a token with the `payloads` permission (a key is
    /// usually an MRN). Each search is in the audit log.
    Search {
        /// The ordering key's value, exactly (`1000034`).
        key: Option<String>,
        /// MSH-10, exactly, instead of (or as well as) the key.
        #[arg(long)]
        control_id: Option<String>,
        /// Text the message contains, as received (case matters): reads every message in the
        /// dates, at most 31 days (by default the last 31).
        #[arg(long)]
        text: Option<String>,
        /// MSH-9's code and event (`ADT^A08`); `*` matches any run of characters (`ADT^*`).
        #[arg(long = "type", value_name = "TYPE")]
        message_type: Option<String>,
        /// Only this interface's.
        #[arg(long)]
        interface: Option<String>,
        /// Only this status: pending, sent, quarantined, filtered or duplicate.
        #[arg(long)]
        status: Option<String>,
        /// Received on or after: a date (`2026-11-01`, midnight UTC) or a time (RFC 3339).
        #[arg(long)]
        from: Option<String>,
        /// Received before: a date or a time, as `--from`.
        #[arg(long)]
        to: Option<String>,
        /// At most this many (default 50, at most 500).
        #[arg(long)]
        limit: Option<u32>,
        /// The answer as the API gives it (JSON).
        #[arg(long)]
        json: bool,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// Where each destination's backlog sits: the lanes messages wait in (the ordering key's
    /// hash), the first message of each (key, age, attempts, last error), and which worker a
    /// failing message holds up. With `--traffic`, where an interface's latest messages went
    /// instead: per lane, per worker, its busiest keys and, in a cluster, per member. Through the
    /// running engine's REST API (viewer token; keys need the `payloads` permission).
    Hotspots {
        /// Only this interface (required with `--traffic`).
        interface: Option<String>,
        /// Lanes to list, most first (default 10).
        #[arg(long)]
        lanes: Option<usize>,
        /// Where the interface's latest messages went (1.2.7), not where they wait.
        #[arg(long, requires = "interface")]
        traffic: bool,
        /// With `--traffic`: how many of the latest messages to count (default 1000, at most
        /// 10000).
        #[arg(long, requires = "traffic")]
        last: Option<usize>,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// The archive (`archive:` on an interface): `ductus archive replay` queues archived messages
    /// again as new messages (the official build, 1.3.7). Searching it is `ductus search`; its
    /// sizes and windows, `ductus retention`.
    Archive {
        #[command(subcommand)]
        action: ArchiveAction,
    },
    /// Alerts (`alerts:` in ductus.yaml): what is open, from the running engine's REST API (viewer
    /// token); or `ductus alerts test <channel>`, which sends a test notification straight from
    /// ductus.yaml (no engine needed: check the mail server or webhook before going live).
    Alerts {
        #[command(subcommand)]
        action: Option<AlertsAction>,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// Put what the engine left about a problem in one file to read and send us: `ductus report
    /// hang` (1.2.10), after the service ended a hung engine or the log said its scheduler stalled.
    Report {
        #[command(subcommand)]
        what: ReportWhat,
    },
    /// Manage encrypted secrets (secrets/<env>.json; key in DUCTUS_SECRET_KEY).
    Secret {
        #[command(subcommand)]
        action: SecretAction,
    },
    /// Certificates for `tls:` on listeners (`certificates:` in resources.yaml).
    Cert {
        #[command(subcommand)]
        action: CertAction,
    },
    /// The Windows service (as an administrator).
    Service {
        #[command(subcommand)]
        action: ServiceAction,
    },
    /// Print the REST API's OpenAPI document (the same as `GET /api/v1/openapi.json`, without a
    /// running engine).
    ApiSpec,
    /// APIs both ways: a key for an `apis:` entry with `oauth2:` that signs its token requests
    /// (SMART Backend Services) and the public half to register with the server; and the OpenAPI
    /// document of the project's HTTP sources, for the partners who call them.
    Api {
        #[command(subcommand)]
        action: ApiAction,
    },
    /// Write what an editor needs to help with the project, for the version installed: the SDK's
    /// typings (.ductus/types) and a tsconfig.json for the interfaces' code, and the configuration
    /// files' schemas (.ductus/schema) with VS Code's settings pointing at them, for completion,
    /// descriptions on hover and mistakes underlined in interface.yaml, resources.yaml and
    /// ductus.yaml. `ductus test` and `validate` do it too; run it after an upgrade.
    Types {
        /// Project folder.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
    },
    /// Write the docs site's reference pages (`DOCS/reference`) from this binary: the command line,
    /// the REST API, every setting, Event Log IDs, metrics and audit actions. For the docs, not
    /// for users.
    #[command(hide = true)]
    Reference {
        /// The docs folder (with SUMMARY.md, whose reference part is rewritten).
        #[arg(default_value = "docs")]
        docs: PathBuf,
    },
    /// Show message counts by interface and status (from the database, also while the engine is
    /// down); with a token, also each interface's and destination's health from the running
    /// engine (silent, behind, stalled, paused, catching up...).
    Status {
        /// The engine's database, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL")]
        database_url: Option<String>,
        #[command(flatten)]
        api: ApiArgs,
    },
    /// Measure what this machine and its database do with the real engine, and what the numbers
    /// mean for sizing: durable commits, the round trip to the database, messages stored per
    /// second over MLLP (strict on 1 and 16 connections, relaxed on 16) with each ACK's wait and
    /// delivery's pace, fan-out to 1, 5 and 25 destinations, a CSV file's rows, HTTP respond
    /// mode, the guides' ORU transform per CPU thread, and the memory of 100 and 1,000 idle
    /// interfaces. Every scenario runs three times, alternated, and each number is the range
    /// they gave (`--quick`: once). Runs in a schema of its own in the database, made and
    /// dropped by it (the engine's own data is never read or touched), so the login needs
    /// `CREATE` on the database. Nothing is sent anywhere but this machine. `ductus bench
    /// compare` puts saved runs (`--json`) side by side.
    #[command(args_conflicts_with_subcommands = true)]
    Bench {
        #[command(subcommand)]
        face: Option<BenchFace>,
        /// How long each timed scenario (MLLP, HTTP, transforms) measures for, after a second's
        /// warm-up, in whole seconds from `1s` to `10m`. Fan-out, file and memory run a set amount
        /// of work instead.
        #[arg(long = "for", value_name = "DURATION", default_value = "2s", value_parser = bench_duration)]
        duration: std::time::Duration,
        /// One pass instead of three: quicker, and the numbers come without their range.
        #[arg(long)]
        quick: bool,
        /// As JSON (the machine, the database, each scenario's numbers and the advice), to keep
        /// or compare with another machine's.
        #[arg(long)]
        json: bool,
        /// Bench although an engine is running on this database (both are slower meanwhile; its
        /// data is still never touched).
        #[arg(long)]
        yes: bool,
        /// Instead of the scenarios, the cost budget Ductus's CI holds every change to: an engine
        /// with 1,001 interfaces started (timed), idle for a minute (its statements to the
        /// database, rows written, CPU, tasks, threads, memory), then 100 strict messages one at
        /// a time (rows and statements per message), and the binary's size, each against the
        /// limit set for it in this version. Exits with an error when one is over, naming it and
        /// the statements counted. About 80 s.
        #[arg(long, conflicts_with_all = ["quick", "duration"])]
        budget: bool,
        /// The database to bench, as a PostgreSQL URL: `postgres://ductus@db1/ductus?sslmode=verify-full`.
        #[arg(long, env = "DUCTUS_DATABASE_URL")]
        database_url: Option<String>,
        /// The most connections the bench's engine opens to the database, as `ductus run
        /// --database-connections` (the same variable): an engine run with fewer is benched with
        /// fewer. Its lock and the bench's measuring take two more. `--budget` keeps its own, the
        /// one its limits are set for.
        #[arg(long, env = "DUCTUS_DATABASE_CONNECTIONS", default_value_t = 32)]
        database_connections: u32,
    },
    /// Send synthetic ADT messages over MLLP.
    Gen {
        /// The MLLP listener to send to, `host:port`.
        #[arg(long, default_value = "127.0.0.1:6661")]
        to: String,
        /// How many messages to send.
        #[arg(long, default_value_t = 1000)]
        count: u64,
        /// Distinct patients (MRNs) to spread messages across.
        #[arg(long, default_value_t = 200)]
        patients: u64,
        /// Total messages per second; 0 = as fast as ACKs come back.
        #[arg(long, default_value_t = 0)]
        rate: u64,
        /// Concurrent MLLP connections. Each patient always uses the same connection.
        #[arg(long, default_value_t = 1)]
        connections: u64,
        /// Fraction of messages (0..1) for one hot patient, e.g. 0.3.
        #[arg(long, default_value_t = 0.0)]
        hot: f64,
        /// Added to every sequence number and patient number, so several generators can feed one
        /// sink without their messages looking like duplicates.
        #[arg(long, default_value_t = 0)]
        offset: u64,
        /// Send over TLS (also on with --ca or --certificate), checking the receiver's certificate
        /// against this system's trusted roots and --ca, as the engine's `tls:` does.
        #[arg(long)]
        tls: bool,
        /// A CA (PEM) the receiver's certificate may come from (a self-signed one: that file).
        #[arg(long)]
        ca: Option<PathBuf>,
        /// Present this client certificate (PEM, ours first), with --key.
        #[arg(long, requires = "key")]
        certificate: Option<PathBuf>,
        /// The client certificate's private key (PEM).
        #[arg(long, requires = "certificate")]
        key: Option<PathBuf>,
        /// Connect from this address of this machine (127.0.0.2 on Linux, say), to try a
        /// receiver's `allow:` list as a sender elsewhere would.
        #[arg(long)]
        from: Option<std::net::IpAddr>,
    },
    /// Receive messages over MLLP, ACK them, and verify per-patient ordering. With --smtp or
    /// --http, a mail server or web server that accepts everything and prints it instead (to see
    /// what alerts send without a real one).
    Sink {
        /// The MLLP port to listen on (127.0.0.1).
        #[arg(long, default_value_t = 6662)]
        port: u16,
        /// Be an SMTP server on this port: print each mail (and keep it in --dir).
        #[arg(long, conflicts_with = "http")]
        smtp: Option<u16>,
        /// Be an HTTP server on this port: print each request's body (and keep it in --dir).
        #[arg(long)]
        http: Option<u16>,
        /// Also write each mail or request to a file of its own here.
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Answer AR (application reject) to messages that contain this text, as a receiver that
        /// refuses them would (repeat for several). The engine quarantines them.
        #[arg(long, conflicts_with_all = ["smtp", "http"])]
        reject: Vec<String>,
        /// Wait this long before each ACK (`40ms`), as a receiver that takes that long per
        /// message would: what a destination's round trip costs, for measuring `workers`.
        /// MLLP waits for each ACK, so each connection is held that long per message; several
        /// connections are answered side by side. Default: at once.
        #[arg(long, value_name = "DURATION", value_parser = parse_duration, conflicts_with_all = ["smtp", "http"])]
        delay: Option<std::time::Duration>,
        /// Take MLLP over TLS only, presenting --certificate and --key (as the engine's `tls:` on a
        /// listener).
        #[arg(long, requires_all = ["certificate", "key"], conflicts_with_all = ["smtp", "http"])]
        tls: bool,
        /// The certificate to present (PEM, ours first, then intermediates).
        #[arg(long, requires_all = ["tls", "key"])]
        certificate: Option<PathBuf>,
        /// The certificate's private key (PEM).
        #[arg(long, requires_all = ["tls", "certificate"])]
        key: Option<PathBuf>,
        /// Ask senders for a client certificate this CA (PEM) issued; others are refused.
        #[arg(long, requires = "tls")]
        clients_ca: Option<PathBuf>,
        /// Only client certificates whose subject matches (`CN=bridges*.hospital.org`; repeat).
        #[arg(long = "subject", requires = "clients_ca")]
        subjects: Vec<String>,
    },
}

#[derive(Subcommand)]
enum ApiAction {
    /// Print a new private key (P-384, PEM) for `oauth2.private_key`. Pipe it into a secret so it
    /// never sits in a file: `ductus api key | ductus secret set EPIC_JWT_KEY --env prod`.
    Key,
    /// Print the JWK Set of an API entry's `oauth2.private_key` (its public half, with `kid`), to
    /// register with the server (its "JWK Set" or "public key" field).
    Jwks {
        /// The `apis:` entry.
        api: String,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
    /// Print (or write) the OpenAPI 3.1 document of the project's HTTP sources: their paths,
    /// methods and parameters, each body's media type and `schema:`, how callers authenticate
    /// (`auth:`), and the answers the engine gives. Give it to the partners who call them.
    Doc {
        /// Only the HTTP sources on this port.
        #[arg(long)]
        port: Option<u16>,
        /// Write it to this file instead of printing it.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum KeyKind {
    Rsa,
    Ecdsa,
}

#[derive(Subcommand)]
enum ServiceAction {
    /// Show the account the service runs as; with NAME, run it as that account: grants it "Log on
    /// as a service", checks its password, and restarts the service if it was running. NAME is
    /// `DOMAIN\svc-ductus$` (a gMSA: no password), `DOMAIN\name` or `.\name` (asks for its
    /// password; upgrades keep it, unless one has to stop the service: the Event Log then says to
    /// give it again), or `NT SERVICE\Ductus` (the default).
    Account {
        /// The account: `DOMAIN\name`, a gMSA (`DOMAIN\name$`), or none to show the current one.
        name: Option<String>,
        /// Read the password from stdin (one line) instead of asking.
        #[arg(long, requires = "name")]
        password_stdin: bool,
        /// Start the service afterwards even if it was stopped.
        #[arg(long, requires = "name")]
        start: bool,
    },
    /// The installer's step after installing the service (grants the logon right, sets the
    /// service's SID type, says when the account needs its password).
    #[command(hide = true)]
    Installed,
    /// The installer's step that puts the version it installed in charge, without a stop: the
    /// running engine hands over to it. Exit 1 when it can't take over: the installer then undoes
    /// the upgrade.
    #[command(hide = true)]
    Upgraded {
        /// How long the new version may take to be ready: it migrates the database first.
        #[arg(long, value_name = "DURATION", default_value = "10m", value_parser = parse_duration)]
        timeout: std::time::Duration,
    },
}

#[derive(Subcommand)]
enum CertAction {
    /// A new key and a certificate signing request (CSR) for the hospital's CA: writes OUT.key
    /// (private, never overwritten) and OUT.csr, and says what to send, what comes back and
    /// where it goes.
    Request {
        /// Where to write, without the extension: `tls/mllp` writes tls/mllp.key and tls/mllp.csr.
        out: PathBuf,
        /// A DNS name or IP address senders connect to (repeat for several; the first DNS name
        /// is the CN).
        #[arg(long = "name", required = true)]
        names: Vec<String>,
        /// The rest of the subject, as the CA wants it: "O=General Hospital, OU=Interfaces, C=US".
        #[arg(long, default_value = "")]
        subject: String,
        /// The key: rsa (2048, what every CA takes) or ecdsa (P-256).
        #[arg(long, value_enum, default_value_t = KeyKind::Rsa)]
        key: KeyKind,
    },
    /// What a certificate file or a `certificates:` entry holds: subject, names, issuer, the
    /// chain's order and completeness, days left, and whether the key is the certificate's.
    /// Exits 1 when the engine or senders would refuse it.
    Show {
        /// A PEM file, or the name of a `certificates:` entry in resources.yaml.
        target: String,
        /// The key to check (default: the .key file beside a .pem, or the entry's key).
        #[arg(long)]
        key: Option<PathBuf>,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
    /// A self-signed certificate and its key, for a lab or a test: writes OUT.pem and OUT.key and
    /// prints the resources.yaml entry. Senders must be given OUT.pem to trust. Production
    /// certificates come from the hospital's CA.
    SelfSigned {
        /// Where to write, without the extension: `tls/engine` writes tls/engine.pem and tls/engine.key.
        out: PathBuf,
        /// A DNS name or IP address senders connect to (repeat for several).
        #[arg(long = "name", required = true)]
        names: Vec<String>,
        /// How long it is valid, in whole days.
        #[arg(long, value_name = "DURATION", default_value = "365d", value_parser = parse_duration)]
        valid_for: std::time::Duration,
    },
}

#[derive(Subcommand)]
enum ReportWhat {
    /// The hangs this server's engine had: when (the hangs folder's history), what it was doing
    /// (the stall detector's newest reports), the version and system, and the engine's last log
    /// lines (`journalctl -u ductus`; on Windows `service.log` and the engine's log). Written to a
    /// plain text file in this folder for you to read first: no message's content is in it (the
    /// engine's log never holds any), but it names interfaces, destinations and hosts. Dumps of
    /// hung processes (Windows) are listed, not included: send one only if we ask.
    Hang {
        /// The hangs folder. Default: `DUCTUS_HANGS`, else `/var/lib/ductus/hangs` (Linux) or
        /// `%ProgramData%\Ductus\logs\hangs` (Windows), where the service keeps it.
        #[arg(long)]
        from: Option<PathBuf>,
        /// The file to write. Default: `ductus-hang-report-<time>.txt` in this folder.
        #[arg(long)]
        out: Option<PathBuf>,
        /// Log lines to include, the newest (default 400).
        #[arg(long, default_value_t = 400)]
        lines: usize,
    },
}

#[derive(Subcommand)]
enum ArchiveAction {
    /// Queue archived messages again as new messages: an interface's, received in a period, maybe
    /// one key, control id, type or status; into that interface (or --to-interface) for its
    /// destinations (or --destination), through their code as deployed now. For messages past the
    /// hot window: a receiver lost them, a new destination needs the history. Each is a new
    /// message (new id, at the back of its lane, never deduplicated) whose page says where it came
    /// from. Prints what would go first; --dry-run stops there. Messages still in the hot store
    /// are skipped (`ductus resend` those). At most 100,000 a replay. The official build; in
    /// production its license needs `replay`. Through the running engine's REST API (operator,
    /// with `payloads`).
    Replay {
        /// The archived messages' interface.
        interface: String,
        /// Received on or after: a date (`2026-03-01`, midnight UTC) or a time (RFC 3339).
        #[arg(long)]
        from: String,
        /// Received before: a date or a time, as `--from`.
        #[arg(long)]
        to: String,
        /// Only this ordering key's messages (the MRN, for HL7 by default).
        #[arg(long)]
        key: Option<String>,
        /// Only this MSH-10.
        #[arg(long)]
        control_id: Option<String>,
        /// Only this MSH-9 type (`ADT^A08`; `*` matches any run of characters: `ADT^*`).
        #[arg(long = "type", value_name = "TYPE")]
        message_type: Option<String>,
        /// Only messages archived with this status: sent, filtered or quarantined.
        #[arg(long)]
        status: Option<String>,
        /// Queue them into this interface instead (its code and destinations).
        #[arg(long)]
        to_interface: Option<String>,
        /// Only to this destination (repeat it for more). Default: all of the interface's.
        #[arg(long = "destination", value_name = "DESTINATION")]
        destinations: Vec<String>,
        /// Leave out messages a replay queued before (by default they go again, counted).
        #[arg(long)]
        skip_replayed: bool,
        /// Print what would go and queue nothing.
        #[arg(long)]
        dry_run: bool,
        /// Why (kept in the audit log). Required to queue.
        #[arg(long)]
        reason: Option<String>,
        #[command(flatten)]
        api: ApiArgs,
    },
}

#[derive(Subcommand)]
enum AlertsAction {
    /// Send a test notification to a channel now, from ductus.yaml in this environment.
    Test {
        /// A channel's name under `alerts.channels` in ductus.yaml.
        channel: String,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
}

/// What `ductus release` takes to make one.
#[derive(clap::Args)]
struct ReleaseArgs {
    /// Why: a sentence the release carries, shown wherever it goes (`-m "lab feed: new OBX mapping"`).
    #[arg(short = 'm', long = "reason", value_name = "REASON")]
    reason: Option<String>,
    /// Carry files that aren't committed as they are in the folder (changed, added, new and not
    /// ignored; deleted ones left out), instead of refusing. The release lists them, and every
    /// check of it says so: for trying a release out, not for production.
    #[arg(long)]
    uncommitted: bool,
    /// The release this one replaces, by its whole id or its file: recorded, so a deploy can tell
    /// whose work it would undo when the project isn't in git (in git, the commit's history says).
    #[arg(long, value_name = "RELEASE")]
    over: Option<String>,
    /// The branch to record when HEAD is detached (CI checking out a tag or a pull request; on
    /// GitHub Actions `--branch "$GITHUB_REF_NAME"`). An engine with DUCTUS_DEPLOY_BRANCHES
    /// refuses releases made on other branches. When HEAD is on a branch, it's that one (another
    /// name here is refused).
    #[arg(long, value_name = "NAME")]
    branch: Option<String>,
    /// Make it without running the tests; the release says they weren't run, and `ductus release
    /// check` then runs every interface's.
    #[arg(long)]
    no_tests: bool,
    /// Where to write it: a folder (made when missing if it ends with `/`), or the file's path
    /// (default `.ductus/releases/` in the project).
    #[arg(long, value_name = "PATH")]
    out: Option<PathBuf>,
    /// One JSON document: the manifest, with the file written, its size and how long it took.
    #[arg(long)]
    json: bool,
    /// The project folder: the one with `interfaces/` and ductus.yaml.
    #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
    root: PathBuf,
    /// The environment the tests run in and interface.yaml is read in (the release itself is the
    /// same for every environment).
    #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
    env: String,
}

#[derive(Subcommand)]
enum ReleaseAction {
    /// The gate: check a release against an environment before deploying it, changing nothing.
    /// Unpacks it into a temporary folder (removed after), checks its files against its id, then
    /// runs `ductus validate` for the environment against its database (reading only) and the
    /// tests of the interfaces whose code differs from what runs there, each as a child process.
    /// Exits 1 on any problem. A read-only login is enough (`pg_read_all_data`).
    Check {
        /// The release's file (`ductus release` printed it).
        bundle: PathBuf,
        /// The environment to check it for: its values, secrets (DUCTUS_SECRET_KEY) and database.
        #[arg(long, env = "DUCTUS_ENV")]
        env: String,
        /// Run every interface's tests, not only those of what the release changes.
        #[arg(long)]
        all_tests: bool,
        /// The environment's database (read-only): what runs there now, and validate's checks
        /// against it. Without it every test runs and validate checks without a database (said).
        #[arg(long, env = "DUCTUS_DATABASE_URL", hide_env_values = true)]
        database_url: Option<String>,
        /// One JSON document instead of the report.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum NewCommand {
    /// A working interface (config, code, a test and a sample message) that passes
    /// `ductus test` and `ductus validate` as generated. MLLP and HTTP get the next free port
    /// from the ranges in ductus.yaml (default 6661-6699 and 8080-8099).
    Interface {
        /// Folder name and interface name, e.g. adt-to-lab.
        name: String,
        /// Where its messages come from.
        #[arg(long, value_enum, default_value = "mllp")]
        source: new::SourceKind,
        /// Default: hl7 (json for http and schedule).
        #[arg(long, value_enum)]
        format: Option<new::FormatKind>,
        /// Listen on this port instead of the next free one.
        #[arg(long)]
        port: Option<u16>,
        /// SFTP server from resources.yaml (needed when there are several).
        #[arg(long)]
        server: Option<String>,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
    },
}

#[derive(Subcommand)]
enum BenchFace {
    /// Put saved runs of `ductus bench --json` side by side (two machines, two instance types, a
    /// database near and far, two versions): each number is its run's median, matched by
    /// scenario and number, and with two runs the last column is the second's over the first's
    /// where their ranges don't overlap (`≈` where they do: within one run's own spread).
    Compare {
        /// Two or more files, each saved with `ductus bench --json > name.json`; each column is
        /// headed by its file's name.
        #[arg(required = true, num_args = 2.., value_name = "FILE")]
        files: Vec<PathBuf>,
    },
    /// Run one interface's real code on its fixtures in a loop, on as many threads as the engine
    /// would give it, with its databases and APIs mocked at a set latency, and say what it does on
    /// this machine: messages a second, each message's time (p50/p95/p99), what each destination
    /// decided, and each lookup per message. Nothing is connected, stored or sent, and no
    /// database is needed. Mocked lookups answer no rows unless given some (`--rows`): code that
    /// takes another path then (a quarantine, say) is counted and said. With `--real`, the
    /// environment's own databases and APIs answer instead (never production's). A respond-mode
    /// HTTP interface is run on requests (each fixture a body, or a `*.request.json`), its
    /// answers counted by HTTP status.
    Interface {
        /// The interface: its name, or a file or folder inside its folder.
        interface: String,
        /// A file to run instead of its `fixtures/` (repeat for more), split into records as its
        /// source would (`split: records`).
        #[arg(long = "file", value_name = "FILE")]
        files: Vec<PathBuf>,
        /// Threads, each with its own JavaScript engine. Default: what the engine gives it (one in
        /// the shared pool or without an ordering key; `workers` when dedicated, up to its lanes).
        #[arg(long, value_parser = clap::value_parser!(u64).range(1..=256))]
        threads: Option<u64>,
        /// How long to measure for, after a second's warm-up, in whole seconds from `1s` to `10m`.
        #[arg(long = "for", value_name = "DURATION", default_value = "5s", value_parser = bench_duration)]
        duration: std::time::Duration,
        /// Run this many messages (after the warm-up) instead of for `--for`.
        #[arg(long, conflicts_with = "duration", value_parser = clap::value_parser!(u64).range(1..))]
        count: Option<u64>,
        /// A lookup's latency, by kind (`db`, `api`, `fetch`) or by resources.yaml name, which
        /// wins over its kind: `--mock db=5ms --mock empi=120ms`. Default: `db=5ms`, `api=40ms`,
        /// `fetch=40ms`.
        #[arg(long, value_name = "KIND|NAME=LATENCY")]
        mock: Vec<String>,
        /// What a mocked resource answers, from a JSON file: a database's rows (an array of
        /// objects), or an API's body: `--rows provider_db=rows.json`. Default: no rows; `{}`.
        #[arg(long, value_name = "NAME=FILE")]
        rows: Vec<String>,
        /// Use the environment's real databases and APIs (resources.yaml for `--env`) instead of
        /// mocks, as the engine would: its reads and its writes are made, at the rate the code
        /// runs, so a test environment's systems get the load. For when the mocks' latency is a
        /// guess and the real one matters. Refused for a production environment (`prod`,
        /// `production`, `prd`, `live`, and `prod-…`). Asks first, naming the environment;
        /// `--yes` to run without asking (a script). Default: mocks.
        #[arg(long, conflicts_with_all = ["mock", "rows"])]
        real: bool,
        /// With `--real`: don't ask first.
        #[arg(long, requires = "real")]
        yes: bool,
        /// The interface's busiest rate, messages a second: the report says what share of what
        /// it does here that is, and when it's more, the threads and config it would take.
        /// Default: 150 (a busy feed's peak), said as such.
        #[arg(long, value_name = "PER_SECOND", value_parser = clap::value_parser!(u64).range(1..))]
        peak: Option<u64>,
        /// As JSON: the machine, the mocks, every number and the verdict's sentences.
        #[arg(long)]
        json: bool,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment whose variables and secrets the code reads (and with `--real`, whose
        /// databases and APIs answer).
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
}

#[derive(Subcommand)]
enum OwnersAction {
    /// Change an owner in interface.yaml files and resources.yaml (someone left, or work is split
    /// up): only the `owner:` values change, comments and layout stay. To split, run it per group
    /// with --interface and --resource.
    Reassign {
        /// The current owner (ignores case).
        #[arg(long)]
        from: String,
        /// The new owner.
        #[arg(long)]
        to: String,
        /// Only these interfaces (repeat for several). With neither this nor --resource,
        /// everything of `--from` moves.
        #[arg(long)]
        interface: Vec<String>,
        /// Only these resources.yaml entries (repeat for several).
        #[arg(long)]
        resource: Vec<String>,
        /// Show what would change without writing.
        #[arg(long)]
        dry_run: bool,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
}

#[derive(clap::Args)]
struct ApiArgs {
    /// The engine's REST API.
    #[arg(long, env = "DUCTUS_API_URL", default_value = "http://127.0.0.1:7700")]
    api: String,
    /// An operator token (`ductus token create <name> --role operator`).
    #[arg(long, env = "DUCTUS_API_TOKEN", hide_env_values = true)]
    token: Option<String>,
}

#[derive(Subcommand)]
enum RetentionAction {
    /// Apply an interface's shorter retention, and its archive's shorter windows (1.3.3): they
    /// delete the messages past them (operator token).
    Confirm {
        /// The interface whose shorter retention or archive windows to apply.
        interface: String,
    },
}

#[derive(Subcommand)]
enum AuditAction {
    /// Print the log as one JSON object per line, oldest first (for a SIEM or an auditor). The
    /// export is itself logged.
    Export {
        /// From this day (`2026-01-31`, UTC) or time (`2026-01-31T08:00:00Z`).
        #[arg(long)]
        since: Option<String>,
        /// Until this day or time (exclusive).
        #[arg(long)]
        until: Option<String>,
        /// A user's or token's name.
        #[arg(long)]
        actor: Option<String>,
        /// Actions (`message.dismiss`) or groups (`message`, `user`, `session`), by commas:
        /// `retention,archive` is what was deleted, moved and replayed.
        #[arg(long)]
        action: Option<String>,
        /// Only what concerns this interface, partitions dropped with its messages in them too.
        #[arg(long)]
        interface: Option<String>,
        /// A message id.
        #[arg(long)]
        message: Option<i64>,
    },
}

#[derive(Subcommand)]
enum LicenseAction {
    /// Show the license (what `ductus license` alone does): the edition, whose license it is,
    /// what it grants, when it ends, and what to do when someone should act.
    Show {
        /// Print it as JSON (what `GET /api/v1/license` answers), for scripts and monitoring.
        #[arg(long)]
        json: bool,
    },
    /// Install a license file (as received: its signature covers what it grants). In force at
    /// once for every engine on the database, recorded in the audit log (`license.install`).
    /// Refused, saying why, when this build doesn't accept it (the community edition takes none;
    /// a damaged, unsigned or ended file is refused).
    Install {
        /// The license file, e.g. `mercy-health.ductus-license`.
        file: PathBuf,
    },
}

#[derive(Subcommand)]
enum TokenAction {
    /// Create a token and print it (only this once: it's stored as a hash).
    Create {
        /// Who or what uses it, e.g. `ci` or `monitoring`.
        name: String,
        /// viewer, operator or admin.
        #[arg(long, default_value = "viewer")]
        role: String,
        /// Beyond the role: `payloads` (read message payloads), `audit`. Repeat for both.
        #[arg(long = "permission")]
        permissions: Vec<String>,
    },
    /// List tokens (never their secrets).
    List {
        /// Include revoked tokens.
        #[arg(long)]
        revoked: bool,
    },
    /// Revoke a token: it stops working at once.
    Revoke {
        /// The token's name, as `ductus token list` shows it.
        name: String,
    },
}

#[derive(Subcommand)]
enum UserAction {
    /// Make an account. The password is asked for twice (or read from stdin with --password-stdin).
    Create {
        /// The name they sign in with.
        username: String,
        /// viewer, operator or admin.
        #[arg(long, default_value = "viewer")]
        role: String,
        /// Their name as others see it (in the web UI and the audit log).
        #[arg(long)]
        display_name: Option<String>,
        /// Their email address: how owner texts (`about.owner`) and alerts reach them.
        #[arg(long)]
        email: Option<String>,
        /// Beyond the role: `payloads`, `audit`. Repeat for both.
        #[arg(long = "permission")]
        permissions: Vec<String>,
        /// Read the password from stdin (one line) instead of asking.
        #[arg(long)]
        password_stdin: bool,
        /// The person must choose their own password at their first sign-in.
        #[arg(long)]
        must_change: bool,
    },
    /// List users.
    List,
    /// Change a user's role and permissions (all of them are set to what is given).
    Set {
        /// The account's sign-in name.
        username: String,
        /// The new role: viewer, operator or admin (none given: leave it).
        #[arg(long)]
        role: Option<String>,
        /// The permissions the user has afterwards (none given: leave them as they are).
        #[arg(long = "permission")]
        permissions: Vec<String>,
    },
    /// Give a user a new temporary password (they must change it at their next sign-in).
    Password {
        /// The account's sign-in name.
        username: String,
        /// Read the password from stdin (one line) instead of asking.
        #[arg(long)]
        password_stdin: bool,
    },
    /// Stop a user signing in; their sessions and tokens stop at once.
    Disable {
        /// The account's sign-in name.
        username: String,
    },
    /// Let a disabled user sign in again.
    Enable {
        /// The account's sign-in name.
        username: String,
    },
    /// Let a user locked out by wrong passwords try again.
    Unlock {
        /// The account's sign-in name.
        username: String,
    },
    /// Remove a user's second factor (a lost phone, no recovery codes left): their next sign-in
    /// asks for the password only, and where `auth.second_factor` is `required`, leads them to
    /// set it up again. How the last admin gets back in; others can also be reset on the Users
    /// page. Their sessions stay.
    ResetSecondFactor {
        /// The account's sign-in name.
        username: String,
    },
}

#[derive(Subcommand)]
enum SecretAction {
    /// Print a new random key to put in DUCTUS_SECRET_KEY (keep it out of Git).
    Init,
    /// Create or update a secret. The value is read from stdin if not given.
    Set {
        /// The secret's name, as config files use it: `${secret:NAME}`.
        name: String,
        /// The value (read from stdin when not given, which keeps it out of the shell's history).
        value: Option<String>,
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
    /// List secret names (never values).
    List {
        /// The project folder: the one with `interfaces/` and ductus.yaml.
        #[arg(long, env = "DUCTUS_PROJECT", default_value = ".")]
        root: PathBuf,
        /// The environment: `${NAME}` values come from environments/<env>.yaml, `${secret:NAME}` from secrets/<env>.json.
        #[arg(long, env = "DUCTUS_ENV", default_value = "dev")]
        env: String,
    },
}

fn action_args(action: SecretAction) -> project::SecretCommand {
    match action {
        SecretAction::Init => project::SecretCommand::Init,
        SecretAction::Set { name, value, root, env } => project::SecretCommand::Set { name, value, root, env },
        SecretAction::List { root, env } => project::SecretCommand::List { root, env },
    }
}

/// Let a report piped into `head` or `grep -q` end quietly when the reader stops, like other
/// Unix tools, instead of panicking on the next print. Rust ignores SIGPIPE so that a closed
/// socket is an error rather than death; that's what the engine needs, so this is only for
/// commands that print a report, never `run`, `gen` or `sink`.
fn quiet_on_closed_pipe() {
    #[cfg(unix)]
    // SAFETY: called at startup, before any other thread exists; SIG_DFL is always valid.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
    }
}

fn parse_duration(text: &str) -> Result<std::time::Duration> {
    ductus_core::config::parse_duration(text)
}

/// `bench --for`: whole seconds, `1s` to `10m`.
fn bench_duration(text: &str) -> Result<std::time::Duration> {
    let d = parse_duration(text)?;
    if d.subsec_nanos() != 0 || !(1..=600).contains(&d.as_secs()) {
        anyhow::bail!("whole seconds from 1s to 10m (got `{text}`)");
    }
    Ok(d)
}

/// For commands that report problems themselves: exit 1 when they found any.
fn exit_on_failure(result: Result<bool>) -> Result<()> {
    if !result? {
        std::process::exit(1);
    }
    Ok(())
}

/// A start the engine refused (another engine runs its interfaces, or it hung too often):
/// the reason, then exit 3 (or 4), which the systemd unit doesn't restart (a person has to act).
fn exit_if_refused(result: Result<()>) -> Result<()> {
    if let Err(e) = &result
        && let Some(refused) = e.downcast_ref::<ductus_runtime::ownership::Refused>()
    {
        eprintln!("error: {refused}");
        std::process::exit(ductus_runtime::ownership::REFUSED_EXIT);
    }
    // Ended for hanging too often (1.2.10): exit 4, which the unit doesn't restart either.
    if let Err(e) = &result
        && let Some(hung) = e.downcast_ref::<ductus_runtime::hangs::HungTooOften>()
    {
        tracing::error!("{hung}");
        eprintln!("error: {hung}");
        std::process::exit(ductus_runtime::hangs::HUNG_EXIT);
    }
    result
}

/// The `ductus` command: what the binary runs. The official build's binary (`ductus-enterprise`)
/// is this same function, run after it registers its own implementations
/// (`ductus_runtime::extensions::install`); nothing else differs.
pub fn main() -> Result<()> {
    if let Some(file) = envfile::requested() {
        envfile::load(&file)?;
    }
    let cli = Cli::parse();
    if let Command::Run(args) = &cli.command
        && args.service
    {
        #[cfg(windows)]
        std::process::exit(service::run(args.clone())?);
        #[cfg(not(windows))]
        anyhow::bail!("--service is for the Windows service; systemd runs `ductus run` itself");
    }
    if !matches!(cli.command, Command::Run(_) | Command::Dev { .. } | Command::Gen { .. } | Command::Sink { .. }) {
        quiet_on_closed_pipe();
    }
    // Its threads have the stack an engine needs (`ductus_runtime::THREAD_STACK`).
    ductus_runtime::runtime()?.block_on(run(cli))
}

#[cfg(windows)]
async fn service_command(action: ServiceAction) -> Result<()> {
    match action {
        ServiceAction::Account { name: None, .. } => service::account::show(),
        ServiceAction::Account { name: Some(name), password_stdin, start } => {
            service::account::change(&name, password_stdin, start)
        }
        ServiceAction::Installed => service::account::installed(),
        ServiceAction::Upgraded { timeout } => service::upgrade::upgraded(timeout).await,
    }
}

#[cfg(not(windows))]
async fn service_command(_: ServiceAction) -> Result<()> {
    anyhow::bail!("`ductus service` is for the Windows service; on Linux systemd runs the engine (`systemctl`)")
}

async fn run(cli: Cli) -> Result<()> {
    // The engine's log is its output (`run`, `dev`: stdout, where journald, Docker and the
    // guides' `> run.log` take it). Every other command's stdout is its result, which scripts
    // capture (`TOKEN=$(ductus token create …)`): their log lines go to stderr, or a slow
    // database's warning would be read as the token.
    let engine = matches!(cli.command, Command::Run(_) | Command::Dev { .. });
    let (writer, terminal) = if engine {
        (BoxMakeWriter::new(std::io::stdout), std::io::IsTerminal::is_terminal(&std::io::stdout()))
    } else {
        (BoxMakeWriter::new(std::io::stderr), std::io::IsTerminal::is_terminal(&std::io::stderr()))
    };
    let filter = tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        // Doctor's report says what failed; the TLS verifier would log each failure again.
        if matches!(cli.command, Command::Doctor { .. }) {
            "warn,rustls_platform_verifier=off,tiberius=error".into()
        } else if matches!(
            cli.command,
            Command::Upgrade { .. } | Command::Replay { .. } | Command::Release { .. } | Command::Bench { .. }
        ) {
            // Their reports say what went wrong, and `--json` (or `--emit`'s lines) must be the
            // only thing on stdout. The bench's engines log nothing: its report says what failed.
            "off".into()
        } else {
            // A certificate the platform verifier refuses is logged by it at ERROR every time,
            // and said again where it matters (a delivery's error, a check's result): the
            // engine checks certificates every few hours, private CAs included. tiberius warns
            // at every new connection with trust_server_certificate (the start says it once).
            // Interface code's `console` lines: the environment's `console:` decides.
            "info,sqlx=warn,rustls_platform_verifier=off,tiberius=error,script=debug".into()
        }
    });
    if matches!(cli.command, Command::Bench { face: None, budget: true, .. }) {
        // The budget counts the engine's statements from sqlx's own events, beside the log and
        // whatever its filter says (bench/budget.rs): only for this command, so no engine pays it.
        use tracing_subscriber::Layer;
        use tracing_subscriber::layer::SubscriberExt;
        use tracing_subscriber::util::SubscriberInitExt;
        tracing_subscriber::registry()
            .with(tracing_subscriber::fmt::layer().with_writer(writer).with_ansi(terminal).with_filter(filter))
            .with(bench::budget::layer())
            .init();
    } else if matches!(cli.command, Command::Isolate { .. }) {
        // The engine relays each line into its own log, which says the time.
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_ansi(false)
            .without_time()
            .with_env_filter(filter)
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_writer(writer)
            // Plain text when logging to a file or pipe (no color codes in log files).
            .with_ansi(terminal)
            .with_env_filter(filter)
            .init();
    }

    match cli.command {
        Command::Run(args) if args.standby => {
            // Only the first start takes the handover's descriptor (`DUCTUS_TAKEOVER`): a later
            // one would read a closed descriptor, or another file's by then.
            let first = std::cell::Cell::new(true);
            let make = || {
                let mut args = args.clone();
                if !first.replace(false) {
                    args.takeover = None;
                }
                args.parts()
            };
            exit_if_refused(ductus_runtime::standby::standby(make).await)
        }
        Command::Run(args) => {
            let (root, database_url, options) = args.parts()?;
            exit_if_refused(ductus_runtime::run(&root, &database_url, options).await)
        }
        Command::Dev {
            root,
            threads,
            env,
            api_listen,
            stop_timeout,
            port,
            reset,
            yes,
            database_only,
            inspect,
            inspect_address,
        } => {
            // Before Postgres starts: a wrong name or a port in use is said at once.
            let inspect = dev::inspect(&root, &env, &inspect, &inspect_address)?;
            let defaults = ductus_runtime::EngineOptions::default();
            let engine = ductus_runtime::EngineOptions {
                pool_threads: threads.unwrap_or(defaults.pool_threads),
                env,
                api_listen,
                stop_timeout,
                inspect,
                ..defaults
            };
            dev::run(dev::Options { root, engine, port, reset, yes, database_only }).await
        }
        Command::Test { root, interface, filter, test, timeout, list, inspect, json, env, read_only } => {
            if timeout.is_zero() {
                anyhow::bail!("`--timeout` must be above 0 (every test would be stopped at once): e.g. 500ms");
            }
            let inspect = inspect.as_deref().map(ductus_runtime::inspect::address).transpose()?;
            if inspect.is_some() && list {
                anyhow::bail!("`--list` runs nothing to debug: leave out `--inspect`, or `--list`");
            }
            if inspect.is_some() && interface.len() > 1 {
                anyhow::bail!("a debugger attaches to one interface's tests at a time: give one `--interface`");
            }
            let options = project::TestOptions {
                interface: &interface,
                filter: filter.as_deref(),
                names: &test,
                list,
                json,
                read_only,
                inspect,
                timeout,
            };
            exit_on_failure(project::test(&root, &env, options).await)
        }
        Command::Try {
            interface,
            file,
            fixture,
            message,
            from,
            destination,
            token,
            database_url,
            root,
            env,
            inspect,
            json,
        } => {
            let inspect = inspect.as_deref().map(ductus_runtime::inspect::address).transpose()?;
            let source = match (file, fixture, message) {
                (Some(file), _, _) => trying::Source::File(file),
                (_, Some(fixture), _) => trying::Source::Fixture(fixture),
                (_, _, Some(id)) => trying::Source::Stored { id, api: from.map(|url| (url, token)), database_url },
                _ => anyhow::bail!("give the message: a file, `--fixture NAME`, or `--message ID`"),
            };
            trying::run(trying::Args { root, env, interface, source, destination, json, inspect }).await
        }
        Command::History { interface, source, destination, all, limit, before, json, database_url, root, env } => {
            let part = match (source, destination) {
                (true, _) => Some(ductus_runtime::history::Part::Source),
                (false, Some(name)) => Some(ductus_runtime::history::Part::Destination(name)),
                (false, None) => None,
            };
            history::run(history::Args { root, env, interface, database_url, all, limit, before, json, part }).await
        }
        Command::Validate { root, env, database_url, json, read_only } => {
            exit_on_failure(project::validate(&root, &env, database_url, read_only, json).await)
        }
        Command::Release {
            action: Some(ReleaseAction::Check { bundle, env, all_tests, database_url, json }), ..
        } => exit_on_failure(release::check(release::Check { bundle, env, all_tests, database_url, json }).await),
        Command::Deploy {
            release,
            to,
            token,
            from,
            from_token,
            rollback,
            reason,
            force,
            all_tests,
            in_place_only,
            interfaces,
            as_of,
            at,
            scheduled,
            cancel,
            json,
            timeout,
        } => {
            if scheduled {
                return exit_on_failure(deploy::scheduled(&to, token, json).await);
            }
            if let Some(id) = cancel {
                return exit_on_failure(deploy::cancel(&to, token, id, json).await);
            }
            let as_of = as_of.as_deref().map(deploy::moment).transpose()?;
            let at = at.as_deref().map(deploy::ahead).transpose()?;
            let d = deploy::Deploy {
                release,
                to,
                token,
                from,
                from_token,
                rollback,
                reason,
                force,
                all_tests,
                in_place_only,
                interfaces,
                as_of,
                at,
                json,
                timeout,
            };
            exit_on_failure(deploy::run(d).await)
        }
        Command::Release { action: None, make } => {
            let ReleaseArgs { reason, uncommitted, over, branch, no_tests, out, json, root, env } = make;
            release::make(release::Make { root, env, reason, uncommitted, over, branch, no_tests, out, json }).await
        }
        Command::Upgrade { check: _, json, root, env, database_url, replay } => {
            let options =
                upgrade::Options { root, env, database_url: tools::database_url(database_url)?, json, replay };
            exit_on_failure(upgrade::check(options).await)
        }
        Command::Replay {
            root,
            env,
            database_url,
            since,
            until,
            interface,
            limit,
            against,
            baseline,
            report,
            json,
            hide_values,
            emit,
        } => {
            let database_url = tools::database_url(database_url)?;
            if emit {
                let (from, to) = replay::period(&since, until.as_deref())?;
                let archive = std::env::var_os(ductus_runtime::replay::ARCHIVE_ENV).map(PathBuf::from);
                let options = ductus_runtime::replay::Options {
                    root,
                    env,
                    database_url,
                    from,
                    to,
                    interfaces: interface,
                    limit,
                    archive,
                };
                return replay::emit(options).await;
            }
            let options = replay::Options {
                root,
                env,
                database_url,
                since,
                until,
                interfaces: interface,
                limit,
                against,
                baseline,
                report,
                json,
                hide_values,
            };
            exit_on_failure(replay::run(options).await)
        }
        Command::Handover { control, timeout, with_environment, reason } => {
            use ductus_runtime::handover;
            let path = control.unwrap_or_else(handover::default_control);
            #[cfg(windows)]
            anyhow::ensure!(
                !with_environment,
                "`--with-environment` is systemd's: the Windows service's new engine reads ductus.env itself"
            );
            let environment = with_environment.then(|| {
                std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?))).collect()
            });
            let asked = handover::Asked::here(reason);
            let request =
                handover::Request { timeout_secs: timeout.as_secs(), environment, asked, ..Default::default() };
            let done = handover::ask(&path, &request, |line| println!("{line}")).await?;
            if !done.ok {
                eprintln!("error: {}", done.text);
                std::process::exit(1);
            }
            println!("{}", done.text);
            Ok(())
        }
        Command::Reload { control, api, token, reason, in_place_only, with_environment, timeout, json } => {
            let r = reload::Reload { control, api, token, reason, in_place_only, with_environment, json, timeout };
            if !reload::run(r).await? {
                std::process::exit(1);
            }
            Ok(())
        }
        Command::Init { dir } => init::project(&dir).await,
        Command::New { what: NewCommand::Interface { name, source, format, port, server, root } } => {
            new::interface(new::NewInterface { root, name, source, format, port, server })
        }
        Command::Ports { root, env } => exit_on_failure(project::ports(&root, &env)),
        Command::Assets { name, kind, unused, json, limit, root, env } => {
            let wanted = project::AssetsWanted { name, kind, unused, json, limit: project::Limit(limit) };
            exit_on_failure(project::assets(&root, &env, &wanted))
        }
        Command::Find { words, group, json, limit, root, env } => {
            let wanted = project::FindWanted { words: words.join(" "), group, json, limit: project::Limit(limit) };
            exit_on_failure(project::find(&root, &env, &wanted))
        }
        Command::Impact { vendor, application, host, resolve, limit, root, env } => {
            use ductus_core::impact::Query;
            let query = match (vendor, application, host) {
                (Some(v), _, _) => Query::Vendor(v),
                (_, Some(a), _) => Query::Application(a),
                (_, _, Some(h)) => Query::Host(ductus_core::about::HostQuery::parse(&h)?),
                _ => unreachable!("clap requires one"),
            };
            exit_on_failure(project::impact(&root, &env, query, resolve, project::Limit(limit)).await)
        }
        Command::Doctor { interface, timeout, report, root, env, database_url } => {
            let options = doctor::Options {
                root,
                env,
                database_url: tools::database_url(database_url)?,
                interfaces: interface,
                timeout,
                report,
            };
            exit_on_failure(doctor::run(options).await)
        }
        Command::Docs { missing, json, limit, root, env } => {
            exit_on_failure(project::docs(&root, &env, missing, json, project::Limit(limit)))
        }
        Command::Owners { action: None, check, limit, root, env, database_url } => {
            exit_on_failure(owners::report(&root, &env, database_url, check, project::Limit(limit)).await)
        }
        Command::Owners {
            action: Some(OwnersAction::Reassign { from, to, interface, resource, dry_run, root, env }),
            ..
        } => exit_on_failure(owners::reassign(&root, &env, &from, &to, &interface, &resource, dry_run)),
        Command::User { action, database_url, root } => {
            let command = match action {
                UserAction::Create {
                    username,
                    role,
                    display_name,
                    email,
                    permissions,
                    password_stdin,
                    must_change,
                } => admin::UserCommand::Create {
                    username,
                    role,
                    display_name,
                    email,
                    permissions,
                    password_stdin,
                    must_change,
                },
                UserAction::List => admin::UserCommand::List,
                UserAction::Set { username, role, permissions } => {
                    admin::UserCommand::Set { username, role, permissions }
                }
                UserAction::Password { username, password_stdin } => {
                    admin::UserCommand::Password { username, password_stdin }
                }
                UserAction::Disable { username } => admin::UserCommand::Disable { username, disabled: true },
                UserAction::Enable { username } => admin::UserCommand::Disable { username, disabled: false },
                UserAction::Unlock { username } => admin::UserCommand::Unlock { username },
                UserAction::ResetSecondFactor { username } => admin::UserCommand::ResetSecondFactor { username },
            };
            admin::user(&tools::database_url(database_url)?, &root, command).await
        }
        Command::License { action, database_url } => {
            let action = match action.unwrap_or(LicenseAction::Show { json: false }) {
                LicenseAction::Show { json } => admin::LicenseCommand::Show { json },
                LicenseAction::Install { file } => admin::LicenseCommand::Install { file },
            };
            admin::license(&tools::database_url(database_url)?, action).await
        }
        Command::Token { action, database_url } => {
            let command = match action {
                TokenAction::Create { name, role, permissions } => {
                    admin::TokenCommand::Create { name, role, permissions }
                }
                TokenAction::List { revoked } => admin::TokenCommand::List { revoked },
                TokenAction::Revoke { name } => admin::TokenCommand::Revoke { name },
            };
            admin::token(&tools::database_url(database_url)?, command).await
        }
        Command::Audit {
            action: AuditAction::Export { since, until, actor, action, interface, message },
            database_url,
        } => {
            let export = admin::AuditExport { since, until, actor, action, interface, message };
            admin::audit_export(&tools::database_url(database_url)?, export).await
        }
        Command::Export { out, leave_messages, unsealed, database_url } => {
            let options = moving::ExportOptions { out, leave_messages, unsealed };
            moving::export(&tools::database_url(database_url)?, options).await
        }
        Command::Import { file, check, database_url } => {
            let url = if check { None } else { Some(tools::database_url(database_url)?) };
            moving::import(url.as_deref(), &file, check).await
        }
        Command::Isolate { root, env, interface } => ductus_runtime::child::serve(&root, &env, &interface).await,
        Command::Drain { stop, wait, api } => admin::drain(admin::Remote::new(&api.api, api.token)?, stop, wait).await,
        Command::Resume { interface: None, api, .. } => admin::resume(admin::Remote::new(&api.api, api.token)?).await,
        Command::Resume { interface: Some(interface), link: true, api, .. } => {
            admin::resume_link(admin::Remote::new(&api.api, api.token)?, &interface).await
        }
        Command::Resume { interface: Some(interface), destination, key: Some(key), api, .. } => {
            admin::resume_key(admin::Remote::new(&api.api, api.token)?, &interface, destination.as_deref(), &key).await
        }
        Command::Resume { interface: Some(interface), destination, api, .. } => {
            admin::unpause(admin::Remote::new(&api.api, api.token)?, &interface, destination.as_deref()).await
        }
        Command::Resend { interface, destination, since, until, missing, all, key, dry_run, reason, api, .. } => {
            let remote = admin::Remote::new(&api.api, api.token)?;
            let which = match (missing, all) {
                (true, _) => "missing",
                (_, true) => "all",
                _ => "quarantined",
            };
            let (since, until) = replay::period(&since, until.as_deref())?;
            let resend =
                admin::PeriodResend { since, until, which, key: key.as_deref(), dry_run, reason: reason.as_deref() };
            admin::resend_period(remote, &interface, destination.as_deref(), resend).await
        }
        Command::Pause { interface, link: true, until, reason, api, .. } => {
            let remote = admin::Remote::new(&api.api, api.token)?;
            admin::pause_link(remote, &interface, until.as_deref(), reason.as_deref()).await
        }
        Command::Pause { interface, destination, key: Some(key), quarantine, reason, until, api, .. } => {
            let remote = admin::Remote::new(&api.api, api.token)?;
            let pause = admin::KeyPause { key: &key, quarantine, reason: reason.as_deref(), until: until.as_deref() };
            admin::pause_key(remote, &interface, destination.as_deref(), pause).await
        }
        Command::Pause { interface, destination, reason, until, api, .. } => {
            if until.is_some() {
                anyhow::bail!(
                    "--until goes with --link (a link's pause) or --key (a key's); a destination's pause lasts until `ductus resume`"
                );
            }
            let remote = admin::Remote::new(&api.api, api.token)?;
            admin::pause(remote, &interface, destination.as_deref(), reason.as_deref()).await
        }
        Command::Console { interface, level, lasting, reason, end: _, api } => {
            let remote = admin::Remote::new(&api.api, api.token)?;
            admin::console(remote, &interface, level.as_deref(), &lasting, reason.as_deref()).await
        }
        Command::Retention { action, api } => {
            let remote = admin::Remote::new(&api.api, api.token)?;
            match action {
                None => admin::retention(remote).await,
                Some(RetentionAction::Confirm { interface }) => admin::confirm_retention(remote, &interface).await,
            }
        }
        Command::Storage { json, api } => admin::storage(admin::Remote::new(&api.api, api.token)?, json).await,
        Command::Hotspots { interface: Some(interface), lanes, traffic: true, last, api } => {
            admin::traffic(admin::Remote::new(&api.api, api.token)?, &interface, lanes, last).await
        }
        Command::Search { key, control_id, text, message_type, interface, status, from, to, limit, json, api } => {
            let terms = admin::SearchTerms { key, control_id, text, message_type, interface, status, from, to, limit };
            admin::search(admin::Remote::new(&api.api, api.token)?, &terms, json).await
        }
        Command::Archive {
            action:
                ArchiveAction::Replay {
                    interface,
                    from,
                    to,
                    key,
                    control_id,
                    message_type,
                    status,
                    to_interface,
                    destinations,
                    skip_replayed,
                    dry_run,
                    reason,
                    api,
                },
        } => {
            let request = admin::ArchiveReplay {
                interface,
                from,
                to,
                key,
                control_id,
                message_type,
                status,
                to_interface,
                destinations,
                skip_replayed,
                dry_run,
                reason,
            };
            admin::archive_replay(admin::Remote::new(&api.api, api.token)?, &request).await
        }
        Command::Hotspots { interface, lanes, api, .. } => {
            admin::hotspots(admin::Remote::new(&api.api, api.token)?, interface.as_deref(), lanes).await
        }
        Command::Alerts { action: None, api } => admin::alerts(admin::Remote::new(&api.api, api.token)?).await,
        Command::Alerts { action: Some(AlertsAction::Test { channel, root, env }), .. } => {
            project::test_alert(&root, &env, &channel).await
        }
        Command::Report { what: ReportWhat::Hang { from, out, lines } } => report::hang(from, out, lines),
        Command::Secret { action } => project::secret(action_args(action)),
        Command::Cert { action: CertAction::SelfSigned { out, names, valid_for } } => {
            cert::self_signed(&out, &names, valid_for)
        }
        Command::Cert { action: CertAction::Request { out, names, subject, key } } => {
            let key = match key {
                KeyKind::Rsa => ductus_runtime::tls::KeyType::Rsa,
                KeyKind::Ecdsa => ductus_runtime::tls::KeyType::Ecdsa,
            };
            cert::request(&out, &names, &subject, key)
        }
        Command::Cert { action: CertAction::Show { target, key, root, env } } => {
            exit_on_failure(cert::show(&target, key.as_deref(), &root, &env))
        }
        Command::Service { action } => service_command(action).await,
        Command::Types { root } => project::types(&root).await,
        Command::Reference { docs } => reference::write(&docs),
        Command::Api { action: ApiAction::Key } => apis::key(),
        Command::Api { action: ApiAction::Jwks { api, root, env } } => apis::jwks(&api, &root, &env),
        Command::Api { action: ApiAction::Doc { port, out, root, env } } => {
            apis::doc(&root, &env, port, out.as_deref())
        }
        Command::ApiSpec => {
            println!("{}", serde_json::to_string_pretty(&ductus_runtime::api::openapi())?);
            Ok(())
        }
        Command::Status { database_url, api } => {
            tools::status(&tools::database_url(database_url)?).await?;
            if api.token.as_deref().is_some_and(|t| !t.trim().is_empty()) {
                println!("\nhealth:");
                match admin::health(&admin::Remote::new(&api.api, api.token)?).await {
                    Ok(text) => print!("{text}"),
                    Err(e) => println!("(not from the engine: {e:#})"),
                }
            }
            Ok(())
        }
        Command::Gen { to, count, patients, rate, connections, hot, offset, tls, ca, certificate, key, from } => {
            let tls =
                (tls || ca.is_some() || certificate.is_some()).then_some(tools::TlsFiles { ca, certificate, key });
            tools::generate(tools::GenOptions { to, count, patients, rate, connections, hot, offset, tls, from }).await
        }
        Command::Sink { smtp: Some(port), dir, .. } => sinks::smtp(port, dir).await,
        Command::Sink { http: Some(port), dir, .. } => sinks::http(port, dir).await,
        Command::Sink { port, reject, delay, tls, certificate, key, clients_ca, subjects, .. } => {
            let files = tools::TlsFiles { ca: clients_ca, certificate, key };
            tools::sink(port, reject, delay, tls.then_some(tools::SinkTls { files, subjects })).await
        }
        Command::Bench { face: Some(BenchFace::Compare { files }), .. } => bench::compare(&files),
        Command::Bench {
            face:
                Some(BenchFace::Interface {
                    interface,
                    files,
                    threads,
                    duration,
                    count,
                    mock,
                    rows,
                    real,
                    yes,
                    peak,
                    json,
                    root,
                    env,
                }),
            ..
        } => {
            let threads = threads.map(|n| n as usize);
            let args = bench::interface::Args {
                root,
                env,
                interface,
                files,
                threads,
                seconds: duration.as_secs(),
                count,
                mock,
                rows,
                real,
                yes,
                peak,
                json,
            };
            bench::interface::run(args).await
        }
        Command::Bench { face: None, budget: true, json, yes, database_url, .. } => {
            let database_url = tools::database_url(database_url)?;
            bench::budget::run(bench::budget::Options { database_url, json, yes }).await
        }
        Command::Bench {
            face: None,
            budget: false,
            duration,
            quick,
            json,
            yes,
            database_url,
            database_connections,
        } => {
            let database_url = tools::database_url(database_url)?;
            bench::run(bench::Options {
                database_url,
                seconds: duration.as_secs(),
                quick,
                json,
                yes,
                db_connections: database_connections,
            })
            .await
        }
    }
}
