//! A listening socket in another process: `WSADuplicateSocketW` makes the other process a handle
//! to the same socket and describes it; that process opens it from the description. The socket
//! listens until every handle in every process is closed, and each process may accept on it.

use std::io;
use std::net::TcpListener;
use std::os::windows::io::{AsRawSocket, FromRawSocket};
use windows_sys::Win32::Networking::WinSock::{
    FROM_PROTOCOL_INFO, INVALID_SOCKET, WSA_FLAG_NO_HANDLE_INHERIT, WSA_FLAG_OVERLAPPED, WSADuplicateSocketW,
    WSAGetLastError, WSAPROTOCOL_INFOW, WSASocketW,
};

/// `listener` for the process `pid`, as hex: opened there, once, with `open`. Needs the right to
/// duplicate handles into that process (its parent, or the same account).
pub fn duplicate(listener: &TcpListener, pid: u32) -> io::Result<String> {
    // SAFETY: plain data; all zeroes is a valid value, filled in by the call.
    let mut info: WSAPROTOCOL_INFOW = unsafe { std::mem::zeroed() };
    // SAFETY: an open socket and a description of the size the call expects.
    if unsafe { WSADuplicateSocketW(listener.as_raw_socket() as _, pid, &mut info) } != 0 {
        return Err(last_error());
    }
    // SAFETY: `info` is initialized (zeroed, then written) and lives through the read.
    let bytes = unsafe { std::slice::from_raw_parts((&raw const info).cast::<u8>(), size_of_val(&info)) };
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The socket another process duplicated for this one.
pub fn open(description: &str) -> io::Result<TcpListener> {
    start_winsock();
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "not a socket's description");
    if description.len() != 2 * size_of::<WSAPROTOCOL_INFOW>() || !description.is_ascii() {
        return Err(bad());
    }
    let bytes: Vec<u8> = (0..description.len() / 2)
        .map(|i| u8::from_str_radix(&description[2 * i..2 * i + 2], 16).map_err(|_| bad()))
        .collect::<io::Result<_>>()?;
    // SAFETY: as many bytes as the structure has, which is plain data; unaligned, so read as such.
    let info: WSAPROTOCOL_INFOW = unsafe { std::ptr::read_unaligned(bytes.as_ptr().cast()) };
    // SAFETY: the description another process made for this one; the result is checked.
    let socket = unsafe {
        WSASocketW(
            FROM_PROTOCOL_INFO,
            FROM_PROTOCOL_INFO,
            FROM_PROTOCOL_INFO,
            &info,
            0,
            WSA_FLAG_OVERLAPPED | WSA_FLAG_NO_HANDLE_INHERIT,
        )
    };
    if socket == INVALID_SOCKET {
        return Err(last_error());
    }
    // SAFETY: a socket just opened, owned by nothing else.
    Ok(unsafe { TcpListener::from_raw_socket(socket as _) })
}

fn last_error() -> io::Error {
    // SAFETY: reads this thread's last Winsock error.
    io::Error::from_raw_os_error(unsafe { WSAGetLastError() })
}

/// std starts Winsock at its first socket; `open` may come before any.
fn start_winsock() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| drop(std::net::UdpSocket::bind("127.0.0.1:0")));
}
