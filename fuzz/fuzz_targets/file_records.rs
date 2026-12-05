#![no_main]
//! A file's records (`ductus_core::split`): what a file or SFTP source reads from a partner's
//! file, as a stream. The first byte picks the splitter (lines, CSV with and without a header,
//! HL7) and the read buffer's size.
//!
//! Checks: no panic; resuming at a record's end (what the engine does after a restart) reads
//! exactly the records after it, so a restart neither loses nor repeats one.

#[path = "common.rs"]
#[allow(dead_code)]
mod common;

use common::now;
use ductus_core::split::{Records, Splitter};
use libfuzzer_sys::fuzz_target;
use std::io::Cursor;
use tokio::io::BufReader;

fn records(data: &[u8], splitter: Splitter, buffer: usize, start: u64) -> Vec<(Vec<u8>, u64)> {
    let reader = BufReader::with_capacity(buffer, Cursor::new(data));
    let mut records = now(Records::open(reader, splitter, start)).expect("memory never fails");
    let mut out = Vec::new();
    while let Some(record) = now(records.next()).expect("records under the size limit") {
        out.push((record.payload, record.end));
    }
    out
}

fuzz_target!(|data: &[u8]| {
    let Some((&first, data)) = data.split_first() else { return };
    let splitter = match first % 4 {
        0 => Splitter::Lines,
        1 => Splitter::Csv { header: true },
        2 => Splitter::Csv { header: false },
        _ => Splitter::Hl7,
    };
    let buffer = usize::from(first / 4) % 16 + 1;
    let all = records(data, splitter, buffer, 0);
    // Resumed at a few records' ends (each costs a whole read): the first ones and the last.
    let picks = all.len().min(4);
    for i in (0..picks).chain(all.len().checked_sub(1)) {
        let after = records(data, splitter, buffer, all[i].1);
        assert_eq!(after, all[i + 1..], "resumed after record {i} of {}", all.len());
    }
});
