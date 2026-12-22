//! File and SFTP sources: watch a folder, store each file (or each record in it), then move or
//! delete the file.
//!
//! Persist before acknowledge, for files: a file is moved or deleted only after everything in it
//! is committed. Records are stored in batches, each committed together with the byte offset it
//! reached (`source_state`), so a crash mid-file resumes at that offset with no record lost or
//! stored twice. The last batch also marks the file done, so a crash before the move doesn't
//! read the file again either.
//!
//! With `pgp:` (0.7.8.1), each file is first decrypted and its signature checked, into a
//! temporary file only this account can read, deleted after; records and offsets are then the
//! decrypted text's (a resume decrypts again and seeks: ciphertext can't be entered midway).
//! Nothing is stored until the whole file checks out. A file that doesn't (not for our key, not
//! signed by theirs, damaged) is stored once, as received, quarantined with why, and moved or
//! deleted like any other: the files after it aren't held up by one that will never open.

use crate::gate::Closed;
use crate::ingest::Intake;
use crate::sftp::{self, Connection};
use anyhow::{Context, Result, bail};
use ductus_core::InterfaceConfig;
use ductus_core::config::{After, FileSource, Source, Split};
use ductus_core::format::Format;
use ductus_core::resources::SftpServer;
use ductus_core::split::{Records, Splitter};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, BufReader};

/// Records per transaction: big enough that commits don't dominate, small enough that a crash
/// re-reads little.
const BATCH_RECORDS: usize = 500;
const BATCH_BYTES: usize = 4 << 20;
/// Unsplit files become one message each; Postgres caps a value at 1 GB, and messages that big
/// would hurt everything else. Bigger files are left in place with an error.
const MAX_WHOLE_FILE: u64 = 256 << 20;
/// How long a repeated pickup error stays out of the log.
const QUIET: std::time::Duration = std::time::Duration::from_secs(60);

pub trait ReadSeek: AsyncRead + AsyncSeek + Unpin + Send {}
impl<T: AsyncRead + AsyncSeek + Unpin + Send> ReadSeek for T {}

#[derive(Debug, Clone)]
struct Entry {
    name: String,
    size: u64,
    /// Modification time, nanoseconds since 1970 (SFTP has seconds only).
    modified: i64,
}

/// Where the files are: a local folder or an SFTP server.
enum Backend {
    Local { dir: PathBuf, archive: PathBuf },
    Sftp { connection: Box<Connection>, dir: String, archive: String },
}

