//! The receiving systems: an MLLP port, another that's down for a while each day, and an HTTP one.
//! Each message is in the journal before it's answered, so an answered one is never forgotten.

use crate::journal::{Journal, Record, What};
use crate::plan::{Lane, Plan};
use crate::send::read_http;
use crate::{message, run::Clock};
use anyhow::{Context, Result};
use bytes::Bytes;
use ductus_mllp::CancellationToken;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

#[derive(Clone)]
pub struct Receiver {
    pub plan: Arc<Plan>,
    pub lanes: Arc<Vec<Lane>>,
    pub journal: Journal,
    pub clock: Clock,
}

impl Receiver {
    async fn take(&self, payload: &[u8]) {
        let at = self.clock.now();
        let record = match message::read(payload, &self.lanes) {
            Some(m) => Record {
                what: What::Arrived { whole: m.whole },
                lane: m.lane,
                seq: m.seq,
                at,
                took: at.saturating_sub(m.sent),
            },
            None => {
                let start: String = String::from_utf8_lossy(payload).chars().take(300).collect();
                eprintln!("{} a stranger arrived: {start:?}", self.clock.stamp());
                Record::note(What::Stranger, at)
            }
        };
        self.journal.write(record).await;
    }

    async fn bind(&self, offset: u16) -> Result<TcpListener> {
        let port = self.plan.receive_port + offset;
        TcpListener::bind(("0.0.0.0", port)).await.with_context(|| format!("listening on {port}"))
    }

    async fn mllp(&self, listener: TcpListener, stop: CancellationToken) -> Result<()> {
        let this = self.clone();
        let handler = move |m: Bytes| {
            let this = this.clone();
            async move {
                this.take(&m).await;
                Some(Bytes::from(message::ack(&m)))
            }
        };
        Ok(ductus_mllp::serve_until(listener, handler, stop).await?)
    }

    /// Open the ports, then receive until the program ends.
    pub async fn start(self) -> Result<()> {
        let (always, http) = (self.bind(0).await?, self.bind(2).await?);
        let this = self.clone();
        tokio::spawn(async move { fatal(this.mllp(always, CancellationToken::new()).await) });
        let this = self.clone();
        tokio::spawn(async move { fatal(this.http(http).await) });
        tokio::spawn(async move { fatal(self.sometimes().await) });
        Ok(())
    }

    /// The receiver that goes down: its listener and connections close, so the engine is refused.
    async fn sometimes(&self) -> Result<()> {
        let mut before = None;
        loop {
            let (down, left) = self.plan.down(f64::from(self.clock.now()) / 1000.0);
            if before != Some(down) {
                eprintln!("{} the receiver that goes down is {}", self.clock.stamp(), if down { "down" } else { "up" });
                self.journal.write(Record::note(What::Down(down), self.clock.now())).await;
                before = Some(down);
            }
            let change = tokio::time::sleep(Duration::from_secs_f64(left + 0.01));
            if down {
                change.await;
                continue;
            }
            let stop = CancellationToken::new();
            let listener = self.bind(1).await?;
            tokio::select! {
                ended = self.mllp(listener, stop.clone()) => ended?,
                () = change => stop.cancel(),
            }
        }
    }

    async fn http(&self, listener: TcpListener) -> Result<()> {
        loop {
            let (socket, _) = listener.accept().await?;
            let this = self.clone();
            tokio::spawn(async move {
                let mut stream = BufReader::new(socket);
                // Until the engine closes the connection.
                while let Ok((_, close, body)) = read_http(&mut stream).await {
                    this.take(&body).await;
                    let answered = stream.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n").await;
                    if close || answered.is_err() {
                        return;
                    }
                }
            });
        }
    }
}

/// A receiver that stops would look like the engine losing messages: end the program instead.
fn fatal(ended: Result<()>) {
    eprintln!(
        "a receiver stopped, so the run can't go on: {}",
        ended.map_or_else(|e| format!("{e:#}"), |()| "?".into())
    );
    std::process::exit(1);
}
