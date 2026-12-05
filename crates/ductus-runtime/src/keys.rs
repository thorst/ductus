//! Ordering and dedupe keys: compiled from config (`ductus_core::keys`) and read from a message
//! at intake (`ductus_core::document`, in that crate so the fuzzers can reach it without V8).

pub use ductus_core::document::{Document, KEY_SEPARATOR, extract, read};
pub use ductus_core::keys::{JsonStep, KeyFunction, KeyPath, XmlFilter, XmlStep, XmlWhich, compile, compile_all};
