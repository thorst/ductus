#![no_main]
//! The Ductus link's frames (`ductus_link::decode`): what a peer engine sends once its TLS
//! certificate is accepted. Every frame in the bytes, in turn.
//!
//! Checks: no panic; a frame that decodes encodes again and decodes to itself (the spec's
//! encoding is one-to-one). Not for a `message` whose header has keys this version doesn't know:
//! those are kept as JSON values, and a JSON number needn't come back bit for bit.

use bytes::BytesMut;
use ductus_link::{Frame, decode, encode};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let mut buf = BytesMut::from(data);
    while let Ok(Some(frame)) = decode(&mut buf) {
        if matches!(&frame, Frame::Message(m) if !m.meta.more.is_empty()) {
            continue;
        }
        let mut out = BytesMut::new();
        encode(&frame, &mut out).expect("a frame that decoded encodes");
        assert_eq!(decode(&mut out), Ok(Some(frame)));
        assert!(out.is_empty(), "one frame, all of it");
    }
});
