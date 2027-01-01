//! The Ductus link's frames (`docs/link-protocol.md`): what goes over the wire between two
//! engines, encoded and decoded. No I/O here: the engine's runtime owns the connections, and a
//! peer written by someone else needs only this page's rules (and the spec).
//!
//! Every frame is a 4-byte length (big-endian, of what follows), a 1-byte type, then the body.
//! `message`'s body is a fixed binary header, a short JSON part and the payload as stored; every
//! other frame's body is a JSON object.

use bytes::{Buf, BufMut, Bytes, BytesMut};
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use std::time::Duration;

/// The TLS ALPN protocol id: a server that doesn't speak it ends the handshake, so a link never
/// talks to an MLLP or HTTP port by mistake.
pub const ALPN: &[u8] = b"ductus-link/1";
/// The protocol versions this side speaks (`hello`'s `versions`; `welcome` picks one).
pub const VERSIONS: &[u32] = &[1];
/// A frame larger than this (its length field) is a protocol error.
pub const MAX_FRAME: usize = 64 << 20;
/// The most `decode` sets aside ahead of a frame's bytes arriving.
const RESERVE_AHEAD: usize = 1 << 20;
/// How many messages may be in flight unacknowledged when the receiver says nothing else.
pub const DEFAULT_WINDOW: u32 = 256;
/// An idle side sends `ping` this often...
pub const PING_EVERY: Duration = Duration::from_secs(15);
/// ...and ends a connection that sent no frame for this long.
pub const SILENT_FOR: Duration = Duration::from_secs(45);

/// `message`'s fixed header: id (8), lane (4), resend (4), received_at (8), the JSON part's length (2).
const HEADER: usize = 8 + 4 + 4 + 8 + 2;

/// The sender opens with this.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hello {
    /// The versions it speaks; the receiver picks the highest it speaks too.
    pub versions: Vec<u32>,
    /// The receiving interface, on the receiving engine.
    pub interface: String,
    /// The stream: one sending destination's flow ([`stream_id`]).
    pub stream: String,
    /// The sending engine's name (its certificate's).
    pub engine: String,
    /// Sending again what may have been sent before (after a reconnect or a restart).
    pub resume: bool,
    /// What the sender will send (since 1.1): the receiver names what differs from what it
    /// expects. A receiver without it (1.0) ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<Contract>,
}

/// The receiver's answer to `hello` when it takes the stream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Welcome {
    pub version: u32,
    /// How many messages may be in flight unacknowledged (until a `window` frame says otherwise).
    pub window: u32,
    /// The receiving engine's name.
    pub engine: String,
    /// The receiver is paused (an operator's planned pause, a drain): the sender sends nothing
    /// until `resume`. Said here, not in a `pause` right after, because a sender starts sending
    /// on `welcome`: what it sent before reading that `pause` would be stored while paused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pause: Option<Pause>,
    /// What the receiving interface expects (since 1.1), for the sender to compare with its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub contract: Option<Contract>,
}

/// What one side of a stream sends or expects (`hello`'s and `welcome`'s `contract`, since 1.1):
/// compared at connect, so a mismatch is named before any message flows.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Contract {
    /// The format of the messages: the sender's output, the receiver's input (`hl7`, `json`,
    /// `x12`, ...).
    pub format: String,
    /// The ordering key, as configured (`PID-3.1`); none: one lane, arrival order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The message types it sends or takes, when declared (`ADT^A01`; `ADT` alone means any
    /// event). Empty: not declared, not compared.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub types: Vec<String>,
    /// The HL7 version, when declared (`2.5.1`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// A message type's code and event (`ADT^A01^ADT_A01` → `ADT`, `A01`).
fn code_and_event(t: &str) -> (&str, Option<&str>) {
    let mut parts = t.split('^').map(str::trim);
    let code = parts.next().unwrap_or("");
    (code, parts.next().filter(|e| !e.is_empty()))
}

/// Whether `taken` (a receiver's entry) covers `sent` (a sender's): the same code, and the same
/// event unless `taken` names none.
fn covers(taken: &str, sent: &str) -> bool {
    let ((tc, te), (sc, se)) = (code_and_event(taken), code_and_event(sent));
    tc.eq_ignore_ascii_case(sc) && (te.is_none() || te.zip(se).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b)))
}

