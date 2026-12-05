#![no_main]
//! An XML message's keys read at intake (`ductus_core::document`, its own small XML reader), from
//! the sender's bytes, by local and by qualified names.
//!
//! Checks: no panic, no stack overflow (security finding F2: nesting is capped), no hang.

use ductus_core::document::Document;
use ductus_core::format::{Format, XmlNames, XmlOptions};
use ductus_core::keys::{KeyPath, compile_all};
use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;

const PATHS: [&str; 7] =
    ["Patient/MRN", "@id", "Item[2]/@code", "Item[@code=NA]/Qty", "Item[Qty=1]/@code", "a/a/a/a", "id[@root=1.2.3]/@extension"];

static KEYS: LazyLock<Vec<(Format, Vec<KeyPath>)>> = LazyLock::new(|| {
    [XmlNames::Local, XmlNames::Qualified]
        .into_iter()
        .map(|names| {
            let format = Format::Xml(XmlOptions { names });
            let keys = compile_all(&format, &PATHS.map(Into::into)).expect("valid paths");
            (format, keys)
        })
        .collect()
});

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    for (format, keys) in KEYS.iter() {
        let _ = Document::new(format, text).read_all(keys);
    }
});
