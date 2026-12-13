//! The two pipes between the launcher and an engine: made by the launcher, their far ends
//! inherited by the engine and named in `DUCTUS_LAUNCHER`.

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use windows_sys::Win32::Foundation::{HANDLE_FLAG_INHERIT, SetHandleInformation};

/// Whether a process started from here inherits `handle`.
pub fn inherit(handle: &impl AsRawHandle, yes: bool) -> io::Result<()> {
    let flags = if yes { HANDLE_FLAG_INHERIT } else { 0 };
    // SAFETY: a handle this process owns; only its flag changes.
    match unsafe { SetHandleInformation(handle.as_raw_handle(), HANDLE_FLAG_INHERIT, flags) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// `DUCTUS_LAUNCHER`'s value for these ends.
pub fn name(read: &impl AsRawHandle, write: &impl AsRawHandle) -> String {
    format!("{},{}", read.as_raw_handle() as usize, write.as_raw_handle() as usize)
}

/// In the engine: the ends named in `DUCTUS_LAUNCHER` (read, write), not passed on to what it
/// starts. Once per process.
pub fn inherited(value: &str) -> io::Result<(std::fs::File, std::fs::File)> {
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, "DUCTUS_LAUNCHER is set by ductus-service.exe only");
    let (read, write) = value.split_once(',').ok_or_else(bad)?;
    let open = |n: &str| -> io::Result<std::fs::File> {
        let handle: usize = n.parse().map_err(|_| bad())?;
        // SAFETY: the launcher made this handle inheritable for this process and named it here;
        // nothing else in it knows it. A wrong one fails at the call below.
        let handle = unsafe { OwnedHandle::from_raw_handle(handle as _) };
        if let Err(e) = inherit(&handle, false) {
            std::mem::forget(handle);
            return Err(e);
        }
        Ok(handle.into())
    };
    Ok((open(read)?, open(write)?))
}