/// What differs between what a sender sends and what a receiver expects, each said for a person;
/// empty when they agree. Format is always compared; the key when both have one (a key on one
/// side only keeps each key's order either way); types and version when both declare them.
pub fn differences(sender: &Contract, receiver: &Contract) -> Vec<String> {
    let mut out = Vec::new();
    if !sender.format.eq_ignore_ascii_case(&receiver.format) {
        out.push(format!(
            "format: the sender sends {}, the receiving interface reads {}",
            sender.format, receiver.format
        ));
    }
    if let (Some(s), Some(r)) = (&sender.key, &receiver.key)
        && s.replace(' ', "") != r.replace(' ', "")
    {
        out.push(format!(
            "ordering key: the sender keeps order by {s}, the receiving interface by {r} (one {s}'s messages may be delivered out of order there)"
        ));
    }
    if !sender.types.is_empty() && !receiver.types.is_empty() {
        let extra: Vec<&str> =
            sender.types.iter().filter(|t| !receiver.types.iter().any(|r| covers(r, t))).map(String::as_str).collect();
        if !extra.is_empty() {
            out.push(format!(
                "types: the sender may send {}, which the receiving interface doesn't take (it takes {})",
                extra.join(", "),
                receiver.types.join(", ")
            ));
        }
    }
    if let (Some(s), Some(r)) = (&sender.version, &receiver.version)
        && s.trim() != r.trim()
    {
        out.push(format!("HL7 version: the sender sends {s}, the receiving interface expects {r}"));
    }
    out
}

/// A link id on the wire: a message's lane and id in its stream. (The resend count is in the
/// `message` header; at most one resend of a message is ever in flight, so acks don't need it.)
pub type Id = (u32, u64);

/// The receiver stored (or already had) these, in one committed batch.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Ack {
    /// Stored now.
    #[serde(default)]
    pub stored: Vec<Id>,
    /// Stored before (sent again after a lost ack): acknowledged, not stored twice.
    #[serde(default)]
    pub duplicate: Vec<Id>,
}

/// Whether a refused message is worth sending again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Retry {
    /// The receiver couldn't store it now (its database, say): sent again with the back-off.
    Transient,
    /// The receiving interface refuses it for good: quarantined on the sender's side.
    Never,
}

/// The receiver couldn't store this message. With `transient` it drops everything after it on
/// the connection, unstored, and closes: the sender sends again from each lane's first
/// unacknowledged message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Nack {
    pub lane: u32,
    pub id: u64,
    pub error: String,
    pub retry: Retry,
}

/// The receiver takes nothing until `until` (RFC 3339) or a `resume`, for `reason`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pause {
    #[serde(default)]
    pub until: Option<String>,
    pub reason: String,
}

/// The part of a message's header that may grow: unknown keys are kept as they came.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Meta {
    /// The ordering key as the sender computed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The sending interface's name (for the receiver's record of where a message came from).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interface: Option<String>,
    /// The engine that first received it, when that isn't the sender (since 1.1): a message the
    /// sender got over a link itself (a relay) carries its first engine's name, id and
    /// received-at on, so each hop knows where the journey began.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub origin: Option<Origin>,
    /// The sender's trace of this delivery, as W3C `traceparent` (since 1.1), when its traces
    /// sampled it: the receiver's receipt span links to it.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub trace: Option<String>,
    /// What each engine on the message's way signed (since 1.4), when the sender signs.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "lenient")]
    pub provenance: Option<Provenance>,
    /// Anything a later version adds.
    #[serde(flatten)]
    pub more: serde_json::Map<String, serde_json::Value>,
}

/// A key of `meta` that's for people, not delivery: one that doesn't read as this version
/// expects (another implementation's idea of it) counts as absent rather than failing the
/// message.
fn lenient<'de, D, T>(d: D) -> std::result::Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: serde::de::DeserializeOwned,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(serde_json::from_value(value).ok())
}

/// Where a relayed message's journey began (`meta.origin`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// The first engine's name (its certificate's).
    pub engine: String,
    /// The message's id there.
    pub id: u64,
    /// When it received it, µs since the Unix epoch.
    pub received_at: i64,
}

/// A message's signed way here (docs/link-protocol.md, "Provenance").
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    /// One per engine, the first one first.
    pub steps: Vec<Step>,
    /// The signers' certificates this connection hasn't carried yet: by the SHA-256 (hex) of the
    /// certificate's DER, the certificate and its intermediates in base64.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub certs: BTreeMap<String, Vec<String>>,
}

