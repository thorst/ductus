//! The sending systems: one connection per lane, each message sent until it's acknowledged.

use crate::journal::{Journal, Record, What};
use crate::plan::{Kind, Lane, Plan};
use crate::{message, run::Clock};
use anyhow::{Result, bail};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

/// How long a sender waits for an answer before it connects again and resends.
const TIMEOUT: Duration = Duration::from_secs(30);

/// Send a lane's messages from number `seq` on, each when it's due, until one is due after `end`
/// (milliseconds into the run). Behind schedule (the engine or this machine was down), it sends
/// as fast as the answers come, as a real sender empties its queue.
pub async fn lane(plan: Arc<Plan>, lane: Lane, mut seq: u32, engine: String, journal: Journal, clock: Clock, end: i64) {
    let address = format!("{engine}:{}", plan.engine_port + lane.feed);
    let mut to = match lane.kind {
        Kind::Http => To::Http(Http { address, stream: None }),
        _ => To::Mllp(ductus_mllp::Client::new(address, TIMEOUT)),
    };
    let mut said = String::new();
    loop {
        let due = plan.due_ms(&lane, seq);
        if due > end {
            return;
        }
        clock.until(due).await;
        let first = clock.now();
        let bytes = message::make(&lane, seq, first);
        let mut tries = 0u8;
        loop {
            tries = tries.saturating_add(1);
            let Err(e) = to.send(&bytes).await else { break };
            // Said once each time it changes: a feed whose engine is down tries twice a second.
            let why = format!("{} (feed {}): {e:#}", lane.kind.name(), lane.feed);
            if why != said {
                eprintln!("{} {why}; trying again", clock.stamp());
                said = why;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let at = clock.now();
        journal.write(Record { what: What::Acked { tries }, lane: lane.id, seq, at, took: at - first }).await;
        seq += 1;
    }
}

enum To {
    Mllp(ductus_mllp::Client),
    Http(Http),
}

impl To {
    /// Send one message; an error for anything but "stored".
    async fn send(&mut self, message: &[u8]) -> Result<()> {
        match self {
            To::Mllp(client) => match message::ack_code(&client.send(message).await?) {
                code if code == "AA" => Ok(()),
                code => bail!("answered {code}"),
            },
            To::Http(http) => match tokio::time::timeout(TIMEOUT, http.post(message)).await {
                // 202 stored, 200 a repeat the engine already has (dedupe): both done. Taking only
                // 202 resent a stored-but-timed-out post for the dedupe window (24 h) in the 1.0 soak,
                // then the engine took it in as new: one message delivered twice.
                Ok(Ok(200 | 202)) => Ok(()),
                Ok(Ok(status)) => bail!("answered {status}"),
                Ok(Err(e)) => {
                    http.stream = None;
                    Err(e)
                }
                Err(_) => {
                    http.stream = None;
                    bail!("no answer within {TIMEOUT:?}")
                }
            },
        }
    }
}

/// Enough of HTTP/1.1 to post to the engine on a kept connection.
struct Http {
    address: String,
    stream: Option<BufReader<TcpStream>>,
}

impl Http {
    async fn post(&mut self, body: &[u8]) -> Result<u16> {
        if self.stream.is_none() {
            self.stream = Some(BufReader::new(ductus_mllp::net::connect(&self.address).await?));
        }
        let stream = self.stream.as_mut().expect("just connected");
        let head = format!(
            "POST /soak HTTP/1.1\r\nhost: {}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
            self.address,
            body.len()
        );
        stream.write_all(&[head.as_bytes(), body].concat()).await?;
        let (first, close, _) = read_http(stream).await?;
        let Some(status) = first.split(' ').nth(1).and_then(|s| s.parse().ok()) else { bail!("not HTTP: {first}") };
        if close {
            self.stream = None;
        }
        Ok(status)
    }
}

/// One HTTP/1.1 request or answer: its first line, whether the other side closes after it, its
/// body (by `content-length`, which both our receiver and the engine send). An error at the end.
pub async fn read_http(stream: &mut BufReader<TcpStream>) -> Result<(String, bool, Vec<u8>)> {
    let mut first = String::new();
    if stream.read_line(&mut first).await? == 0 {
        bail!("the connection was closed");
    }
    let (mut length, mut close) = (0usize, false);
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).await? == 0 {
            bail!("the connection was closed in the middle of a header");
        }
        let Some((name, value)) = line.trim_end().split_once(':') else { break };
        match name.to_ascii_lowercase().as_str() {
            "content-length" => length = value.trim().parse()?,
            "transfer-encoding" => bail!("a chunked body, which this reader doesn't know"),
            "connection" => close = value.trim().eq_ignore_ascii_case("close"),
            _ => {}
        }
    }
    let mut body = vec![0; length.min(16 << 20)];
    stream.read_exact(&mut body).await?;
    Ok((first.trim_end().to_string(), close, body))
}
