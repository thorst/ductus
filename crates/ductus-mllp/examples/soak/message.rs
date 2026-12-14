//! The messages: made from a lane and a number, and read back by the receiver, which can tell from
//! the message alone which one it is, whether its patient is right and whether its body is whole.

use crate::plan::{Kind, Lane, mix};
use serde_json::json;
use std::fmt::Write as _;

const LAST: &[&str] = &["Smith", "Johnson", "Williams", "Brown", "Garcia", "Miller", "Davis", "Lopez", "Wilson", "Ng"];
const FIRST: &[&str] = &["James", "Mary", "Robert", "Patricia", "John", "Jennifer", "Elena", "Linda", "David", "Ana"];
const WORDS: &[&str] = &[
    "patient",
    "seen",
    "by",
    "the",
    "ward",
    "team",
    "stable",
    "overnight",
    "no",
    "new",
    "complaints",
    "fluids",
    "continued",
    "family",
    "informed",
    "review",
    "tomorrow",
    "bloods",
    "sent",
    "mobile",
    "with",
    "help",
    "pain",
    "controlled",
    "chart",
    "updated",
];
/// About how long a message is: what real ADT feeds carry.
const SIZE: usize = 2000;

/// What a message that arrived says about itself.
#[derive(Debug, PartialEq, Eq)]
pub struct Arrived {
    pub lane: u16,
    pub seq: u32,
    /// When it was first sent, in milliseconds into the run.
    pub sent: u32,
    /// Its patient is the one this number has, and its body is what was sent.
    pub whole: bool,
}

fn mrn(patient: u32) -> u32 {
    1_000_000 + patient
}

/// The control id: the same on every resend, so the engine's `dedupe` can tell a repeat.
fn id(lane: u16, seq: u32) -> String {
    format!("L{lane}-{seq}")
}

/// `sent`: milliseconds into the run.
pub fn make(lane: &Lane, seq: u32, sent: u32) -> Vec<u8> {
    match lane.kind {
        Kind::Http => document(lane, seq, sent),
        _ => adt(lane, seq, sent).into_bytes(),
    }
}

/// FNV-1a, in hex: to notice a change, not to resist one.
fn check(text: &str) -> String {
    let hash = text.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3));
    format!("{hash:016x}")
}

/// Words, different for every message, until `out` is `SIZE` long.
fn note(out: &mut String, seed: u64) {
    let mut n = seed;
    while out.len() < SIZE {
        n = mix(n);
        out.push_str(WORDS[(n % WORDS.len() as u64) as usize]);
        out.push(' ');
    }
    let _ = write!(out, "{:08x}", n as u32);
}

fn adt(lane: &Lane, seq: u32, sent: u32) -> String {
    let (patient, seed) = (lane.patient(seq), lane.seed(seq));
    let mrn = mrn(patient);
    let event = ["A01", "A03", "A04", "A08"][(seed >> 8) as usize % 4];
    let (last, first) = (LAST[patient as usize % LAST.len()], FIRST[patient as usize / 10 % FIRST.len()]);
    let ts = chrono::Local::now().format("%Y%m%d%H%M%S");
    let (bed, weight, pulse) = (400 + patient % 40, 50 + patient % 50, 60 + seed % 40);
    let mut m = format!(
        "MSH|^~\\&|SOAK|EAST|DUCTUS|EAST|{ts}||ADT^{event}|{id}|P|2.5.1\r\
         EVN|{event}|{ts}\r\
         PID|1||{mrn}^^^EAST^MR||{last}^{first}^Q||19{yy:02}0214|{sex}|||{patient} Elm St^^Dayton^OH^45402||(937)555-0100||||||V{mrn}\r\
         PV1|1|I|4W^{bed}^A^EAST||||1234^Osei^Ama|||MED||||7|||1234^Osei^Ama|IP|V{mrn}\r\
         OBX|1|NM|29463-7^Body weight^LN||{weight}|kg|||||F\r\
         OBX|2|NM|8867-4^Heart rate^LN||{pulse}|/min|60-100||||F\r\
         AL1|1|DA|7980^Penicillin^RXNORM|MO|Rash\r\
         DG1|1||I10^Essential hypertension^I10\r\
         NTE|1|L|",
        id = id(lane.id, seq),
        yy = patient % 100,
        sex = if patient.is_multiple_of(2) { "F" } else { "M" },
    );
    note(&mut m, seed);
    let check = check(body(&m).unwrap_or_default());
    let _ = write!(m, "\rZSK|{}|{seq}|{sent}|{check}\r", lane.id);
    m
}