/// What one engine signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    /// What it says, as JSON: these bytes are what's signed.
    pub said: String,
    /// The signer's certificate, by the SHA-256 (hex) of its DER.
    pub cert: String,
    /// TLS's number for the signature's algorithm (RFC 8446, 4.2.3).
    pub alg: u16,
    /// The signature, in base64.
    pub sig: String,
}

/// One message, as stored by the sending engine.
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    /// The sending engine's message id.
    pub id: u64,
    /// The sending destination's lane.
    pub lane: u32,
    /// How many times a person resent this delivery (0 at first): a resend is a new message to
    /// the receiver, a retry after a lost ack isn't.
    pub resend: u32,
    /// When the sending engine received it, µs since the Unix epoch.
    pub received_at: i64,
    pub meta: Meta,
    /// The bytes, as stored: no encoding, no escaping.
    pub payload: Bytes,
}

impl Message {
    pub fn link_id(&self) -> Id {
        (self.lane, self.id)
    }
}

/// A frame, by its type.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// 1
    Hello(Hello),
    /// 2
    Welcome(Welcome),
    /// 2, `{"refused": "..."}`: the receiver won't take this stream; the connection closes.
    Refused(String),
    /// 3
    Message(Message),
    /// 4
    Ack(Ack),
    /// 5
    Nack(Nack),
    /// 6: how many may be in flight from now.
    Window(u32),
    /// 7
    Pause(Pause),
    /// 8
    Resume,
    /// 9
    Ping,
    /// 10
    Pong,
    /// 11: a clean close, and why (a drain, a stop, a protocol error).
    Bye(String),
}

impl Frame {
    /// The frame's type byte.
    pub fn kind(&self) -> u8 {
        match self {
            Frame::Hello(_) => 1,
            Frame::Welcome(_) | Frame::Refused(_) => 2,
            Frame::Message(_) => 3,
            Frame::Ack(_) => 4,
            Frame::Nack(_) => 5,
            Frame::Window(_) => 6,
            Frame::Pause(_) => 7,
            Frame::Resume => 8,
            Frame::Ping => 9,
            Frame::Pong => 10,
            Frame::Bye(_) => 11,
        }
    }

    /// Its name in the spec, for logs and errors.
    pub fn name(&self) -> &'static str {
        match self {
            Frame::Hello(_) => "hello",
            Frame::Welcome(_) => "welcome",
            Frame::Refused(_) => "welcome (refused)",
            Frame::Message(_) => "message",
            Frame::Ack(_) => "ack",
            Frame::Nack(_) => "nack",
            Frame::Window(_) => "window",
            Frame::Pause(_) => "pause",
            Frame::Resume => "resume",
            Frame::Ping => "ping",
            Frame::Pong => "pong",
            Frame::Bye(_) => "bye",
        }
    }
}

/// What can be wrong with bytes off the wire, or with a frame to send.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("a frame of {0} bytes is over the limit of {MAX_FRAME}")]
    TooLarge(usize),
    #[error("a frame with no type")]
    Empty,
    #[error("unknown frame type {0}")]
    UnknownType(u8),
    #[error("a `{kind}` frame's body isn't what the protocol says: {error}")]
    Body { kind: &'static str, error: String },
    #[error("a message's JSON part of {0} bytes is over 65,535")]
    MetaTooLarge(usize),
}

