//! The run's record on disk: 16 bytes for every message acknowledged and every message that
//! arrived, in the order it happened. Nothing is counted anywhere else, so a restart (ours or the
//! machine's) reads it back and goes on, and the report can be made again at any time.
//!
//! A record is written before the receiver answers. It reaches the disk itself within a second: a
//! power cut on this machine can lose that second, and its messages then count as lost. (This
//! program crashing loses nothing.)

use crate::plan::Plan;
use crate::tally::Tally;
use anyhow::{Context, Result};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    /// The engine acknowledged it, after `tries`.
    Acked { tries: u8 },
    /// It reached the receiver.
    Arrived { whole: bool },
    /// Something reached the receiver that no feed sent.
    Stranger,
    /// This program started (lane and number: 0).
    Started,
    /// The receiver that goes down went down, or came back.
    Down(bool),
    /// The run's time is over, and it waited for the last messages.
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record {
    pub what: What,
    pub lane: u16,
    pub seq: u32,
    /// Milliseconds into the run (32 bits: 49 days).
    pub at: u32,
    /// From its first try to its ACK (`Acked`) or to here (`Arrived`), in milliseconds.
    pub took: u32,
}

const SIZE: usize = 16;

impl Record {
    /// A record about no message in particular.
    pub fn note(what: What, at: u32) -> Self {
        Self { what, lane: 0, seq: 0, at, took: 0 }
    }

    fn encode(&self) -> [u8; SIZE] {
        let (kind, detail) = match self.what {
            What::Acked { tries } => (1, tries),
            What::Arrived { whole } => (2, u8::from(whole)),
            What::Stranger => (3, 0),
            What::Started => (4, 0),
            What::Down(down) => (5, u8::from(down)),
            What::Ended => (6, 0),
        };
        let mut b = [0; SIZE];
        (b[0], b[1]) = (kind, detail);
        b[2..4].copy_from_slice(&self.lane.to_le_bytes());
        b[4..8].copy_from_slice(&self.seq.to_le_bytes());
        b[8..12].copy_from_slice(&self.at.to_le_bytes());
        b[12..16].copy_from_slice(&self.took.to_le_bytes());
        b
    }

    fn decode(b: &[u8; SIZE]) -> Option<Self> {
        let four = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        let what = match b[0] {
            1 => What::Acked { tries: b[1] },
            2 => What::Arrived { whole: b[1] == 1 },
            3 => What::Stranger,
            4 => What::Started,
            5 => What::Down(b[1] == 1),
            6 => What::Ended,
            _ => return None,
        };
        Some(Self { what, lane: u16::from_le_bytes([b[2], b[3]]), seq: four(4), at: four(8), took: four(12) })
    }
}

fn file(dir: &Path) -> PathBuf {
    dir.join("journal.bin")
}

/// Every whole record in the run's journal, in order, also while the run goes on. Gives how many.
pub fn read(dir: &Path, mut each: impl FnMut(Record)) -> Result<u64> {
    let path = file(dir);
    let mut input =
        BufReader::with_capacity(1 << 20, File::open(&path).with_context(|| format!("opening {}", path.display()))?);
    let mut b = [0; SIZE];
    let mut records = 0;
    loop {
        match input.read_exact(&mut b) {
            Ok(()) => {}
            // The end, or a record half written when the machine stopped.
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(records),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        }
        let record = Record::decode(&b)
            .with_context(|| format!("{} is damaged at record {records} (kind {})", path.display(), b[0]))?;
        each(record);
        records += 1;
    }
}

enum Ask {
    Write(Record, oneshot::Sender<()>),
    Status(oneshot::Sender<(String, bool)>),
}

/// The one writer's other end: clone it freely.
#[derive(Clone)]
pub struct Journal(Sender<Ask>);

