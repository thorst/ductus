//! What the targets share: running the engine's async readers over bytes in memory.

use std::future::Future;
use std::io;
use std::pin::{Pin, pin};
use std::task::{Context, Poll, Waker};
use tokio::io::{AsyncRead, ReadBuf};

/// A future over in-memory readers, run to its end: they never wait, so the first poll finishes
/// it (no runtime needed, and nothing a target does can hang on a waker).
pub fn now<F: Future>(future: F) -> F::Output {
    match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(value) => value,
        Poll::Pending => unreachable!("in-memory readers never wait"),
    }
}

/// Bytes arriving `step` at a time, as a slow sender's or a busy network's would: a frame or a
/// line split across reads anywhere.
pub struct Trickle<'a> {
    pub data: &'a [u8],
    pub step: usize,
}

impl AsyncRead for Trickle<'_> {
    fn poll_read(self: Pin<&mut Self>, _: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let n = this.step.max(1).min(this.data.len()).min(buf.remaining());
        let (now, rest) = this.data.split_at(n);
        buf.put_slice(now);
        this.data = rest;
        Poll::Ready(Ok(()))
    }
}