/// The stream id of a sending destination: an opaque name the receiver keeps its received ids
/// under, the same at every connection (a hash of the three, so it says nothing it needn't).
pub fn stream_id(engine: &str, interface: &str, destination: &str) -> String {
    // FNV-1a, 64 bits: stable across versions and platforms (std's hasher isn't). The receiver
    // keys streams by the sending engine's certificate name too, so only one engine's own
    // destinations could ever collide.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in [engine, interface, destination].join("\u{1f}").bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Append `frame` to `out`, ready to write.
pub fn encode(frame: &Frame, out: &mut BytesMut) -> Result<(), Error> {
    fn to<T: Serialize>(body: &T) -> Vec<u8> {
        serde_json::to_vec(body).expect("a frame's body serializes")
    }
    let json = |value: serde_json::Value| to(&value);
    let body: Vec<u8> = match frame {
        Frame::Hello(h) => to(h),
        Frame::Welcome(w) => to(w),
        Frame::Refused(reason) => json(serde_json::json!({ "refused": reason })),
        Frame::Ack(a) => to(a),
        Frame::Nack(n) => to(n),
        Frame::Window(n) => json(serde_json::json!({ "window": n })),
        Frame::Pause(p) => to(p),
        Frame::Resume | Frame::Ping | Frame::Pong => b"{}".to_vec(),
        Frame::Bye(reason) => json(serde_json::json!({ "reason": reason })),
        Frame::Message(m) => {
            let meta = serde_json::to_vec(&m.meta).expect("the meta serializes");
            if meta.len() > usize::from(u16::MAX) {
                return Err(Error::MetaTooLarge(meta.len()));
            }
            let length = 1 + HEADER + meta.len() + m.payload.len();
            if length > MAX_FRAME {
                return Err(Error::TooLarge(length));
            }
            out.reserve(4 + length);
            out.put_u32(length as u32);
            out.put_u8(3);
            out.put_u64(m.id);
            out.put_u32(m.lane);
            out.put_u32(m.resend);
            out.put_i64(m.received_at);
            out.put_u16(meta.len() as u16);
            out.put_slice(&meta);
            out.put_slice(&m.payload);
            return Ok(());
        }
    };
    let length = 1 + body.len();
    if length > MAX_FRAME {
        return Err(Error::TooLarge(length));
    }
    out.reserve(4 + length);
    out.put_u32(length as u32);
    out.put_u8(frame.kind());
    out.put_slice(&body);
    Ok(())
}

/// Take one frame off the front of `buf`: `None` while it doesn't hold a whole one yet (read
/// more, then call again). An error leaves `buf` as it was; the connection should end (`bye`).
pub fn decode(buf: &mut BytesMut) -> Result<Option<Frame>, Error> {
    if buf.len() < 4 {
        return Ok(None);
    }
    let length = u32::from_be_bytes(buf[..4].try_into().expect("four bytes")) as usize;
    if length == 0 {
        return Err(Error::Empty);
    }
    if length > MAX_FRAME {
        return Err(Error::TooLarge(length));
    }
    if buf.len() < 4 + length {
        // Room for what's coming, but not all of a length the peer only claims (up to 64 MiB on
        // four bytes: security finding F1's note); reads grow the buffer as the bytes come.
        buf.reserve((4 + length - buf.len()).min(RESERVE_AHEAD));
        return Ok(None);
    }
    let frame = parse(&buf[4..4 + length])?;
    buf.advance(4 + length);
    Ok(Some(frame))
}

/// One frame's type and body.
fn parse(frame: &[u8]) -> Result<Frame, Error> {
    let (kind, body) = (frame[0], &frame[1..]);
    fn json<T: serde::de::DeserializeOwned>(kind: &'static str, body: &[u8]) -> Result<T, Error> {
        serde_json::from_slice(body).map_err(|e| Error::Body { kind, error: e.to_string() })
    }
    #[derive(Deserialize)]
    struct WindowBody {
        window: u32,
    }
    #[derive(Deserialize)]
    struct ReasonBody {
        reason: String,
    }
    #[derive(Deserialize)]
    struct Empty {}
    Ok(match kind {
        1 => Frame::Hello(json("hello", body)?),
        2 => {
            let value: serde_json::Value = json("welcome", body)?;
            match value.get("refused") {
                Some(serde_json::Value::String(reason)) => Frame::Refused(reason.clone()),
                Some(_) => return Err(Error::Body { kind: "welcome", error: "`refused` isn't a string".into() }),
                None => Frame::Welcome(
                    serde_json::from_value(value).map_err(|e| Error::Body { kind: "welcome", error: e.to_string() })?,
                ),
            }
        }
        3 => Frame::Message(message(body)?),
        4 => Frame::Ack(json("ack", body)?),
        5 => Frame::Nack(json("nack", body)?),
        6 => Frame::Window(json::<WindowBody>("window", body)?.window),
        7 => Frame::Pause(json("pause", body)?),
        8 => json::<Empty>("resume", body).map(|_| Frame::Resume)?,
        9 => json::<Empty>("ping", body).map(|_| Frame::Ping)?,
        10 => json::<Empty>("pong", body).map(|_| Frame::Pong)?,
        11 => Frame::Bye(json::<ReasonBody>("bye", body)?.reason),
        other => return Err(Error::UnknownType(other)),
    })
}

fn message(body: &[u8]) -> Result<Message, Error> {
    let short = || Error::Body { kind: "message", error: format!("{} bytes, shorter than its header", body.len()) };
    if body.len() < HEADER {
        return Err(short());
    }
    let mut b = body;
    let (id, lane, resend, received_at) = (b.get_u64(), b.get_u32(), b.get_u32(), b.get_i64());
    let meta_len = usize::from(b.get_u16());
    if b.len() < meta_len {
        return Err(Error::Body { kind: "message", error: format!("its JSON part says {meta_len} bytes") });
    }
    let meta = if meta_len == 0 {
        Meta::default()
    } else {
        serde_json::from_slice(&b[..meta_len]).map_err(|e| Error::Body { kind: "message", error: e.to_string() })?
    };
    let payload = Bytes::copy_from_slice(&b[meta_len..]);
    Ok(Message { id, lane, resend, received_at, meta, payload })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(payload: &[u8]) -> Message {
        let mut meta = Meta { key: Some("MRN123".into()), interface: Some("adt-out".into()), ..Default::default() };
        meta.more.insert("later".into(), serde_json::json!({"engine": "a", "id": 7}));
        meta.origin = Some(Origin { engine: "engine-x".into(), id: 812_331, received_at: 1_765_000_000_000_000 });
        meta.trace = Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".into());
        Message {
            id: u64::MAX - 1,
            lane: 31,
            resend: 2,
            received_at: 1_796_169_942_123_456,
            meta,
            payload: payload.to_vec().into(),
        }
    }

    /// One of every frame, with the values that could go wrong (an HL7 message's `\r`, binary
    /// bytes, an empty payload, the largest numbers).
    fn every_frame() -> Vec<Frame> {
        vec![
            Frame::Hello(Hello {
                versions: vec![1],
                interface: "adt-in".into(),
                stream: stream_id("engine-a", "adt-out", "site-b"),
                engine: "engine-a".into(),
                resume: true,
                contract: Some(Contract {
                    format: "hl7".into(),
                    key: Some("PID-3.1".into()),
                    types: vec!["ADT^A01".into()],
                    version: None,
                }),
            }),
            Frame::Welcome(Welcome {
                version: 1,
                window: DEFAULT_WINDOW,
                engine: "engine-b".into(),
                pause: None,
                contract: None,
            }),
            Frame::Welcome(Welcome {
                version: 1,
                window: DEFAULT_WINDOW,
                engine: "engine-b".into(),
                pause: Some(Pause { until: None, reason: "planned maintenance".into() }),
                contract: Some(Contract { format: "hl7".into(), ..Default::default() }),
            }),
            Frame::Refused("no interface `adt-in` takes links here".into()),
            Frame::Message(message(b"MSH|^~\\&|A|B\rPID|1||MRN123\r")),
            Frame::Message(message(&[0, 255, 13, 10, 28, 11])),
            Frame::Message(Message { meta: Meta::default(), ..message(b"") }),
            Frame::Ack(Ack { stored: vec![(0, 1), (3, u64::MAX)], duplicate: vec![(1, 2)] }),
            Frame::Ack(Ack::default()),
            Frame::Nack(Nack { lane: 4, id: 9, error: "database down".into(), retry: Retry::Transient }),
            Frame::Nack(Nack { lane: 4, id: 9, error: "over 64 MB".into(), retry: Retry::Never }),
            Frame::Window(0),
            Frame::Window(u32::MAX),
            Frame::Pause(Pause { until: Some("2026-12-01T02:30:00Z".into()), reason: "planned maintenance".into() }),
            Frame::Pause(Pause { until: None, reason: "draining".into() }),
            Frame::Resume,
            Frame::Ping,
            Frame::Pong,
            Frame::Bye("stopping".into()),
        ]
    }

    fn encoded(frames: &[Frame]) -> BytesMut {
        let mut out = BytesMut::new();
        for f in frames {
            encode(f, &mut out).unwrap();
        }
        out
    }

    #[test]
    fn every_frame_comes_back_as_it_went() {
        let frames = every_frame();
        let mut buf = encoded(&frames);
        for f in &frames {
            assert_eq!(decode(&mut buf).unwrap().as_ref(), Some(f));
        }
        assert!(buf.is_empty());
        assert_eq!(decode(&mut buf), Ok(None));
    }

    /// Bytes arrive in pieces of any size: whatever the cut, the frames are the same, and a part
    /// of a frame is "not yet", never an error or a panic.
    #[test]
    fn a_cut_at_any_byte_waits_for_the_rest() {
        let frames = every_frame();
        let all = encoded(&frames);
        for cut in 0..=all.len() {
            let mut buf = BytesMut::from(&all[..cut]);
            let mut got = Vec::new();
            while let Some(f) = decode(&mut buf).unwrap() {
                got.push(f);
            }
            buf.extend_from_slice(&all[cut..]);
            while let Some(f) = decode(&mut buf).unwrap() {
                got.push(f);
            }
            assert_eq!(got, frames, "cut at byte {cut}");
        }
        // And a byte at a time.
        let mut buf = BytesMut::new();
        let mut got = Vec::new();
        for byte in all.iter() {
            buf.put_u8(*byte);
            if let Some(f) = decode(&mut buf).unwrap() {
                got.push(f);
            }
        }
        assert_eq!(got, frames);
    }

    /// A frame whose body is cut short (its length says less than it should hold) or damaged is
    /// an error, never a panic, wherever the damage is.
    #[test]
    fn a_damaged_frame_is_an_error_not_a_panic() {
        for frame in every_frame() {
            let whole = encoded(std::slice::from_ref(&frame));
            for keep in 1..whole.len() - 4 {
                // The length rewritten to cover only `keep` bytes of type and body.
                let mut damaged = BytesMut::new();
                damaged.put_u32(keep as u32);
                damaged.put_slice(&whole[4..4 + keep]);
                let decoded = decode(&mut damaged);
                assert!(
                    decoded.is_err() || matches!(frame, Frame::Message(_)),
                    "{} cut to {keep} bytes: {decoded:?}",
                    frame.name()
                );
            }
            for at in 5..whole.len() {
                let mut damaged = BytesMut::from(&whole[..]);
                damaged[at] ^= 0xff;
                let _ = decode(&mut damaged); // anything but a panic
            }
        }
    }

    #[test]
    fn the_protocol_s_limits_are_errors() {
        let mut buf = BytesMut::new();
        buf.put_u32(0);
        assert_eq!(decode(&mut buf), Err(Error::Empty));

        let mut buf = BytesMut::new();
        buf.put_u32(MAX_FRAME as u32 + 1);
        assert_eq!(decode(&mut buf), Err(Error::TooLarge(MAX_FRAME + 1)), "known from the length alone");

        let mut buf = BytesMut::new();
        buf.put_u32(3);
        buf.put_slice(&[12, b'{', b'}']);
        assert_eq!(decode(&mut buf), Err(Error::UnknownType(12)), "no optional frames in version 1");
        assert_eq!(buf.len(), 7, "an error leaves the bytes where they were");

        // A length alone doesn't set aside its size: a peer claiming 64 MiB and sending nothing
        // more costs at most `RESERVE_AHEAD`.
        let mut buf = BytesMut::new();
        buf.put_u32(MAX_FRAME as u32);
        assert_eq!(decode(&mut buf), Ok(None));
        assert!(buf.capacity() <= 4 + RESERVE_AHEAD + 64, "set aside {} bytes", buf.capacity());

        let big = Message { payload: vec![0; MAX_FRAME].into(), ..message(b"") };
        assert!(matches!(encode(&Frame::Message(big), &mut BytesMut::new()), Err(Error::TooLarge(_))));
        let mut meta = Meta::default();
        meta.more.insert("x".into(), "y".repeat(70_000).into());
        let wide = Message { meta, ..message(b"") };
        assert!(matches!(encode(&Frame::Message(wide), &mut BytesMut::new()), Err(Error::MetaTooLarge(_))));
    }

    /// What a peer written elsewhere sends: the spec's own examples, and JSON with keys this
    /// version doesn't know (kept in a message's JSON part, ignored elsewhere).
    #[test]
    fn the_spec_s_bodies_are_read() {
        let frame = |kind: u8, body: &str| {
            let mut buf = BytesMut::new();
            buf.put_u32(1 + body.len() as u32);
            buf.put_u8(kind);
            buf.put_slice(body.as_bytes());
            decode(&mut buf)
        };
        let hello = r#"{"versions":[1],"interface":"adt-in","stream":"ab","engine":"e","resume":true,"later":1}"#;
        assert!(
            matches!(frame(1, hello), Ok(Some(Frame::Hello(h))) if h.interface == "adt-in" && h.contract.is_none())
        );
        // A 1.0 receiver's welcome has no contract: the sender compares nothing.
        let welcome = r#"{"version":1,"window":256,"engine":"b"}"#;
        assert!(matches!(frame(2, welcome), Ok(Some(Frame::Welcome(Welcome { contract: None, .. })))));
        let ack = r#"{"stored":[[0,5],[1,6]],"duplicate":[]}"#;
        assert_eq!(frame(4, ack), Ok(Some(Frame::Ack(Ack { stored: vec![(0, 5), (1, 6)], duplicate: vec![] }))));
        let nack = r#"{"lane":1,"id":2,"error":"x","retry":"never"}"#;
        assert!(matches!(frame(5, nack), Ok(Some(Frame::Nack(Nack { retry: Retry::Never, .. })))));
        assert!(matches!(frame(5, r#"{"lane":1,"id":2,"error":"x","retry":"later"}"#), Err(Error::Body { .. })));
        assert_eq!(frame(2, r#"{"refused":"no"}"#), Ok(Some(Frame::Refused("no".into()))));
        assert_eq!(
            frame(7, r#"{"until":null,"reason":"r"}"#),
            Ok(Some(Frame::Pause(Pause { until: None, reason: "r".into() })))
        );
        assert_eq!(frame(9, "{}"), Ok(Some(Frame::Ping)));
        assert!(matches!(frame(9, "not json"), Err(Error::Body { kind: "ping", .. })));

        let mut m = encoded(&[Frame::Message(message(b"x"))]);
        let Some(Frame::Message(m)) = decode(&mut m).unwrap() else { panic!() };
        assert_eq!(m.meta.more["later"]["id"], 7, "unknown keys come through");
        assert_eq!(m.meta.origin.as_ref().map(|o| o.id), Some(812_331));
        // Another implementation's `origin` or `trace` in another shape: absent, not a failure.
        let meta: Meta = serde_json::from_str(r#"{"key":"K","origin":"engine-x/7","trace":42}"#).unwrap();
        assert_eq!((meta.key.as_deref(), meta.origin, meta.trace), (Some("K"), None, None));
    }

    #[test]
    fn stream_ids_are_stable_and_tell_destinations_apart() {
        assert_eq!(stream_id("a", "b", "c"), stream_id("a", "b", "c"));
        assert_eq!(stream_id("engine-a", "adt-out", "site-b").len(), 16);
        assert_ne!(stream_id("a", "b", "c"), stream_id("a", "b", "d"));
        assert_ne!(stream_id("ab", "c", "d"), stream_id("a", "bc", "d"), "the parts are kept apart");
        // Pinned: a stream's id must not change between versions (the receiver keys ids by it).
        // FNV-1a 64 of "engine-a\x1fadt-out\x1fsite-b", computed apart from this code (Python).
        assert_eq!(stream_id("engine-a", "adt-out", "site-b"), "9789450df6b5c9c9");
    }

    #[test]
    fn a_contract_names_what_differs_and_only_that() {
        let c = |format: &str, key: Option<&str>, types: &[&str], version: Option<&str>| Contract {
            format: format.into(),
            key: key.map(Into::into),
            types: types.iter().map(|t| t.to_string()).collect(),
            version: version.map(Into::into),
        };
        let same = c("hl7", Some("PID-3.1"), &["ADT^A01", "ADT^A08"], Some("2.5.1"));
        assert!(differences(&same, &same).is_empty());
        // A receiver's `ADT` takes every ADT event; a three-part type is its code and event.
        assert!(differences(&c("hl7", None, &["ADT^A01^ADT_A01"], None), &c("hl7", None, &["ADT"], None)).is_empty());
        // Undeclared on either side: not compared. A key on one side only: fine.
        assert!(differences(&c("hl7", Some("PID-3.1"), &[], None), &c("hl7", None, &["ADT"], Some("2.3"))).is_empty());
        assert_eq!(
            differences(
                &c("hl7", Some("PID-3.1"), &["ADT^A01", "ORU^R01"], Some("2.3")),
                &c("json", Some("PID-3"), &["ADT"], Some("2.5.1"))
            ),
            [
                "format: the sender sends hl7, the receiving interface reads json",
                "ordering key: the sender keeps order by PID-3.1, the receiving interface by PID-3 (one PID-3.1's messages may be delivered out of order there)",
                "types: the sender may send ORU^R01, which the receiving interface doesn't take (it takes ADT)",
                "HL7 version: the sender sends 2.3, the receiving interface expects 2.5.1",
            ]
        );
    }
}