impl Journal {
    /// Open (or start) the run's journal. Gives each lane's next number too: where it goes on.
    pub fn open(dir: &Path, plan: &Plan) -> Result<(Self, Vec<u32>)> {
        let path = file(dir);
        let mut tally = Tally::new(plan);
        let records = if path.exists() { read(dir, |r| tally.add(&r))? } else { 0 };
        // `write`, not only `append`: Windows cuts a file only for a handle that may write all of it.
        let mut out = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(false)
            .open(&path)
            .with_context(|| format!("opening {}", path.display()))?;
        out.set_len(records * SIZE as u64).context("cutting off a half-written record")?;
        std::io::Seek::seek(&mut out, std::io::SeekFrom::End(0))?;
        let next = tally.acked.clone();
        let (ask, asked) = channel();
        std::thread::spawn(move || {
            // Without its record a run proves nothing: stop at once, loudly.
            if let Err(e) = write(out, tally, &asked) {
                eprintln!("the journal can't be written, stopping: {e}");
                std::process::exit(1);
            }
        });
        Ok((Self(ask), next))
    }

    /// Write a record; returns once it's written.
    pub async fn write(&self, record: Record) {
        let (done, written) = oneshot::channel();
        let _ = self.0.send(Ask::Write(record, done));
        let _ = written.await;
    }

    /// The count so far in a line, and whether everything acknowledged has arrived.
    pub async fn status(&self) -> (String, bool) {
        let (answer, answered) = oneshot::channel();
        let _ = self.0.send(Ask::Status(answer));
        answered.await.unwrap_or_default()
    }
}

/// The writer: takes what's waiting, writes it in one go, then answers.
fn write(mut out: File, mut tally: Tally, asked: &Receiver<Ask>) -> std::io::Result<()> {
    let (mut bytes, mut done) = (Vec::new(), Vec::new());
    let (mut synced, mut dirty) = (Instant::now(), false);
    loop {
        let mut next = match asked.recv_timeout(Duration::from_secs(1)) {
            Ok(ask) => Some(ask),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return out.sync_data(),
        };
        while let Some(ask) = next {
            match ask {
                Ask::Write(record, answer) => {
                    tally.add(&record);
                    bytes.extend_from_slice(&record.encode());
                    done.push(answer);
                }
                Ask::Status(answer) => {
                    let _ = answer.send((tally.line(), tally.waiting() == 0));
                }
            }
            next = if done.len() < 4096 { asked.try_recv().ok() } else { None };
        }
        if !bytes.is_empty() {
            out.write_all(&bytes)?;
            bytes.clear();
            dirty = true;
            for answer in done.drain(..) {
                let _ = answer.send(());
            }
        }
        if dirty && synced.elapsed() >= Duration::from_secs(1) {
            out.sync_data()?;
            (synced, dirty) = (Instant::now(), false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::tests::plan;

    #[test]
    fn records_come_back() {
        for what in [
            What::Acked { tries: 3 },
            What::Arrived { whole: true },
            What::Arrived { whole: false },
            What::Stranger,
            What::Started,
            What::Down(true),
            What::Ended,
        ] {
            let r = Record { what, lane: 1013, seq: 104_000_000, at: 864_000_000, took: 70_000 };
            assert_eq!(Record::decode(&r.encode()), Some(r));
        }
        assert_eq!(Record::decode(&[9; SIZE]), None);
    }

    #[tokio::test]
    async fn a_restart_goes_on_where_it_was_past_a_half_written_record() {
        let dir = std::env::temp_dir().join(format!("ductus-soak-journal-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let acked = |seq| Record { what: What::Acked { tries: 1 }, lane: 5, seq, at: seq, took: 1 };
        let (journal, next) = Journal::open(&dir, &plan()).unwrap();
        assert_eq!(next[5], 0);
        journal.write(acked(0)).await;
        journal.write(acked(1)).await;
        drop(journal);
        File::options().append(true).open(file(&dir)).unwrap().write_all(&[1, 1, 5]).unwrap();

        let (journal, next) = Journal::open(&dir, &plan()).unwrap();
        assert_eq!(next[5], 2);
        journal.write(acked(2)).await;
        let mut seen = Vec::new();
        read(&dir, |r| seen.push(r.seq)).unwrap();
        assert_eq!(seen, [0, 1, 2]);
        drop(journal);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