impl Backend {
    async fn list(&mut self) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        match self {
            Backend::Local { dir, .. } => {
                let mut read =
                    tokio::fs::read_dir(&*dir).await.with_context(|| format!("reading {}", dir.display()))?;
                while let Some(e) = read.next_entry().await? {
                    let Ok(meta) = e.metadata().await else { continue }; // deleted meanwhile
                    // The entry's own metadata, not its target's: a symbolic link isn't a file.
                    if !meta.is_file() {
                        continue;
                    }
                    let modified = meta
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_nanos() as i64);
                    entries.push(Entry {
                        name: e.file_name().to_string_lossy().into_owned(),
                        size: meta.len(),
                        modified,
                    });
                }
            }
            Backend::Sftp { connection, dir, .. } => {
                for e in
                    connection.sftp().await?.read_dir(dir.as_str()).await.with_context(|| format!("reading {dir}"))?
                {
                    // Regular files only, as in a local folder: READDIR's attributes are the
                    // entry's own (lstat), so a link is a link. `file_type()` compares the whole
                    // type; russh-sftp 3's `is_regular()` didn't (a link passed), so not that.
                    let meta = e.metadata();
                    // A server may leave the type out (the draft lets it): taken as a file, since
                    // passing it over would be silent and opening a folder isn't.
                    if meta.permissions.is_some() && !e.file_type().is_file() {
                        continue;
                    }
                    let modified = i64::from(meta.mtime.unwrap_or(0)) * 1_000_000_000;
                    entries.push(Entry { name: e.file_name(), size: meta.size.unwrap_or(0), modified });
                }
            }
        }
        Ok(entries)
    }

    /// The file's path on this machine (a local folder's); None on SFTP.
    fn local(&self, name: &str) -> Option<PathBuf> {
        match self {
            Backend::Local { dir, .. } => Some(dir.join(name)),
            Backend::Sftp { .. } => None,
        }
    }

    async fn open(&mut self, name: &str) -> Result<Box<dyn ReadSeek>> {
        Ok(match self {
            Backend::Local { dir, .. } => Box::new(tokio::fs::File::open(dir.join(name)).await?),
            Backend::Sftp { connection, dir, .. } => {
                Box::new(connection.sftp().await?.open(sftp::join(dir, name)).await.with_context(|| {
                    format!("opening {name} (on a Windows server, a file its writer still has open is locked)")
                })?)
            }
        })
    }

    /// Move a processed file into the archive folder (created if needed). A file of the same
    /// name already there is kept: the new one gets a timestamp added to its name.
    async fn archive(&mut self, name: &str) -> Result<()> {
        let stamp = || chrono::Local::now().format("%Y%m%d%H%M%S%3f").to_string();
        match self {
            Backend::Local { dir, archive } => {
                tokio::fs::create_dir_all(&*archive)
                    .await
                    .with_context(|| format!("creating {}", archive.display()))?;
                let mut target = archive.join(name);
                if tokio::fs::try_exists(&target).await? {
                    target = archive.join(format!("{name}.{}", stamp()));
                }
                tokio::fs::rename(dir.join(name), &target)
                    .await
                    .with_context(|| format!("moving {name} to the archive"))
            }
            Backend::Sftp { connection, dir, archive } => {
                let sftp = connection.sftp().await?;
                if sftp::exists(sftp, archive).await? == Some(false) {
                    sftp.create_dir(archive.as_str()).await.with_context(|| format!("creating {archive}"))?;
                }
                let mut target = sftp::join(archive, name);
                if sftp::exists(sftp, &target).await? == Some(true) {
                    target = sftp::join(archive, &format!("{name}.{}", stamp()));
                }
                sftp.rename(sftp::join(dir, name), target)
                    .await
                    .with_context(|| format!("moving {name} to the archive"))
            }
        }
    }

    async fn delete(&mut self, name: &str) -> Result<()> {
        match self {
            Backend::Local { dir, .. } => tokio::fs::remove_file(dir.join(name)).await?,
            Backend::Sftp { connection, dir, .. } => {
                let gone = connection.sftp().await?.remove_file(sftp::join(dir, name)).await;
                gone.with_context(|| format!("deleting {name}"))?
            }
        }
        Ok(())
    }

    fn reset(&mut self) {
        if let Backend::Sftp { connection, .. } = self {
            connection.reset();
        }
    }
}

/// Progress through one file, saved with each batch.
#[derive(Debug, Default, Serialize, Deserialize)]
struct FileState {
    size: u64,
    modified: i64,
    /// Byte offset reached: everything before it is stored.
    offset: u64,
    records: u64,
    /// Everything is stored; only the move/delete is left.
    done: bool,
}

pub struct FileWatcher {
    intake: Arc<Intake>,
    source: FileSource,
    backend: Backend,
    splitter: Option<Splitter>,
    /// Size and time of each candidate at the last look: unchanged across two looks = ready.
    last_seen: HashMap<String, (u64, i64)>,
    /// Files that can't be processed (too big), reported once and left in place.
    refused: HashSet<(String, u64)>,
    /// Whether this engine holds its interfaces: pickup waits while it doesn't (`ownership`).
    ownership: Arc<crate::ownership::Ownership>,
    /// `pgp:`: each file decrypted and its signature checked before it's read.
    opener: Option<crate::pgp::Opener>,
}

/// A file with `pgp:`, opened.
enum Opened {
    /// Its decrypted text, in a temporary file without a name, and its size.
    Text(std::fs::File, u64),
    /// It can't be taken, and why, and the file as received.
    Refused(String, Received),
}

/// A sealed file as received: in the folder, or (from SFTP) copied to a temporary file without a
/// name.
enum Received {
    At(PathBuf),
    Copy(std::fs::File),
}

/// A temporary file the system removes when its last handle closes, however the engine ends, so
/// a killed engine leaves no decrypted text behind: on Linux it has no name (`O_TMPFILE`), on
/// Windows a random one, opened delete-on-close. Before 1.0.0 these were ordinary files
/// (`ductus-pgp-…`), deleted by the engine, and a kill left one.
fn unnamed() -> Result<std::fs::File> {
    unnamed_in(&std::env::temp_dir())
}

