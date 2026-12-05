#![no_main]
//! An HL7 v2 message (`ductus_hl7::Message`): what every MLLP source parses for its ACK and every
//! HL7 interface's keys read, from the sender's bytes as they came.
//!
//! Checks: no panic reading any path; the ACK we answer with is HL7 that parses and names the
//! message it answers (for a message with ordinary delimiters).

use ductus_hl7::{AckCode, Message, Path};
use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;

/// What the engine and keys read: the ACK's fields, typical key paths, each kind of step.
static PATHS: LazyLock<Vec<Path>> = LazyLock::new(|| {
    [
        "MSH-1", "MSH-2", "MSH-3", "MSH-9.2", "MSH-10", "MSH-12", "EVN-1", "PID-3", "PID-3.1", "PID-3[2].1",
        "PID-3[.5=MR].1", "PID-3[.5=MR|.4=HOSP].1", "PID-3.4.1", "PID-5.1", "OBX-5[3]", "ZZZ-99.9.9",
    ]
    .iter()
    .map(|p| p.parse().expect("a valid path"))
    .collect()
});

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let Ok(message) = Message::parse(text) else { return };
    for path in PATHS.iter() {
        let _ = message.get(path);
        let _ = message.read(path);
    }
    let _ = message.segments().count();

    let ack = message.ack(AckCode::Error, "a reason", "20261204120000");
    let answer = Message::parse(&ack).expect("our ACK is HL7");
    let d = message.delimiters();
    let delimiters = [d.field, d.component, d.repetition, d.escape, d.subcomponent];
    let distinct = delimiters.iter().enumerate().all(|(i, c)| !delimiters[..i].contains(c));
    if distinct && delimiters.iter().all(char::is_ascii_punctuation) {
        assert_eq!(answer.value("MSA-1"), "AE");
        assert_eq!(answer.value("MSA-2"), message.control_id(), "the ACK names the message");
    }
});
