#![no_main]
//! Key paths as an interface.yaml writes them (`ductus_core::keys::compile`), for every format:
//! a project's text rather than a sender's, but `validate` and every start read it.
//!
//! Checks: no panic; an HL7 path prints as text that parses back to the same path (what
//! `validate` and the docs show is what was meant).

use ductus_core::format::{Format, XmlNames, XmlOptions};
use ductus_core::keys::{KeyPart, compile};
use libfuzzer_sys::fuzz_target;
use std::sync::LazyLock;

static FORMATS: LazyLock<Vec<Format>> = LazyLock::new(|| {
    let format = |yaml: &str| Format::from_yaml(&serde_yaml_ng::from_str(yaml).expect("YAML")).expect("a format");
    vec![
        Format::Hl7,
        Format::Json,
        Format::Xml(XmlOptions { names: XmlNames::Local }),
        Format::Xml(XmlOptions { names: XmlNames::Qualified }),
        format("csv"),
        format("{ fixed: { fields: [ { name: mrn, width: 6 } ] } }"),
        Format::Text,
    ]
});

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    for format in FORMATS.iter() {
        let _ = compile(format, &KeyPart::from(text));
        let _ = compile(format, &KeyPart::Regex(text.into()));
    }
    if let Ok(path) = text.parse::<ductus_hl7::Path>() {
        let shown = path.to_string();
        assert_eq!(shown.parse::<ductus_hl7::Path>().as_ref(), Ok(&path), "`{text}` shown as `{shown}`");
    }
});
