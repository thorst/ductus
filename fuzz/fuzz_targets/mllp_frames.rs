#![no_main]
//! MLLP framing (`ductus_mllp::Frames`): what an MLLP sender's connection delivers, before
//! anything checks who it is beyond `allow:`. The first byte sets how many bytes each read gets,
//! the second the largest message taken (small, so the limit is reached: security finding F1).
//!
//! Checks: no panic; the frames (and whether the connection ends over the limit) don't depend on
//! how the bytes were split across reads; no frame is over the limit; a message framed by
//! `frame` reads back as itself.

#[path = "common.rs"]
mod common;

use common::{Trickle, now};
use ductus_mllp::{Frames, TooLarge};
use libfuzzer_sys::fuzz_target;

/// The frames read, and whether the connection ended with one over `max`.
fn frames(data: &[u8], step: usize, max: usize) -> (Vec<Vec<u8>>, bool) {
    let mut reader = Trickle { data, step };
    let mut frames = Frames::new(max);
    let mut out = Vec::new();
    loop {
        match now(frames.next(&mut reader)) {
            Ok(Some(frame)) => {
                assert!(frame.len() <= max, "a frame of {} bytes over the limit of {max}", frame.len());
                out.push(frame.to_vec());
            }
            Ok(None) => return (out, false),
            Err(e) => {
                assert_eq!(TooLarge::of(&e), Some(TooLarge { limit: max }), "memory never fails: {e}");
                return (out, true);
            }
        }
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&[first, second], data)) = data.split_first_chunk::<2>() else { return };
    let max = usize::from(second) * 64 + 1;
    let trickled = frames(data, usize::from(first % 32) + 1, max);
    assert_eq!(trickled, frames(data, data.len(), max), "the same frames however the bytes arrive");

    if !data.windows(2).any(|w| w == ductus_mllp::END) && data.len() <= max {
        let framed = ductus_mllp::frame(data);
        assert_eq!(frames(&framed, usize::from(first % 7) + 1, max), (vec![data.to_vec()], false));
    }
});