/// The part no interface's code touches: from PV1 to our own segment.
fn body(m: &str) -> Option<&str> {
    let from = m.find("\rPV1|")?;
    m[from..].split("\rZSK|").next()
}

fn document(lane: &Lane, seq: u32, sent: u32) -> Vec<u8> {
    let mut text = String::new();
    note(&mut text, lane.seed(seq));
    json!({
        "id": id(lane.id, seq), "lane": lane.id, "seq": seq, "sent": sent,
        "patient": { "mrn": mrn(lane.patient(seq)).to_string() },
        "check": check(&text), "note": text,
    })
    .to_string()
    .into_bytes()
}

/// Read a message back; `None`: not one of ours (which counts against the run).
pub fn read(payload: &[u8], lanes: &[Lane]) -> Option<Arrived> {
    let text = std::str::from_utf8(payload).ok()?;
    let (lane, seq, sent, patient, body_whole): (u16, u32, u32, String, bool) = if text.starts_with("MSH") {
        let segment = |name: &str| text.split('\r').find(|s| s.starts_with(name));
        let zsk: Vec<&str> = segment("ZSK|")?.split('|').collect();
        let patient = segment("PID|")?.split('|').nth(3)?.split('^').next()?;
        let whole = check(body(text)?) == *zsk.get(4)?;
        (zsk[1].parse().ok()?, zsk[2].parse().ok()?, zsk[3].parse().ok()?, patient.to_string(), whole)
    } else {
        let doc: serde_json::Value = serde_json::from_str(text).ok()?;
        let number = |name: &str| doc[name].as_u64().and_then(|n| u32::try_from(n).ok());
        let whole = check(doc["note"].as_str()?) == doc["check"].as_str()?;
        let lane = u16::try_from(number("lane")?).ok()?;
        (lane, number("seq")?, number("sent")?, doc["patient"]["mrn"].as_str()?.to_string(), whole)
    };
    let known = lanes.get(usize::from(lane))?;
    let whole = body_whole && patient == mrn(known.patient(seq)).to_string();
    Some(Arrived { lane, seq, sent, whole })
}

/// The receiver's answer.
pub fn ack(message: &[u8]) -> Vec<u8> {
    let id = message
        .split(|b| *b == b'\r')
        .next()
        .and_then(|msh| msh.split(|b| *b == b'|').nth(9))
        .map(String::from_utf8_lossy)
        .unwrap_or_default();
    format!("MSH|^~\\&|SOAK|EAST|DUCTUS|EAST|||ACK|{id}|P|2.5.1\rMSA|AA|{id}\r").into_bytes()
}

/// `AA`, `AE`, `AR`, or what stood there instead.
pub fn ack_code(ack: &[u8]) -> String {
    String::from_utf8_lossy(ack)
        .split('\r')
        .find_map(|s| s.strip_prefix("MSA|").map(|rest| rest.split('|').next().unwrap_or_default().to_string()))
        .unwrap_or_else(|| "no MSA segment".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::tests::plan;

    #[test]
    fn a_message_is_read_back_as_itself() {
        let lanes = plan().lanes();
        for lane in lanes.iter().step_by(3) {
            let m = make(lane, 4711, 99);
            assert!((1900..2400).contains(&m.len()), "{} bytes", m.len());
            assert_eq!(read(&m, &lanes), Some(Arrived { lane: lane.id, seq: 4711, sent: 99, whole: true }));
        }
    }

    #[test]
    fn a_changed_body_or_patient_is_noticed_and_an_added_segment_is_fine() {
        let lanes = plan().lanes();
        let m = String::from_utf8(make(&lanes[40], 7, 1)).unwrap();
        let whole = |m: &str| read(m.as_bytes(), &lanes).map(|a| a.whole);
        assert_eq!(whole(&format!("{m}ZIF|feed|1\r")), Some(true));
        assert_eq!(whole(&m.replace("Penicillin", "Penicilin")), Some(false));
        assert_eq!(whole(&m.replace(&mrn(lanes[40].patient(7)).to_string(), "1")), Some(false));
        assert_eq!(whole("MSH|^~\\&|ELSE\r"), None);
        assert_eq!(whole("not a message"), None);
    }

    #[test]
    fn acks() {
        let lanes = plan().lanes();
        let answer = ack(&make(&lanes[0], 3, 0));
        assert_eq!(ack_code(&answer), "AA");
        assert!(String::from_utf8(answer).unwrap().ends_with("MSA|AA|L0-3\r"));
        assert_eq!(ack_code(b"MSH|^~\\&\r"), "no MSA segment");
    }
}
