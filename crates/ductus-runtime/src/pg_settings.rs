//! What `ductus doctor` reads from the engine's Postgres besides timing its commits: the settings
//! that decide whether a commit is durable, how much the server caches, whether there are
//! connections for an engine and a handover, and whether old rows are cleaned up. One
//! `SELECT … FROM pg_settings` and one count of `pg_stat_activity`, on doctor's own connection.
//!
//! Each finding is a `DOC` code ([`CODES`], the reference's "Doctor findings" page), said in two
//! kinds: a **warning** where the setting risks messages or a start (`fsync` off, no
//! connections left), a **note** where it's tuning (`shared_buffers` at Postgres's default).
//! The advice only says what the setting is and what it's usually set to; it never invents a
//! number for the database's server, whose RAM and disks doctor can't see unless it runs there.

use sqlx::postgres::PgConnection;

/// The settings read, by name.
pub const NAMES: &[&str] = &[
    "synchronous_commit",
    "fsync",
    "wal_sync_method",
    "commit_delay",
    "commit_siblings",
    "shared_buffers",
    "effective_cache_size",
    "max_connections",
    "superuser_reserved_connections",
    "reserved_connections",
    "random_page_cost",
    "effective_io_concurrency",
    "autovacuum",
    "server_version",
    "server_version_num",
];

/// When the PostgreSQL project stops fixing each major version: its last minor release, five
/// years after the first (postgresql.org/support/versioning, which publishes the dates). Updated
/// as a release's work: a new major gets its row when it's released (an unknown major says
/// nothing), and a date moves only if the project moves it. A test keeps the table in order.
pub const SUPPORT_ENDS: &[(u32, &str)] = &[
    (13, "2025-11-13"),
    (14, "2026-11-12"),
    (15, "2027-11-11"),
    (16, "2028-11-09"),
    (17, "2029-11-08"),
    (18, "2030-11-14"),
];

/// How long before a major version's end doctor starts saying so (DOC013): a year is a major
/// upgrade's planning, testing and change window at most sites.
const SUPPORT_WARNING_DAYS: i64 = 365;

