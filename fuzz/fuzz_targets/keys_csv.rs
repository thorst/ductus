#![no_main]
//! A CSV or fixed-width message's keys read at intake (`ductus_core::document`), from the
//! sender's bytes: with a header, without one (`|`-delimited), and a fixed layout.
//!
//! Checks: no panic, no hang.

use ductus_core::document::Document;
use ductus_core::format::Format;
use ductus_core::keys::{KeyPath, compile_all};
use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;

static KEYS: LazyLock<Vec<(Format, Vec<KeyPath>)>> = LazyLock::new(|| {
    let format = |yaml: &str| Format::from_yaml(&serde_yaml_ng::from_str(yaml).expect("YAML")).expect("a format");
    [
        (format("csv"), vec!["mrn", "name"]),
        (format("{ csv: { header: false, delimiter: '|' } }"), vec!["1", "3"]),
        (format("{ fixed: { fields: [ { name: mrn, width: 6 }, { name: name, width: 10 } ] } }"), vec!["mrn", "name"]),
    ]
    .into_iter()
    .map(|(format, paths)| {
        let parts: Vec<_> = paths.into_iter().map(Into::into).collect();
        let keys = compile_all(&format, &parts).expect("valid paths");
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
