#![no_main]
//! An interface.yaml (`ductus_core::yaml` into `InterfaceConfig`): a project's text, read by
//! `validate`, every deploy and every start. `${...}` references resolved against no environment.
//! (The checks that look at the project's files, `InterfaceConfig::validate`, aren't run.)
//!
//! Checks: no panic, no hang, no runaway memory (YAML aliases).

use ductus_core::{Environment, InterfaceConfig, yaml};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else { return };
    let Ok(mut value) = yaml::parse(text) else { return };
    if yaml::substitute(&Environment::default(), &mut value).is_err() {
        return;
    }
    let _ = yaml::from_value::<InterfaceConfig>(value);
});