/// The day a major version's support ends, if the table knows it (not for majors before the
/// table's first, which ended earlier still, nor for ones newer than its last).
pub fn support_ends(major: u32) -> Option<chrono::NaiveDate> {
    let (_, date) = SUPPORT_ENDS.iter().find(|(m, _)| *m == major)?;
    chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

/// The engine's pooled connections when `--database-connections` (`DUCTUS_DATABASE_CONNECTIONS`) isn't set.
pub const DEFAULT_DB_CONNECTIONS: u32 = 32;

/// Postgres's own default `shared_buffers` (128 MB) and `effective_cache_size` (4 GB).
const DEFAULT_SHARED_BUFFERS: u64 = 128 << 20;
const DEFAULT_CACHE_SIZE: u64 = 4 << 30;

/// One of doctor's `DOC` codes, for the reference page.
pub struct Code {
    pub code: &'static str,
    /// `warning` (a risk to messages or a start) or `note` (tuning).
    pub severity: &'static str,
    pub title: &'static str,
    /// When it's reported and what to do.
    pub about: &'static str,
}

const fn code(code: &'static str, severity: &'static str, title: &'static str, about: &'static str) -> Code {
    Code { code, severity, title, about }
}

/// Every `DOC` code doctor reports. A code keeps its meaning once released: a new check gets a
/// new code, and a retired one's number isn't reused.
pub const CODES: &[Code] = &[
    code(
        "DOC001",
        "warning",
        "`fsync` is off",
        "Postgres doesn't flush its writes to the disk, so a crash of the database's server (power, the kernel) can corrupt the database, not just lose its last moments. Off is for throwaway test databases only: set `fsync = on` in `postgresql.conf` and reload.",
    ),
    code(
        "DOC002",
        "warning",
        "`synchronous_commit` is off",
        "Commits don't wait for the disk, so a strict interface's ACK no longer means the message is on disk: a crash of the database's server can lose the last moments' messages (up to three times `wal_writer_delay`, 600 ms by default), as a relaxed interface can. Set it `on` for the engine's login (`ALTER ROLE ductus SET synchronous_commit = on`), and use `durability: relaxed` for the interfaces that can afford it instead.",
    ),
    code(
        "DOC003",
        "note",
        "`commit_delay` is set",
        "Each commit waits up to `commit_delay` microseconds for other transactions to share its disk flush, when at least `commit_siblings` are open. It can raise what many strict sender connections store a second, and adds up to that wait to each ACK. Whether it helps is the disk's: compare `ductus bench` with it and without (`ductus bench compare`).",
    ),
    code(
        "DOC004",
        "note",
        "`shared_buffers` is Postgres's default",
        "`shared_buffers` (the memory Postgres caches the database's pages in) is 128 MB or less, Postgres's default, sized to start on any machine. On a database server of its own, about a quarter of its RAM is usual (a restart applies it); doctor can't see that server's RAM, so the number is yours to work out.",
    ),
    code(
        "DOC005",
        "note",
        "`effective_cache_size` is Postgres's default",
        "`effective_cache_size` is 4 GB, Postgres's default: the planner's guess of how much of the database the server's memory caches (Postgres's and the operating system's). It allocates nothing. On a database server of its own, half to three quarters of its RAM is usual.",
    ),
    code(
        "DOC006",
        "warning",
        "Too few connections for a handover",
        "`max_connections`, less the ones reserved for superusers (`superuser_reserved_connections`, `reserved_connections`), is below what two engines open: each opens up to its `--database-connections` (32 by default) and one for its lock, and a handover runs the old and the new engine for a moment. An engine that can't get a connection waits, then fails. Raise `max_connections` (a restart applies it), or lower `--database-connections`.",
    ),
    code(
        "DOC007",
        "warning",
        "Few connections are free now",
        "So many connections to the database's server are open now (all its databases count) that a starting engine, or a handover's new one, wouldn't get all it opens. See who holds them in `pg_stat_activity`; raise `max_connections` or close the idle ones (a pooler such as PgBouncer in front of other applications).",
    ),
    code(
        "DOC008",
        "note",
        "`random_page_cost` is priced for spinning disks",
        "`random_page_cost` is 4, Postgres's default, priced for hard disks: the planner then avoids indexes it would gladly use on SSD or NVMe, where 1.1 is usual. Leave it on hard disks.",
    ),
    code(
        "DOC009",
        "note",
        "`effective_io_concurrency` is 1 or less",
        "Postgres reads ahead one page at a time where it could ask for several at once (bitmap scans, and from Postgres 18 sequential reads too). On SSD or NVMe, 200 is usual; Postgres 18's default is 16.",
    ),
    code(
        "DOC010",
        "warning",
        "`autovacuum` is off",
        "Deliveries and messages are updated as they move, and without autovacuum their old row versions aren't cleaned up: tables and indexes grow and the engine's queries slow over days (retention drops whole partitions, but the current ones still fill). Set `autovacuum = on` and reload.",
    ),
    code(
        "DOC011",
        "warning",
        "A Windows server's commits may stop in the drive's cache",
        "The database's server runs Windows with `wal_sync_method = open_datasync`, Postgres's default there, which doesn't flush a drive's own write cache: a commit, and so a strict ACK, can be in the drive's memory and not yet on it, and a power cut can lose the last moments' messages (measured on one workstation's SSD: commits took 0.20 ms, against 0.67 ms with `fsync`, which flushes). Unless the drives' write cache is protected against power loss (a battery or capacitors, as on most server SSDs and RAID controllers), set `wal_sync_method = fsync` (a restart applies it), or turn off write caching in each drive's Policies in Device Manager. Then bench again: strict ingest pays the real flush.",
    ),
    code(
        "DOC012",
        "warning",
        "This Postgres major version is no longer supported",
        "The PostgreSQL project supports each major version for five years, then stops releasing fixes for it, security fixes included (the dates are on postgresql.org/support/versioning; doctor carries them). Plan the move to a supported major (18 is what Ductus is tested on): a `pg_upgrade` on the database's server, or a new server and a dump and restore, in a change window with the engine stopped; the engine needs nothing changed. A managed service (Azure, RDS, Cloud SQL) offers its own major-version upgrade.",
    ),
    code(
        "DOC013",
        "note",
        "This Postgres major version's support ends within a year",
        "The PostgreSQL project stops fixing this major version within a year (the date is in the note). A major upgrade takes planning, a test on a copy and a change window: start now, toward 18, what Ductus is tested on. Minor releases (18.5 to 18.6) are only a restart and need no planning.",
    ),
    code(
        "DOC014",
        "warning",
        "The database's log isn't being archived",
        "Postgres is set to copy its write-ahead log somewhere (`archive_command`, `archive_library`: what a restore to the last minute needs), and its latest try failed: the share is gone, full, or refuses the account. Two things follow: a restore now would end at the last piece that was copied, and Postgres keeps every piece since on the database's own disk, which can fill and stop the engine. The database's log says why it fails. With Postgres set up by Ductus: the share mounted and writable on Linux, `backup.ps1 -Status` on Windows. It catches up by itself once copying works.",
    ),
];

/// What was read: each setting as `pg_settings` gives it, and the connections open now.
#[derive(Debug, Default)]
pub struct Read {
    /// `(name, setting, unit)`.
    pub settings: Vec<(String, String, Option<String>)>,
    /// Client connections open to the server now (every database's).
    pub in_use: i64,
    /// Connections one engine opens: its pool and its lock's.
    pub per_engine: u32,
    /// The database's server runs Windows (from `version()`).
    pub windows: bool,
    /// The day it was read, to judge the version's support by.
    pub today: Option<chrono::NaiveDate>,
    /// Archiving the log is on and its latest try failed: the piece, and since when nothing has
    /// been archived (never, when None).
    pub archiving_fails: Option<(String, Option<chrono::DateTime<chrono::Utc>>)>,
}

/// A finding: its code, whether it's a warning, and what it says (the setting's value in it).
#[derive(Debug, PartialEq)]
pub struct Finding {
    pub code: &'static str,
    pub warning: bool,
    pub text: String,
}

/// Read the settings and the connections in use, on doctor's connection.
pub async fn read(connection: &mut PgConnection) -> Result<Read, sqlx::Error> {
    let settings: Vec<(String, String, Option<String>)> =
        sqlx::query_as("SELECT name, setting, unit FROM pg_settings WHERE name = ANY($1)")
            .bind(NAMES)
            .fetch_all(&mut *connection)
            .await?;
    let in_use: i64 = sqlx::query_scalar("SELECT count(*) FROM pg_stat_activity WHERE backend_type = 'client backend'")
        .fetch_one(&mut *connection)
        .await?;
    let version: String = sqlx::query_scalar("SELECT version()").fetch_one(&mut *connection).await?;
    // No rights needed (pg_stat_archiver is everyone's to read); one row always.
    let archiving_fails: Option<(String, Option<chrono::DateTime<chrono::Utc>>)> = sqlx::query_as(
        "SELECT last_failed_wal, last_archived_time FROM pg_stat_archiver
         WHERE current_setting('archive_mode') <> 'off' AND last_failed_wal IS NOT NULL
           AND last_failed_time > coalesce(last_archived_time, '-infinity')",
    )
    .fetch_optional(&mut *connection)
    .await?;
    Ok(Read {
        archiving_fails,
        settings,
        in_use,
        per_engine: per_engine(),
        windows: runs_windows(&version),
        today: Some(chrono::Local::now().date_naive()),
    })
}

/// Whether `version()` names a Windows build: `… on x86_64-windows, compiled by msvc-19…` (or
/// Visual C++, or MinGW).
fn runs_windows(version: &str) -> bool {
    let v = version.to_ascii_lowercase();
    ["windows", "visual c++", "msvc", "mingw"].iter().any(|w| v.contains(w))
}

/// What one engine opens: `DUCTUS_DATABASE_CONNECTIONS` (or its default) and the lock's.
fn per_engine() -> u32 {
    let pooled = std::env::var("DUCTUS_DATABASE_CONNECTIONS").ok().and_then(|v| v.trim().parse().ok());
    pooled.unwrap_or(DEFAULT_DB_CONNECTIONS) + 1
}

impl Read {
    fn raw(&self, name: &str) -> Option<&str> {
        self.settings.iter().find(|(n, _, _)| n == name).map(|(_, s, _)| s.as_str())
    }

    fn number(&self, name: &str) -> Option<f64> {
        self.raw(name)?.parse().ok()
    }

    /// A memory setting in bytes (`pg_settings` gives `16384` with the unit `8kB`).
    fn bytes(&self, name: &str) -> Option<u64> {
        let (_, setting, unit) = self.settings.iter().find(|(n, _, _)| n == name)?;
        let value: u64 = setting.parse().ok()?;
        let unit = match unit.as_deref().unwrap_or("B") {
            "B" => 1,
            "kB" => 1 << 10,
            "8kB" => 8 << 10,
            "16kB" => 16 << 10,
            "32kB" => 32 << 10,
            "MB" => 1 << 20,
            "GB" => 1 << 30,
            _ => return None,
        };
        Some(value * unit)
    }

    /// Connections a login like the engine's may open: `max_connections` less the reserved ones.
    fn open_to_us(&self) -> Option<i64> {
        let max = self.number("max_connections")? as i64;
        let reserved = ["superuser_reserved_connections", "reserved_connections"]
            .iter()
            .filter_map(|n| self.number(n))
            .sum::<f64>() as i64;
        Some(max - reserved)
    }

    /// The major version (`server_version_num` 180006 is 18; from 10 on, the number's first digits).
    fn major(&self) -> Option<u32> {
        let num: u32 = self.raw("server_version_num")?.parse().ok()?;
        Some(num / 10_000)
    }

    /// `18.6`, without a distribution's suffix (`18.6 (Ubuntu 18.6-0ubuntu0.26.04.1)`).
    fn version(&self) -> Option<&str> {
        self.raw("server_version")?.split_whitespace().next()
    }

    /// The line doctor prints: each setting that matters here, as set.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        if let Some(version) = self.version() {
            match self.major().and_then(support_ends) {
                Some(ends) => parts.push(format!("Postgres {version} (supported until {})", ends.format("%Y-%m-%d"))),
                None => parts.push(format!("Postgres {version}")),
            }
        }
        for name in ["synchronous_commit", "fsync", "wal_sync_method"] {
            if let Some(v) = self.raw(name) {
                parts.push(format!("{name} {v}"));
            }
        }
        if let Some(us) = self.number("commit_delay").filter(|us| *us > 0.0) {
            parts.push(format!("commit_delay {us:.0} µs"));
        }
        for name in ["shared_buffers", "effective_cache_size"] {
            if let Some(b) = self.bytes(name) {
                parts.push(format!("{name} {}", size(b)));
            }
        }
        if let Some(max) = self.raw("max_connections") {
            parts.push(format!("max_connections {max} ({} open now)", self.in_use));
        }
        for name in ["random_page_cost", "effective_io_concurrency", "autovacuum"] {
            if let Some(v) = self.raw(name) {
                parts.push(format!("{name} {v}"));
            }
        }
        parts.join(", ")
    }
}

