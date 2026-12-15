//! `ductus export` / `ductus import` (1.1.8): an engine's database without its messages, into a
//! new database. Which tables move, and how, is `ductus_store::export`; this is the file.
//!
//! The file: a plain first line (JSON: what it is, from where, its migration, whether it's sealed;
//! never a value from the database), then JSON lines, gzip'd, then sealed with `DUCTUS_SECRET_KEY`
//! (`ductus_core::sealed`, bound to that first line). Within: `#table {"name", "columns"}`, then
//! the table's rows, one JSON object a line (`row_to_json`: never a raw newline in one), and last
//! `#end {"rows": {table: count}}`, which an unsealed file needs to tell it wasn't cut short.

use crate::admin::os_user;
use anyhow::{Context, Result, bail};
use ductus_core::secrets::KEY_VAR;
use ductus_core::{sealed, totp};
use ductus_store::{Audit, By, MOVED, Store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

/// The file format's version (the first line's `ductus_export`).
const FORMAT: u32 = 1;
/// Rows read from the database, and written to it, at a time.
const PAGE: usize = 1_000;

/// The file's plain first line.
#[derive(Debug, Serialize, Deserialize)]
struct Header {
    ductus_export: u32,
    /// The engine that wrote it.
    engine: String,
    /// The migration the exported database was at.
    schema: i64,
    exported_at: chrono::DateTime<chrono::Utc>,
    /// The database's server and name (no login).
    database: String,
    /// Hex: the sealed stream's nonce prefix. None: the file isn't sealed (`--unsealed`).
    sealed: Option<String>,
}

pub struct ExportOptions {
    pub out: PathBuf,
    pub leave_messages: bool,
    pub unsealed: bool,
}

/// The server and database of a URL, without the login: what the files and the audit log say.
fn where_from(url: &str) -> String {
    match reqwest::Url::parse(url) {
        Ok(u) => format!("{}{}", u.host_str().unwrap_or("localhost"), u.path()),
        Err(_) => "(a database)".into(),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<Vec<u8>> {
    let text = text.strip_prefix("\\x").unwrap_or(text);
    text.len().is_multiple_of(2).then_some(())?;
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

/// The key to seal or open with, from the environment.
fn key() -> Option<String> {
    std::env::var(KEY_VAR).ok().filter(|k| !k.trim().is_empty())
}

/// `ductus export`.
pub async fn export(database_url: &str, o: ExportOptions) -> Result<()> {
    if o.out.exists() {
        bail!("{} exists already: name another file, or remove it first", o.out.display());
    }
    let key = match (key(), o.unsealed) {
        (Some(key), false) => {
            sealed::check_key(&key)?;
            Some(key)
        }
        (_, true) => None,
        (None, false) => bail!(
            "{KEY_VAR} isn't set. The export holds people's password hashes and message keys (patient ids, for \
             interfaces with `dedupe:`), so it's sealed with the engine's key: set {KEY_VAR} to the engine's (the one \
             in its environment), or pass --unsealed to write it in the clear and keep it like a password file"
        ),
    };
    let store = Store::connect_read_only(database_url).await?;
    let Some(schema) = store.schema_version().await? else {
        bail!("this database has no Ductus tables: is DUCTUS_DATABASE_URL the engine's database?");
    };
    if schema < ductus_store::migrations::BASELINE {
        bail!("{}", ductus_store::migrations::too_old(schema));
    }
    let latest = ductus_store::latest_schema();
    if schema > latest {
        bail!(
            "this database was last migrated by a newer engine (migration {schema:04}; this version's last is \
             {latest:04}): export with that engine's version"
        );
    }

    let waiting = store.waiting_deliveries().await?;
    if !waiting.is_empty() {
        let lines: Vec<String> = waiting
            .iter()
            .map(|w| {
                let mut parts = Vec::new();
                for (n, what) in
                    [(w.waiting, "waiting"), (w.held, "held by a key pause"), (w.quarantined, "quarantined")]
                {
                    if n > 0 {
                        parts.push(format!("{n} {what}"));
                    }
                }
                format!("  {} → {}: {}", w.interface, w.destination, parts.join(", "))
            })
            .collect();
        if !o.leave_messages {
            bail!(
                "messages here aren't finished, and an export doesn't carry messages:\n{}\nDeliver them first (`ductus \
                 drain --wait --stop`), resume what's paused, resolve or dismiss what's quarantined (the Messages \
                 page), or pass --leave-messages to leave them unsent in this database",
                lines.join("\n")
            );
        }
        eprintln!("left in this database, unsent (--leave-messages):\n{}", lines.join("\n"));
    }
    for engine in store.live_engines().await? {
        eprintln!(
            "an engine is running on this database ({} on {}, pid {}): what it changes after this export isn't in it. \
             For a move, stop it first (`ductus drain --wait --stop`)",
            engine.instance, engine.host, engine.pid
        );
    }

    let present = store.table_names().await?;
    let tables: Vec<&str> = MOVED.iter().copied().filter(|t| present.iter().any(|p| p == t)).collect();
    let who = os_user();
    let file_name = o.out.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    // Before anything is read (as payload reads are): the export holds what a payload read would.
    store
        .record(&Audit::new(By::cli(&who), "engine.export").detail(json!({
            "file": file_name, "sealed": key.is_some(), "schema": schema, "tables": tables,
            "left_unsent": waiting.iter().map(|w| w.waiting + w.held + w.quarantined).sum::<i64>(),
        })))
        .await?;

    let prefix = sealed::new_prefix();
    let header = Header {
        ductus_export: FORMAT,
        engine: env!("CARGO_PKG_VERSION").into(),
        schema,
        exported_at: chrono::Utc::now(),
        database: where_from(database_url),
        sealed: key.as_ref().map(|_| hex(&prefix)),
    };
    let header_line = serde_json::to_string(&header)?;
    let partial = o.out.with_extension("partial");
    let file = create_private(&partial)?;
    let mut file = BufWriter::new(file);
    file.write_all(header_line.as_bytes())?;
    file.write_all(b"\n")?;
    let body = match &key {
        Some(key) => Body::Sealed(sealed::SealWriter::new(file, key, prefix, header_line.as_bytes())?),
        None => Body::Plain(file),
    };
    let mut gz = flate2::write::GzEncoder::new(body, flate2::Compression::default());

    let mut counts = BTreeMap::new();
    let mut snapshot = store.snapshot().await?;
    let written = async {
        for &table in &tables {
            let columns = snapshot.columns(table).await?;
            writeln!(gz, "#table {}", json!({ "name": table, "columns": columns }))?;
            let n = snapshot
                .rows(table, &columns, PAGE, |rows| {
                    for row in rows {
                        gz.write_all(row.as_bytes())?;
                        gz.write_all(b"\n")?;
                    }
                    Ok(())
                })
                .await?;
            counts.insert(table.to_string(), n);
        }
        writeln!(gz, "#end {}", json!({ "rows": counts }))?;
        anyhow::Ok(())
    }
    .await;
    if let Err(e) = written {
        drop(gz);
        let _ = std::fs::remove_file(&partial);
        return Err(e).context("writing the export (nothing was kept)");
    }
    gz.finish().and_then(Body::finish).context("writing the export")?;
    std::fs::rename(&partial, &o.out).with_context(|| format!("naming the export {}", o.out.display()))?;

    let total: u64 = counts.values().sum();
    let size = std::fs::metadata(&o.out).map(|m| m.len()).unwrap_or(0);
    println!(
        "exported {} tables, {total} rows, to {} ({}; {})",
        counts.len(),
        o.out.display(),
        human_size(size),
        if key.is_some() { "sealed with DUCTUS_SECRET_KEY" } else { "NOT sealed: keep it like a password file" }
    );
    for (table, n) in counts.iter().filter(|(_, n)| **n > 0) {
        println!("  {table:<24} {n}");
    }
    println!("next: on the new database, `ductus import {}`, then start the engine there", o.out.display());
    Ok(())
}

/// The file after its first line: sealed, or (`--unsealed`) not.
enum Body {
    Sealed(sealed::SealWriter<BufWriter<std::fs::File>>),
    Plain(BufWriter<std::fs::File>),
}

impl Body {
    /// Write what's left (a sealed stream's last part) and flush.
    fn finish(self) -> std::io::Result<()> {
        let mut file = match self {
            Body::Sealed(w) => w.finish()?,
            Body::Plain(w) => w,
        };
        file.flush()?;
        file.into_inner().map_err(|e| e.into_error())?.sync_all()
    }
}

impl Write for Body {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        match self {
            Body::Sealed(w) => w.write(data),
            Body::Plain(w) => w.write(data),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Body::Sealed(w) => w.flush(),
            Body::Plain(w) => w.flush(),
        }
    }
}

/// A file only its owner can read (on Unix; on Windows the folder's permissions apply).
fn create_private(path: &Path) -> Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path).with_context(|| format!("creating {}", path.display()))
}

fn human_size(bytes: u64) -> String {
    match bytes {
        b if b >= 1 << 30 => format!("{:.1} GB", b as f64 / (1u64 << 30) as f64),
        b if b >= 1 << 20 => format!("{:.1} MB", b as f64 / (1u64 << 20) as f64),
        b if b >= 1 << 10 => format!("{:.1} KB", b as f64 / 1024.0),
        b => format!("{b} bytes"),
    }
}

/// An export file, opened: its header, and its lines.
struct Opened {
    header: Header,
    lines: Box<dyn BufRead>,
}

fn open(path: &Path) -> Result<Opened> {
    let file = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut file = BufReader::new(file);
    let mut first = String::new();
    file.read_line(&mut first).with_context(|| format!("reading {}", path.display()))?;
    let header_line = first.trim_end_matches('\n');
    let header: Header = serde_json::from_str(header_line)
        .map_err(|_| anyhow::anyhow!("{} isn't a Ductus export (`ductus export` writes one)", path.display()))?;
    if header.ductus_export > FORMAT {
        bail!(
            "{} was written by a newer Ductus ({}): import it with that version or newer",
            path.display(),
            header.engine
        );
    }
    let body: Box<dyn Read> = match &header.sealed {
        Some(prefix) => {
            let key = key().with_context(|| {
                format!(
                    "{} is sealed with its engine's {KEY_VAR}: set {KEY_VAR} to that engine's key (the new engine needs \
                     it too: people's second factors are sealed with it)",
                    path.display()
                )
            })?;
            let prefix: [u8; 7] = unhex(prefix)
                .and_then(|p| p.try_into().ok())
                .with_context(|| format!("{}'s first line is damaged", path.display()))?;
            Box::new(sealed::SealReader::new(file, &key, prefix, header_line.as_bytes())?)
        }
        None => Box::new(file),
    };
    Ok(Opened { header, lines: Box::new(BufReader::new(flate2::read::GzDecoder::new(body))) })
}

/// One table's part of the file, as it's read.
#[derive(Deserialize)]
struct TableStart {
    name: String,
    columns: Vec<String>,
}

/// Up to `PAGE` rows of one table.
struct Page {
    table: String,
    columns: Vec<String>,
    rows: Vec<String>,
}

/// An export's contents, read a page at a time and checked as they go: its end must come, last,
/// and count what came before it; people's second factors must open with this key.
struct Pages {
    lines: std::io::Lines<Box<dyn BufRead>>,
    /// A table's start or the end, read while a page was being filled: the next call's first.
    pending: Option<String>,
    key: Option<String>,
    current: Option<TableStart>,
    rows: BTreeMap<String, u64>,
    ended: bool,
    /// People whose second factor doesn't open with this key.
    closed: Vec<String>,
}

impl Pages {
    fn new(opened: Opened) -> Self {
        Self {
            lines: opened.lines.lines(),
            pending: None,
            key: key(),
            current: None,
            rows: BTreeMap::new(),
            ended: false,
            closed: Vec::new(),
        }
    }

    /// The next page, or None at the end (checked to be whole).
    fn next(&mut self) -> Result<Option<Page>> {
        let mut rows = Vec::new();
        loop {
            let line = match self.pending.take() {
                Some(line) => line,
                None => match self.lines.next() {
                    Some(line) => line.map_err(|e| anyhow::anyhow!("the export can't be read: {e}"))?,
                    None if self.ended => return Ok(None),
                    None => bail!("the export was cut short (its end is missing): export again"),
                },
            };
            if self.ended {
                bail!("the export has more after its end: it was changed");
            }
            if line.starts_with('#') {
                if !rows.is_empty() {
                    self.pending = Some(line);
                    return Ok(Some(self.page(rows)));
                }
                if let Some(rest) = line.strip_prefix("#table ") {
                    let t: TableStart =
                        serde_json::from_str(rest).context("the export is damaged (a table's start)")?;
                    self.rows.insert(t.name.clone(), 0);
                    self.current = Some(t);
                } else if let Some(rest) = line.strip_prefix("#end ") {
                    let end: Value = serde_json::from_str(rest).context("the export is damaged (its end)")?;
                    let said: BTreeMap<String, u64> =
                        serde_json::from_value(end["rows"].clone()).context("the export is damaged (its end)")?;
                    if said != self.rows {
                        bail!("the export is damaged: it has other rows than its end counts");
                    }
                    self.ended = true;
                } else {
                    bail!("the export is damaged (a line it doesn't know)");
                }
                continue;
            }
            let Some(t) = &self.current else { bail!("the export is damaged (a row before any table)") };
            *self.rows.get_mut(&t.name).expect("counted from the table's start") += 1;
            if t.name == "users" {
                check_second_factor(&line, self.key.as_deref(), &mut self.closed)?;
            }
            rows.push(line);
            if rows.len() == PAGE {
                return Ok(Some(self.page(rows)));
            }
        }
    }

    fn page(&self, rows: Vec<String>) -> Page {
        let t = self.current.as_ref().expect("rows come after a table's start");
        Page { table: t.name.clone(), columns: t.columns.clone(), rows }
    }
}

/// A person's second factor must open with the key the new engine will have, or they can't sign
/// in with it there: found before anything is written.
fn check_second_factor(row: &str, key: Option<&str>, closed: &mut Vec<String>) -> Result<()> {
    let user: Value = serde_json::from_str(row).context("the export is damaged (a user)")?;
    let Some(sealed_key) = user["second_factor_key"].as_str() else { return Ok(()) };
    let name = user["username"].as_str().unwrap_or("?").to_string();
    let id = user["id"].as_i64().unwrap_or(0) as i32;
    let opens = match (key, unhex(sealed_key)) {
        (Some(key), Some(bytes)) => totp::open(key, id, &bytes).is_ok(),
        _ => false,
    };
    if !opens {
        closed.push(name);
    }
    Ok(())
}

/// `ductus import`.
pub async fn import(database_url: Option<&str>, file: &Path, check: bool) -> Result<()> {
    // First the whole file, read and checked, before anything is written: a damaged or cut file,
    // or a key that won't open people's second factors, stops here.
    let opened = open(file)?;
    let schema = opened.header.schema;
    let latest = ductus_store::latest_schema();
    if schema > latest {
        bail!(
            "{} is from a newer engine ({}, migration {schema:04}; this version's last is {latest:04}): import it with \
             that version or newer",
            file.display(),
            opened.header.engine
        );
    }
    let about = format!(
        "{} from {} (Ductus {}, migration {schema:04}, {})",
        file.display(),
        opened.header.database,
        opened.header.engine,
        opened.header.exported_at.format("%Y-%m-%d %H:%M UTC")
    );
    let mut pages = Pages::new(opened);
    while pages.next()?.is_some() {}
    if !pages.closed.is_empty() {
        bail!(
            "{} people's second factors don't open with this {KEY_VAR} ({}): the new engine must have the old one's \
             key. Set {KEY_VAR} to it and run this again",
            pages.closed.len(),
            pages.closed.join(", ")
        );
    }
    let (tables, total) = (pages.rows.len(), pages.rows.values().sum::<u64>());
    if check {
        println!("{about}: whole and readable, {tables} tables, {total} rows");
        for (table, n) in pages.rows.iter().filter(|(_, n)| **n > 0) {
            println!("  {table:<24} {n}");
        }
        return Ok(());
    }

    let database_url = database_url.context("set DUCTUS_DATABASE_URL to the new database (or pass --database-url)")?;
    let store = Store::connect_read_only(database_url).await?;
    if let Some(what) = store.not_new(schema).await? {
        bail!(
            "this database has {what}. An import goes into a new database, before any engine starts on it: make one \
             (`createdb`, or your service's console) and point DUCTUS_DATABASE_URL at it"
        );
    }
    store.migrate_to(Some(schema)).await.context("making the tables, as the export's version had them")?;
    let mut import = store.begin_import().await?;
    let mut pages = Pages::new(open(file)?);
    let written = async {
        while let Some(page) = pages.next()? {
            import.insert(&page.table, &page.columns, &page.rows).await?;
        }
        anyhow::Ok(())
    }
    .await;
    if let Err(e) = written {
        return Err(e).context("importing (nothing was written: run it again once fixed)");
    }
    import.finish().await?;
    store.migrate_to(None).await.context("applying this version's later migrations to what was imported")?;
    let who = os_user();
    store
        .record(&Audit::new(By::cli(&who), "engine.import").detail(json!({
            "from": about, "rows": total, "schema": schema,
        })))
        .await?;
    println!("imported {about}: {tables} tables, {total} rows");
    println!("next: start the engine on this database (its first start sets up retention, lanes and partitions)");
    Ok(())
}