fn unnamed_in(dir: &Path) -> Result<std::fs::File> {
    tempfile::tempfile_in(dir).with_context(|| format!("making a temporary file in {}", dir.display()))
}

/// What `from` gives, in a temporary file without a name (`dir`: the system's temporary folder).
async fn copied(mut from: impl AsyncRead + Unpin, dir: &Path) -> Result<std::fs::File> {
    use tokio::io::AsyncWriteExt;
    let copy = unnamed_in(dir)?;
    let mut to = tokio::fs::File::from_std(copy.try_clone().context("opening the temporary file")?);
    tokio::io::copy(&mut from, &mut to).await?;
    to.flush().await?;
    Ok(copy)
}

/// Another handle to `file`, at its start (handles share their position).
fn from_start(file: &std::fs::File) -> Result<std::fs::File> {
    use std::io::{Seek, SeekFrom};
    let mut again = file.try_clone().context("opening the temporary file again")?;
    again.seek(SeekFrom::Start(0)).context("going back to the temporary file's start")?;
    Ok(again)
}

impl FileWatcher {
    /// For `config`'s `file` or `sftp` source (the interface's settings now: a deploy in place may
    /// have changed its source since `intake` was made). `server` is the SFTP server from
    /// resources.yaml. `opener`: the source's `pgp:`, its keys loaded.
    pub fn new(
        config: &InterfaceConfig,
        intake: Arc<Intake>,
        server: Option<SftpServer>,
        ownership: Arc<crate::ownership::Ownership>,
        opener: Option<crate::pgp::Opener>,
    ) -> Result<Self> {
        let (Source::File(source) | Source::Sftp(source)) = &config.source else {
            bail!("interface `{}` doesn't have a file source", config.name)
        };
        let backend = match (&config.source, server) {
            (Source::Sftp(_), Some(server)) => Backend::Sftp {
                connection: Box::new(Connection::new(source.server.as_deref().unwrap_or_default(), server)),
                dir: source.dir.clone(),
                archive: source.archive(),
            },
            (Source::Sftp(_), None) => bail!("interface `{}`: SFTP server not found", config.name),
            _ => Backend::Local { dir: config.dir.join(&source.dir), archive: config.dir.join(source.archive()) },
        };
        let splitter = (source.split == Split::Records).then_some(match &config.format {
            Format::Hl7 => Splitter::Hl7,
            Format::Csv(options) => Splitter::Csv { header: options.header },
            _ => Splitter::Lines,
        });
        Ok(Self {
            intake,
            source: source.clone(),
            backend,
            splitter,
            last_seen: HashMap::new(),
            refused: HashSet::new(),
            ownership,
            opener,
        })
    }

    fn name(&self) -> &str {
        self.intake.name()
    }

    pub async fn run(mut self) {
        let what = match &self.backend {
            Backend::Local { dir, .. } => dir.display().to_string(),
            Backend::Sftp { connection: _, dir, .. } => format!("sftp:{dir}"),
        };
        tracing::debug!(interface = %self.name(), dir = %what, pattern = %self.source.pattern, "watching for files");
        let mut ticker = tokio::time::interval(self.source.poll);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The same error on every look (server down, wrong password) is logged once a minute.
        let mut last_error: Option<(String, std::time::Instant)> = None;
        loop {
            ticker.tick().await;
            if !self.intake.gate.is_open() {
                // Draining: a file being read stopped between batches, its progress saved.
                self.intake.gate.opened().await;
                continue;
            }
            if !self.ownership.leads(self.intake.name()) {
                // Cut off from the database: another engine may be picking these files up soon.
                // In a cluster: another member owns the interface, and picks them up.
                self.ownership.until_leads(self.intake.name()).await;
                continue;
            }
            match self.poll().await {
                Ok(()) => {
                    if last_error.take().is_some() {
                        tracing::info!(interface = %self.name(), "file pickup working again");
                    }
                }
                Err(e) if e.root_cause().is::<Closed>() => {}
                Err(e) => {
                    // Nothing is lost: the file stays where it is and its progress is saved.
                    let error = format!("{e:#}");
                    let repeat = last_error.as_ref().is_some_and(|(last, at)| *last == error && at.elapsed() < QUIET);
                    if !repeat {
                        tracing::warn!(interface = %self.name(), %error, "file pickup failed; will retry");
                        last_error = Some((error, std::time::Instant::now()));
                    }
                    self.backend.reset();
                }
            }
        }
    }