/// What the settings mean for the engine, warnings first.
pub fn judge(r: &Read) -> Vec<Finding> {
    let mut found = Vec::new();
    let mut say = |code: &'static str, warning: bool, text: String| found.push(Finding { code, warning, text });
    if r.raw("fsync") == Some("off") {
        say(
            "DOC001",
            true,
            "fsync is off: Postgres doesn't flush its writes to the disk, so a crash of the database's server can corrupt the database. Off is for throwaway test databases only: set `fsync = on`.".into(),
        );
    }
    if r.raw("synchronous_commit") == Some("off") {
        say(
            "DOC002",
            true,
            "synchronous_commit is off: a strict interface's ACK doesn't mean its message is on disk, and a crash of the database's server can lose the last moments' messages. Set it `on` for the engine's login and use `durability: relaxed` where that's acceptable.".into(),
        );
    }
    if r.windows && r.raw("wal_sync_method") == Some("open_datasync") {
        say(
            "DOC011",
            true,
            "the database's server runs Windows with wal_sync_method open_datasync (its default there), which doesn't flush a drive's own write cache: a strict ACK can come before its message is on the disk, and a power cut can lose the last moments' messages. Unless the drives' cache is protected against power loss, set `wal_sync_method = fsync` or turn off write caching for them.".into(),
        );
    }
    if let Some((piece, since)) = &r.archiving_fails {
        let since = since.map_or("nothing has been archived yet".into(), |t| {
            format!("the last one that worked was {}", t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M"))
        });
        say(
            "DOC014",
            true,
            format!(
                "the database's log isn't being archived: copying {piece} failed, {since}. A restore would end there, and Postgres keeps the log since then on its own disk, which can fill. Its log says why the copy fails."
            ),
        );
    }
    let per_engine = i64::from(r.per_engine);
    if let Some(open) = r.open_to_us() {
        if open < per_engine * 2 {
            say(
                "DOC006",
                true,
                format!(
                    "max_connections leaves {open} for logins like the engine's, and a handover runs two engines for a moment, each opening up to {per_engine} ({} pooled, `--database-connections`, and its lock's): {} in all. Raise max_connections, or lower `--database-connections`.",
                    per_engine - 1,
                    per_engine * 2
                ),
            );
        } else if r.in_use + per_engine > open {
            say(
                "DOC007",
                true,
                format!(
                    "{} of the {open} connections to the database's server are open now: a starting engine, or a handover's new one, wouldn't get the {per_engine} it opens. See who holds them in pg_stat_activity.",
                    r.in_use
                ),
            );
        }
    }
    if r.raw("autovacuum") == Some("off") {
        say(
            "DOC010",
            true,
            "autovacuum is off: deliveries' and messages' old row versions aren't cleaned up, so tables and indexes grow and the engine's queries slow over days. Set `autovacuum = on`.".into(),
        );
    }
    // The version's support: ended (a warning), or ending within a year (a note, said last).
    let mut ending = None;
    if let (Some(major), Some(today)) = (r.major(), r.today) {
        let version = r.version().unwrap_or_default();
        match support_ends(major) {
            Some(ends) if ends < today => say(
                "DOC012",
                true,
                format!(
                    "Postgres {version}: the PostgreSQL project stopped supporting {major} on {}, so it gets no fixes, security fixes included. Plan the move to a supported major (18): `pg_upgrade`, or a new server and a dump and restore, with the engine stopped.",
                    ends.format("%Y-%m-%d")
                ),
            ),
            None if major < SUPPORT_ENDS[0].0 => say(
                "DOC012",
                true,
                format!(
                    "Postgres {version}: the PostgreSQL project stopped supporting {major} years ago, and Ductus needs 14 or later. Move to a supported major (18)."
                ),
            ),
            Some(ends) if (ends - today).num_days() <= SUPPORT_WARNING_DAYS => ending = Some((major, version, ends)),
            _ => {}
        }
    }
    if let Some(us) = r.number("commit_delay").filter(|us| *us > 0.0) {
        let siblings = r.raw("commit_siblings").unwrap_or("5");
        say(
            "DOC003",
            false,
            format!(
                "commit_delay is {us:.0} µs: with {siblings} or more transactions open, each commit waits that long to share its disk flush, which can raise many senders' rate and adds that much to each ACK. Compare `ductus bench` runs with it and without."
            ),
        );
    }
    if let Some(b) = r.bytes("shared_buffers").filter(|b| *b <= DEFAULT_SHARED_BUFFERS) {
        say(
            "DOC004",
            false,
            format!(
                "shared_buffers is {}, Postgres's default or less: on a database server of its own, about a quarter of its RAM is usual (a restart applies it).",
                size(b)
            ),
        );
    }
    if r.bytes("effective_cache_size") == Some(DEFAULT_CACHE_SIZE) {
        say(
            "DOC005",
            false,
            "effective_cache_size is 4 GB, Postgres's default: on a database server of its own, half to three quarters of its RAM is usual (it's the planner's guess and allocates nothing).".into(),
        );
    }
    if r.number("random_page_cost") == Some(4.0) {
        say(
            "DOC008",
            false,
            "random_page_cost is 4, priced for hard disks: on SSD or NVMe, 1.1 is usual, so the planner uses indexes as readily as they deserve.".into(),
        );
    }
    if r.number("effective_io_concurrency").is_some_and(|n| n <= 1.0) {
        let n = r.raw("effective_io_concurrency").unwrap_or_default();
        say(
            "DOC009",
            false,
            format!("effective_io_concurrency is {n}: on SSD or NVMe, 200 is usual (Postgres 18's default is 16)."),
        );
    }
    if let Some((major, version, ends)) = ending {
        say(
            "DOC013",
            false,
            format!(
                "Postgres {version}: the PostgreSQL project stops supporting {major} on {}. A major upgrade (toward 18) takes planning, a test on a copy and a change window: start now.",
                ends.format("%Y-%m-%d")
            ),
        );
    }
    found
}

/// `128 MB`, `4 GB`, `1.5 GB`.
fn size(bytes: u64) -> String {
    let gb = bytes as f64 / f64::from(1u32 << 30);
    if gb >= 1.0 {
        let text = format!("{gb:.1}");
        format!("{} GB", text.trim_end_matches(".0"))
    } else {
        format!("{} MB", bytes >> 20)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Postgres 18's defaults (as `initdb` leaves them, `pg_settings`' own units), with `changes`.
    fn read(changes: &[(&str, &str)], in_use: i64) -> Read {
        let defaults = [
            ("synchronous_commit", "on", None),
            ("fsync", "on", None),
            ("wal_sync_method", "fdatasync", None),
            ("commit_delay", "0", Some("us")),
            ("commit_siblings", "5", None),
            ("shared_buffers", "16384", Some("8kB")),
            ("effective_cache_size", "524288", Some("8kB")),
            ("max_connections", "100", None),
            ("superuser_reserved_connections", "3", None),
            ("reserved_connections", "0", None),
            ("random_page_cost", "4", None),
            ("effective_io_concurrency", "16", None),
            ("autovacuum", "on", None),
        ];
        let settings = defaults
            .iter()
            .map(|(name, value, unit)| {
                let value = changes.iter().find(|(n, _)| n == name).map_or(*value, |(_, v)| *v);
                (name.to_string(), value.to_string(), unit.map(str::to_string))
            })
            .collect();
        Read { settings, in_use, per_engine: 33, windows: false, today: None, archiving_fails: None }
    }

    /// Postgres `version` (`18.6`, a distribution's suffix allowed) read on `today`.
    fn on(version: &str, today: &str) -> Read {
        let (major, minor) = version.split_whitespace().next().unwrap().split_once('.').unwrap();
        let num = major.parse::<u32>().unwrap() * 10_000 + minor.parse::<u32>().unwrap();
        let mut r = read(&[("random_page_cost", "1.1"), ("shared_buffers", "524288")], 6);
        r.settings.push(("server_version".into(), version.into(), None));
        r.settings.push(("server_version_num".into(), num.to_string(), None));
        r.today = chrono::NaiveDate::parse_from_str(today, "%Y-%m-%d").ok();
        r
    }

    /// An ended major is a warning naming the day it ended; one ending within a year a note (last,
    /// as notes go); a major newer than the table, or one far from its end, says nothing.
    #[test]
    fn a_postgres_out_of_support_is_a_warning_and_one_ending_soon_a_note() {
        let ended = judge(&on("14.20 (Ubuntu 14.20-0ubuntu0.22.04.1)", "2026-11-30"));
        assert_eq!((ended[0].code, ended[0].warning), ("DOC012", true), "{ended:#?}");
        assert!(
            ended[0].text.starts_with("Postgres 14.20: the PostgreSQL project stopped supporting 14 on 2026-11-12"),
            "{}",
            ended[0].text
        );
        let r = on("14.20 (Ubuntu 14.20-0ubuntu0.22.04.1)", "2026-11-12");
        assert_eq!(codes(&r).last(), Some(&"DOC013"), "the last day is still supported");

        let soon = judge(&on("15.14", "2026-11-30"));
        let note = soon.last().unwrap();
        assert_eq!((note.code, note.warning), ("DOC013", false), "{soon:#?}");
        assert!(note.text.contains("stops supporting 15 on 2027-11-11"), "{}", note.text);
        assert!(!codes(&on("15.14", "2026-11-10")).contains(&"DOC013"), "366 days before: nothing yet");

        let about_support = |r: &Read| codes(r).into_iter().filter(|c| ["DOC012", "DOC013"].contains(c)).count();
        assert_eq!(about_support(&on("18.6", "2026-11-30")), 0);
        assert_eq!(about_support(&on("19.1", "2027-12-01")), 0, "a major newer than the table");
        let old = judge(&on("12.22", "2026-11-30"));
        assert!(old[0].code == "DOC012" && old[0].text.contains("years ago, and Ductus needs 14"), "{old:#?}");

        assert!(on("18.6", "2026-11-30").summary().starts_with("Postgres 18.6 (supported until 2030-11-14), "));
        assert!(on("19.1", "2026-11-30").summary().starts_with("Postgres 19.1, "));
    }

    #[test]
    fn the_support_table_is_in_order_one_major_a_year() {
        for pair in SUPPORT_ENDS.windows(2) {
            assert_eq!(pair[1].0, pair[0].0 + 1, "{pair:?}");
            let (a, b) = (support_ends(pair[0].0).unwrap(), support_ends(pair[1].0).unwrap());
            assert!((b - a).num_days().abs_diff(365) < 10, "{pair:?}: a year apart, in November");
        }
    }

    /// Windows' default `open_datasync` doesn't flush a drive's cache: a warning there; the same
    /// method on Linux does (O_DSYNC), and `fsync` on Windows does: nothing said.
    #[test]
    fn a_windows_server_left_at_open_datasync_is_warned_about() {
        let failing = Read { archiving_fails: Some(("00000001000000000000002A".into(), None)), ..read(&[], 6) };
        let found = judge(&failing);
        assert_eq!((found[0].code, found[0].warning), ("DOC014", true), "{found:#?}");
        assert!(found[0].text.contains("00000001000000000000002A failed, nothing has been archived yet"), "{found:#?}");
        let windows = |method: &str| Read { windows: true, ..read(&[("wal_sync_method", method)], 6) };
        let found = judge(&windows("open_datasync"));
        assert_eq!((found[0].code, found[0].warning), ("DOC011", true), "{found:#?}");
        assert!(found[0].text.contains("set `wal_sync_method = fsync`"), "{}", found[0].text);
        assert!(!codes(&windows("fsync")).contains(&"DOC011"));
        assert!(!codes(&read(&[("wal_sync_method", "open_datasync")], 6)).contains(&"DOC011"), "Linux flushes it");

        assert!(runs_windows("PostgreSQL 18.6 on x86_64-windows, compiled by msvc-19.44.35217, 64-bit"));
        assert!(runs_windows("PostgreSQL 16.4, compiled by Visual C++ build 1940, 64-bit"));
        assert!(!runs_windows(
            "PostgreSQL 18.6 (Ubuntu 18.6-0ubuntu0.26.04.1) on x86_64-pc-linux-gnu, compiled by gcc"
        ));
    }

    fn codes(r: &Read) -> Vec<&'static str> {
        judge(r).iter().map(|f| f.code).collect()
    }

    #[test]
    fn postgres_s_defaults_are_tuning_notes_and_no_warning() {
        let r = read(&[], 6);
        let found = judge(&r);
        assert_eq!(found.iter().map(|f| f.code).collect::<Vec<_>>(), ["DOC004", "DOC005", "DOC008"]);
        assert!(found.iter().all(|f| !f.warning), "{found:#?}");
        assert!(found[0].text.starts_with("shared_buffers is 128 MB, Postgres's default"), "{}", found[0].text);
        assert_eq!(
            r.summary(),
            "synchronous_commit on, fsync on, wal_sync_method fdatasync, shared_buffers 128 MB, effective_cache_size 4 GB, max_connections 100 (6 open now), random_page_cost 4, effective_io_concurrency 16, autovacuum on"
        );
    }

    #[test]
    fn a_tuned_server_has_nothing_to_say() {
        let tuned = [
            ("shared_buffers", "524288"),
            ("effective_cache_size", "1572864"),
            ("random_page_cost", "1.1"),
            ("effective_io_concurrency", "200"),
            ("max_connections", "200"),
        ];
        assert!(judge(&read(&tuned, 40)).is_empty());
        assert!(read(&tuned, 0).summary().contains("shared_buffers 4 GB, effective_cache_size 12 GB"));
    }

    #[test]
    fn risks_are_warnings_and_each_says_its_value() {
        let r = read(&[("fsync", "off"), ("synchronous_commit", "off"), ("autovacuum", "off")], 6);
        let found = judge(&r);
        assert_eq!(
            found[..3].iter().map(|f| (f.code, f.warning)).collect::<Vec<_>>(),
            [("DOC001", true), ("DOC002", true), ("DOC010", true)]
        );

        let few = read(&[("max_connections", "50")], 6);
        let text = &judge(&few)[0].text;
        assert!(text.starts_with("max_connections leaves 47 for logins like the engine's"), "{text}");
        assert!(text.contains("each opening up to 33 (32 pooled") && text.contains("66 in all"), "{text}");
        assert_eq!(codes(&read(&[("max_connections", "69")], 0))[0], "DOC004", "69 - 3 = 66 is enough");
        assert_eq!(codes(&read(&[("max_connections", "68")], 0))[0], "DOC006");
        assert_eq!(codes(&read(&[("reserved_connections", "40")], 0))[0], "DOC006", "reserved ones count");

        let busy = judge(&read(&[], 70));
        assert_eq!(busy[0].code, "DOC007");
        assert!(busy[0].text.starts_with("70 of the 97 connections"), "{}", busy[0].text);
        assert_eq!(codes(&read(&[], 64))[0], "DOC004", "64 + 33 = 97 still fits");
    }

    #[test]
    fn commit_delay_and_old_io_concurrency_are_notes() {
        let r = read(&[("commit_delay", "100"), ("commit_siblings", "8"), ("effective_io_concurrency", "1")], 6);
        let found = judge(&r);
        let delay = found.iter().find(|f| f.code == "DOC003").unwrap();
        assert!(!delay.warning && delay.text.starts_with("commit_delay is 100 µs: with 8 or more"), "{delay:?}");
        assert!(found.iter().any(|f| f.code == "DOC009" && f.text.contains("is 1:")), "{found:#?}");
        assert!(r.summary().contains("commit_delay 100 µs"), "{}", r.summary());
    }

    #[test]
    fn an_older_postgres_without_some_settings_is_read_as_far_as_it_goes() {
        let mut r = read(&[], 6);
        r.settings.retain(|(n, _, _)| n != "reserved_connections");
        assert_eq!(r.open_to_us(), Some(97));
        let empty = Read::default();
        assert!(judge(&empty).is_empty());
        assert_eq!(empty.summary(), "");
    }

    #[test]
    fn every_code_is_listed_in_order_and_used() {
        let source = include_str!("pg_settings.rs");
        let body = &source[source.find("pub fn judge").unwrap()..source.find("fn size(").unwrap()];
        let used: std::collections::BTreeSet<&str> =
            body.match_indices("\"DOC").map(|(at, _)| &body[at + 1..at + 7]).collect();
        let listed: Vec<&str> = CODES.iter().map(|c| c.code).collect();
        assert_eq!(used.into_iter().collect::<Vec<_>>(), listed, "each code reported and listed, in order");
        assert!(CODES.iter().all(|c| matches!(c.severity, "warning" | "note")));
    }
}
