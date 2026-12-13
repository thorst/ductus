//! The launcher's own Event Log entries: their text is in ductus.exe's message table, with the
//! engine's (`ductus-cli/src/service/messages.rs`, the same IDs).

use windows_sys::Win32::System::EventLog::{
    DeregisterEventSource, EVENTLOG_ERROR_TYPE, EVENTLOG_WARNING_TYPE, RegisterEventSourceW, ReportEventW,
};

/// The engine crashed and was started again.
pub const RESTARTED: u32 = 1030;
/// The engine keeps crashing (or couldn't be started): the service ends too.
pub const GAVE_UP: u32 = 1031;

pub fn write(event: u32, text: &str) {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (source, text) = (wide(crate::NAME), wide(text));
    let kind = if event == RESTARTED { EVENTLOG_WARNING_TYPE } else { EVENTLOG_ERROR_TYPE };
    // SAFETY: NUL-terminated strings that live through the calls; the handle is checked and closed.
    unsafe {
        let log = RegisterEventSourceW(std::ptr::null(), source.as_ptr());
        if !log.is_null() {
            ReportEventW(log, kind, 0, event, std::ptr::null_mut(), 1, 0, &text.as_ptr(), std::ptr::null());
            DeregisterEventSource(log);
        }
    }
}