    /// One look at the folder: process every file that's ready, oldest first.
    async fn poll(&mut self) -> Result<()> {
        let entries = self.backend.list().await?;
        let names: HashSet<String> = entries.iter().map(|e| e.name.clone()).collect();
        let marker = self.source.marker.clone();
        let mut seen = HashMap::new();
        let mut ready = Vec::new();
        for e in entries {
            if e.name.starts_with('.')
                || marker.as_deref().is_some_and(|m| e.name.ends_with(m))
                || !ductus_core::glob(&self.source.pattern, &e.name)
            {
                continue;
            }
            let is_ready = match &marker {
                Some(m) => names.contains(&format!("{}{m}", e.name)),
                None => self.last_seen.get(&e.name) == Some(&(e.size, e.modified)),
            };
            seen.insert(e.name.clone(), (e.size, e.modified));
            if is_ready {
                ready.push(e);
            }
        }
        self.last_seen = seen;
        ready.sort_by(|a, b| (a.modified, &a.name).cmp(&(b.modified, &b.name)));
        for e in ready {
            if self.refused.contains(&(e.name.clone(), e.size)) {
                continue;
            }
            // Stop at the first failure: later files wait, so files are taken in order.
            self.process(&e).await.with_context(|| format!("file {}", e.name))?;
            self.last_seen.remove(&e.name);
        }
        Ok(())
    }

    async fn process(&mut self, e: &Entry) -> Result<()> {
        let key = format!("file:{}", e.name);
        let store = self.intake.store().clone();
        let saved: Option<FileState> = match store.source_state(self.name(), &key).await? {
            Some(json) => Some(serde_json::from_str(&json).context("reading saved file progress")?),
            None => None,
        };
        let mut state = match saved {
            Some(s) if (s.size, s.modified) == (e.size, e.modified) => {
                if s.offset > 0 && !s.done {
                    tracing::info!(interface = %self.name(), file = %e.name, offset = s.offset, records = s.records, "resuming a partly read file");
                }
                s
            }
            Some(_) => {
                tracing::warn!(interface = %self.name(), file = %e.name, "file changed since it was partly read; reading it from the start");
                FileState { size: e.size, modified: e.modified, ..Default::default() }
            }
            None => FileState { size: e.size, modified: e.modified, ..Default::default() },
        };

        if !state.done {
            let started = std::time::Instant::now();
            // With `pgp:`, the decrypted text is what's read (kept until the file is stored).
            let (text, size) = match &self.opener {
                None => (None, e.size),
                Some(opener) => match self.open_sealed(e, opener.clone()).await? {
                    Opened::Text(file, size) => (Some(file), size),
                    Opened::Refused(why, received) => {
                        if !self.quarantine(e, &key, &mut state, &why, &received).await? {
                            return Ok(()); // too big to store: left in place
                        }
                        return self.finish(e, &key).await;
                    }
                },
            };
            if self.splitter.is_none() && size > MAX_WHOLE_FILE {
                tracing::error!(
                    interface = %self.name(), file = %e.name, size,
                    "file is over {} MB; left in place. Use `split: records` to read it record by record",
                    MAX_WHOLE_FILE >> 20
                );
                self.refused.insert((e.name.clone(), e.size));
                return Ok(());
            }
            let reader: Box<dyn ReadSeek> = match &text {
                Some(file) => Box::new(tokio::fs::File::from_std(from_start(file)?)),
                None => self.backend.open(&e.name).await?,
            };
            let stored = match self.splitter {
                Some(splitter) => self.read_records(reader, splitter, &key, &mut state).await?,
                None => self.read_whole(reader, size, &key, &mut state).await?,
            };
            let seconds = started.elapsed().as_secs_f64();
            if state.records == 0 {
                // Never silent: an empty file is usually a writer that failed or lost power before
                // its data reached the disk (the soak's hard reset left three, their messages gone).
                tracing::warn!(
                    interface = %self.name(), file = %e.name, after = match self.source.after { After::Move => "move", After::Delete => "delete" },
                    "file is empty (or only whitespace): nothing stored from it; it goes as `after` says. \
                     If its sender should have written something, ask it to send again"
                );
            } else {
                tracing::info!(
                    interface = %self.name(), file = %e.name, records = state.records, queued = stored,
                    seconds = format!("{seconds:.2}"), "file stored"
                );
            }
        }
        self.finish(e, &key).await
    }

