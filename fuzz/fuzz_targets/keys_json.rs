#![no_main]
//! A JSON message's keys read at intake (`ductus_core::document`, serde_json underneath), from
//! the sender's bytes.
//!
//! Checks: no panic, no stack overflow (serde_json stops at 128 levels), no hang.

use ductus_core::document::Document;
use ductus_core::format::Format;
use ductus_core::keys::{KeyPath, compile_all};
use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;

static KEYS: LazyLock<Vec<KeyPath>> = LazyLock::new(|| {
    let paths = ["patient.mrn", "ids[2].v", "ids[v=B].v", "identifier[system=urn:oid:1.2.3].value", "a.b.c.d"];
    compile_all(&Format::Json, &paths.map(Into::into)).expect("valid paths")
});

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let _ = Document::new(&Format::Json, text).read_all(&KEYS);
});