    /// Everything in the file is stored: move or delete it (and its marker), then forget its
    /// progress.
    async fn finish(&mut self, e: &Entry, key: &str) -> Result<()> {
        let store = self.intake.store().clone();
        match self.source.after {
            After::Move => self.backend.archive(&e.name).await?,
            After::Delete => self.backend.delete(&e.name).await?,
        }
        if let Some(marker) = &self.source.marker {
            self.backend.delete(&format!("{}{marker}", e.name)).await?;
        }
        store.delete_source_state(self.name(), key).await?;
        Ok(())
    }

    /// Decrypt `e` and check its signature, into a temporary file. An error (the SFTP server
    /// went away, this machine's disk is full) is tried again at the next look; a file that
    /// isn't what `pgp:` asks for is `Refused`.
    async fn open_sealed(&mut self, e: &Entry, opener: crate::pgp::Opener) -> Result<Opened> {
        // A file on SFTP is copied here first: what's read and what may be quarantined is one copy.
        let received = match self.backend.local(&e.name) {
            Some(path) => Received::At(path),
            None => {
                let from = self.backend.open(&e.name).await?;
                let copy =
                    copied(from, &std::env::temp_dir()).await.context("copying the file from the SFTP server")?;
                Received::Copy(copy)
            }
        };
        let input = match &received {
            Received::At(path) => std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?,
            Received::Copy(copy) => from_start(copy)?,
        };
        let text = unnamed()?;
        let to = text.try_clone().context("opening the temporary file")?;
        let opened = tokio::task::spawn_blocking(move || {
            let input = std::io::BufReader::with_capacity(256 << 10, input);
            opener.open(input, std::io::BufWriter::with_capacity(256 << 10, to))
        })
        .await
        .context("decrypting stopped")??;
        Ok(match opened {
            Ok(size) => Opened::Text(text, size),
            Err(refused) => Opened::Refused(refused.0, received),
        })
    }

    /// Store `e` as received, quarantined with `why` and its progress done; false if
    /// it's too big to store (left in place, as an unsplit file would be).
    async fn quarantine(
        &mut self,
        e: &Entry,
        key: &str,
        state: &mut FileState,
        why: &str,
        received: &Received,
    ) -> Result<bool> {
        let why = format!(
            "OpenPGP: {why}. Resending it won't help: fix the file or the key (resources.yaml `pgp:`), then put the archived file back in the folder"
        );
        if e.size > MAX_WHOLE_FILE {
            tracing::error!(interface = %self.name(), file = %e.name, error = %why, "file can't be opened and is too big to keep as a message; left in place");
            self.refused.insert((e.name.clone(), e.size));
            return Ok(false);
        }
        let payload = match received {
            Received::At(path) => tokio::fs::read(path).await.with_context(|| format!("reading {}", path.display()))?,
            Received::Copy(copy) => {
                let mut payload = Vec::new();
                tokio::fs::File::from_std(from_start(copy)?)
                    .read_to_end(&mut payload)
                    .await
                    .context("reading the copy of the file from the SFTP server")?;
                payload
            }
        };
        state.offset = e.size;
        state.records = 1;
        state.done = true;
        self.intake.accept_unreadable(&payload, &why, (key, &serde_json::to_string(state)?)).await?;
        tracing::warn!(interface = %self.name(), file = %e.name, error = %why, "file quarantined: it can't be opened; going on to the next file");
        Ok(true)
    }

    /// The whole file (`size` bytes, from `reader`) as one message.
    async fn read_whole(
        &mut self,
        mut reader: Box<dyn ReadSeek>,
        size: u64,
        key: &str,
        state: &mut FileState,
    ) -> Result<usize> {
        let mut data = Vec::with_capacity(size as usize);
        reader.read_to_end(&mut data).await?;
        let payloads = if data.iter().all(u8::is_ascii_whitespace) { vec![] } else { vec![data] };
        state.offset = size;
        state.records = payloads.len() as u64;
        state.done = true;
        let queued = self.intake.accept_batch(&payloads, Some((key, &serde_json::to_string(state)?))).await?;
        Ok(queued)
    }

    async fn read_records(
        &mut self,
        reader: Box<dyn ReadSeek>,
        splitter: Splitter,
        key: &str,
        state: &mut FileState,
    ) -> Result<usize> {
        let reader = BufReader::with_capacity(256 << 10, reader);
        let mut records = Records::open(reader, splitter, state.offset).await?;
        let mut batch = Vec::with_capacity(BATCH_RECORDS);
        let (mut bytes, mut queued) = (0, 0);
        loop {
            let record = records.next().await?;
            let end = record.is_none();
            if let Some(r) = record {
                bytes += r.payload.len();
                batch.push(r.payload);
                state.offset = r.end;
            }
            if end || batch.len() >= BATCH_RECORDS || bytes >= BATCH_BYTES {
                state.records += batch.len() as u64;
                state.done = end;
                queued += self.intake.accept_batch(&batch, Some((key, &serde_json::to_string(state)?))).await?;
                batch.clear();
                bytes = 0;
            }
            if end {
                return Ok(queued);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only regular files are listed: not a folder, and not a symbolic link even to a file (the
    /// SFTP backend follows the same rule; nuances/files.md).
    /// A sealed file's copy and its decrypted text: nothing left in the folder (nothing to see in
    /// it on Linux), and each reader starts at the beginning (the handles share one position).
    #[tokio::test]
    async fn temporary_files_have_no_name_and_read_from_their_start() {
        let dir = tempfile::tempdir().unwrap();
        let listed = || std::fs::read_dir(dir.path()).unwrap().count();
        let sealed = b"-----BEGIN PGP MESSAGE-----\n...".repeat(10_000);
        let copy = copied(&sealed[..], dir.path()).await.unwrap();
        #[cfg(target_os = "linux")]
        assert_eq!(listed(), 0, "no name in the folder while it's in use");
        for _ in 0..2 {
            let mut read = Vec::new();
            tokio::fs::File::from_std(from_start(&copy).unwrap()).read_to_end(&mut read).await.unwrap();
            assert_eq!(read, sealed);
        }
        drop(copy);
        assert_eq!(listed(), 0, "and nothing once it's dropped");
        assert!(unnamed_in(&dir.path().join("missing")).unwrap_err().to_string().contains("missing"));
    }

    #[tokio::test]
    async fn a_folder_lists_its_regular_files_only() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.hl7"), "MSH|^~\\&|").unwrap();
        std::fs::create_dir(dir.path().join("sub")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.path().join("a.hl7"), dir.path().join("link.hl7")).unwrap();
        let mut backend = Backend::Local { dir: dir.path().to_path_buf(), archive: dir.path().join("archive") };
        let names: Vec<String> = backend.list().await.unwrap().into_iter().map(|e| e.name).collect();
        assert_eq!(names, ["a.hl7"]);
    }

    /// A line of `servers` in DUCTUS_TEST_SFTP (`scripts/dev/sftp-servers.sh`, and
    /// `sftp-windows.ps1` for Windows's).
    struct Tested {
        name: String,
        dir: String,
        remarks: String,
        server: SftpServer,
    }

    fn other_servers() -> Vec<Tested> {
        let Ok(at) = std::env::var("DUCTUS_TEST_SFTP") else { return Vec::new() };
        let read = |file: &str| {
            std::fs::read_to_string(Path::new(&at).join(file)).unwrap_or_else(|e| panic!("{at}/{file}: {e}"))
        };
        let key = read("lab");
        let servers = read("servers");
        let only = std::env::var("DUCTUS_TEST_SFTP_ONLY").ok();
        let tested = servers.lines().filter(|l| !l.trim().is_empty()).map(|line| {
            let mut words = line.split_whitespace();
            let (name, address, dir) = (words.next().unwrap(), words.next().unwrap(), words.next().unwrap());
            let remarks = words.collect::<Vec<_>>().join(" ");
            let (host, port) = address.rsplit_once(':').unwrap();
            let user = remarks.split(' ').find_map(|r| r.strip_prefix("user=")).unwrap_or("lab");
            let yaml = serde_json::json!({
                "host": host, "port": port.parse::<u16>().unwrap(), "user": user, "private_key": key,
                "host_key": "any", "legacy_algorithms": remarks.contains("legacy"),
            });
            Tested { name: name.into(), dir: dir.into(), server: serde_json::from_value(yaml).unwrap(), remarks }
        });
        tested.filter(|t| only.as_ref().is_none_or(|o| *o == t.name)).collect()
    }

    /// A way to `to` that can be cut, as a firewall or a restarted server does.
    async fn cuttable(to: String) -> (u16, tokio::sync::broadcast::Sender<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (cut, _) = tokio::sync::broadcast::channel::<()>(1);
        let cuts = cut.clone();
        tokio::spawn(async move {
            while let Ok((mut from, _)) = listener.accept().await {
                let (to, mut cut) = (to.clone(), cuts.subscribe());
                tokio::spawn(async move {
                    let mut on = tokio::net::TcpStream::connect(to).await.unwrap();
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut from, &mut on) => {}
                        _ = cut.recv() => {}
                    }
                });
            }
        });
        (port, cut)
    }

    /// What a source and a destination do, against servers that fill SFTP's gaps differently:
    /// every step the same for all (docs/configure/resources.md lists them as tested).
    #[tokio::test]
    async fn works_with_other_servers() {
        for Tested { name, dir, remarks, server } in other_servers() {
            let step = |what: &str| println!("{name}: {what}");
            let connection = |server: &SftpServer| Connection::new(&name, server.clone());

            // Signing in with a password, a wrong one, and nothing the server takes.
            let with_password = |p: &str| SftpServer { password: Some(p.into()), private_key: None, ..server.clone() };
            if !remarks.contains("key-only") {
                step("password");
                connection(&with_password("Ductus-dev-1")).sftp().await.unwrap();
                let Err(err) = connection(&with_password("wrong")).sftp().await else { panic!("{name}: let in") };
                let err = format!("{err:#}");
                assert!(err.contains("refused the login for user `lab` (tried: password"), "{name}: {err}");
            }
            if server.legacy_algorithms {
                step("legacy algorithms refused unless asked for");
                let modern = SftpServer { legacy_algorithms: false, ..server.clone() };
                let Err(err) = connection(&modern).sftp().await else { panic!("{name}: connected") };
                let err = format!("{err:#}");
                assert!(
                    err.contains("offers only old algorithms (Kex: diffie-hellman-group14-sha1)")
                        && err.contains("set `legacy_algorithms: true`"),
                    "{name}: {err}"
                );
            }

            // Through a way that can be cut, with the key.
            let (port, cut) = cuttable(format!("{}:{}", server.host, server.port)).await;
            let through = SftpServer { host: "127.0.0.1".into(), port, ..server.clone() };
            step("key");
            let mut out = connection(&through);
            let archive = sftp::join(&dir, "archive");
            let mut backend = Backend::Sftp {
                connection: Box::new(connection(&through)),
                dir: dir.clone(),
                archive: archive.clone(),
            };

            step("a destination's write: a new file, then the same name again");
            out.put(&dir, "a b é.hl7", b"first", true).await.unwrap_or_else(|e| panic!("{name}: {e:#}"));
            out.put(&dir, "a b é.hl7", b"second, longer", true).await.unwrap_or_else(|e| panic!("{name}: {e:#}"));
            step("a temporary file left by a crash");
            {
                use tokio::io::AsyncWriteExt;
                let sftp = out.sftp().await.unwrap();
                let mut left = sftp.create(sftp::join(&dir, ".left.hl7.tmp")).await.unwrap();
                left.write_all(b"half of a much longer message").await.unwrap();
                left.shutdown().await.unwrap();
            }
            out.put(&dir, "left.hl7", b"whole", true).await.unwrap_or_else(|e| panic!("{name}: {e:#}"));

            step("listing");
            let sftp = out.sftp().await.unwrap();
            let sub = sftp::join(&dir, "sub");
            if sftp::exists(sftp, &sub).await.unwrap() == Some(false) {
                sftp.create_dir(&sub).await.unwrap();
            }
            let listed = backend.list().await.unwrap_or_else(|e| panic!("{name}: {e:#}"));
            let mut names: Vec<(&str, u64)> = listed.iter().map(|e| (e.name.as_str(), e.size)).collect();
            names.sort_unstable();
            assert_eq!(names, [("a b é.hl7", 14), ("left.hl7", 5)], "{name}: files only, with their sizes");
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
            for e in &listed {
                let age = now - e.modified / 1_000_000_000;
                assert!(age.abs() < 600, "{name}: {}'s time is {age} s ago", e.name);
            }

            step("archiving, also over the same name, and deleting");
            backend.archive("a b é.hl7").await.unwrap_or_else(|e| panic!("{name}: {e:#}"));
            out.put(&dir, "a b é.hl7", b"again", true).await.unwrap();
            backend.archive("a b é.hl7").await.unwrap_or_else(|e| panic!("{name}: {e:#}"));
            backend.delete("left.hl7").await.unwrap_or_else(|e| panic!("{name}: {e:#}"));
            assert!(backend.list().await.unwrap().is_empty(), "{name}");
            let sftp = out.sftp().await.unwrap();
            let archived: Vec<String> = sftp.read_dir(&archive).await.unwrap().map(|e| e.file_name()).collect();
            assert_eq!(archived.iter().filter(|n| n.starts_with("a b é.hl7")).count(), 2, "{name}: {archived:?}");
            for file in archived.iter().filter(|n| n.starts_with("a b é.hl7")) {
                sftp.remove_file(sftp::join(&archive, file)).await.unwrap();
            }

            // A server on this Windows machine: its writer, still at it, has the file locked.
            #[cfg(windows)]
            if let Some(local) = remarks.split(' ').find_map(|r| r.strip_prefix("local=")) {
                use std::os::windows::fs::OpenOptionsExt;
                step("a file its writer still has open");
                let path = Path::new(local).join("locked.hl7");
                let writer = std::fs::OpenOptions::new().write(true).create(true).share_mode(0).open(&path).unwrap();
                let Err(err) = backend.open("locked.hl7").await else { panic!("{name}: opened") };
                let err = format!("{err:#}");
                assert!(err.contains("opening locked.hl7 (on a Windows server, a file its writer"), "{err}");
                assert!(backend.archive("locked.hl7").await.is_err(), "{name}: moved away under its writer");
                drop(writer);
                backend.open("locked.hl7").await.unwrap();
                backend.delete("locked.hl7").await.unwrap();
            }

            step("a large file, there and back");
            let large: Vec<u8> = (0..24_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
            let started = std::time::Instant::now();
            out.put(&dir, "large.bin", &large, true).await.unwrap_or_else(|e| panic!("{name}: {e:#}"));
            let written = started.elapsed();
            let started = std::time::Instant::now();
            let mut back = Vec::new();
            let mut reader = backend.open("large.bin").await.unwrap();
            tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut back).await.unwrap();
            assert!(back == large, "{name}: {} bytes came back of {}", back.len(), large.len());
            println!("{name}: 24 MB written in {written:?}, read in {:?}", started.elapsed());
            drop(reader);

            step("reading on from the middle");
            let mut reader = backend.open("large.bin").await.unwrap();
            tokio::io::AsyncSeekExt::seek(&mut reader, std::io::SeekFrom::Start(20_000_000)).await.unwrap();
            back.clear();
            tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut back).await.unwrap();
            assert!(back == large[20_000_000..], "{name}");
            drop(reader);

            step("the connection cut while reading, then used again");
            let mut reader = backend.open("large.bin").await.unwrap();
            let mut some = vec![0; 100_000];
            tokio::io::AsyncReadExt::read_exact(&mut reader, &mut some).await.unwrap();
            cut.send(()).unwrap();
            let read = tokio::io::AsyncReadExt::read_to_end(&mut reader, &mut some);
            let read = tokio::time::timeout(std::time::Duration::from_secs(30), read).await;
            assert!(read.expect("a cut connection is noticed").is_err(), "{name}: a cut file looks whole");
            drop(reader);
            backend.reset();
            assert_eq!(backend.list().await.unwrap().len(), 1, "{name}");
            backend.delete("large.bin").await.unwrap();
        }
    }
}
