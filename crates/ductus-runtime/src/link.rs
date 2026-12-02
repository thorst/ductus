//! The Ductus link (`docs/link-protocol.md`): one engine's `ductus:` destination sending to
//! another engine's `source: { link }` interface, many messages in flight on one connection.
//!
//! - **Receiving** (`listen`): one listener per engine (`link:` in ductus.yaml). Each connection
//!   is TLS 1.3 with ALPN `ductus-link/1` and a certificate on both sides; its `hello` names the
//!   interface, whose `from:` the sender's certificate must match ([`Inbound`]). What arrives is
//!   stored in batches, one transaction each, with the messages' link ids
//!   (`Intake::accept_link`), and acknowledged per batch. A batch that can't be stored: `nack`
//!   for its first message, the rest of the connection dropped unstored, then closed.
//! - **Sending** ([`Link`]): one connection per destination, owned by a task of its own. Workers
//!   hand it messages ([`Link::send`]) and go on; each gets its answer (stored, refused, lost)
//!   when the receiver says. At most the receiver's window is in flight. The worker keeps nothing
//!   about the link but its deliveries: after any break, what's pending is sent again, and the
//!   receiver recognizes what it already stored.

use crate::ingest::Intake;
use anyhow::{Context, Result, anyhow, bail};
use bytes::BytesMut;
use ductus_core::tls::{Presented, SubjectPattern};
use ductus_link::{Ack, Frame, Hello, Message, Nack, Retry, Welcome};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// The most messages stored in one transaction (and acknowledged by one `ack`): those that have
/// arrived when a batch starts, up to this.
const BATCH: usize = ductus_link::DEFAULT_WINDOW as usize;

/// How long a sender may take to say `hello` after the handshake.
const HELLO_WITHIN: Duration = Duration::from_secs(10);

// ---------------------------------------------------------------------------------------------
// Frames over a stream

/// Frames in and out of one connection.
struct Wire<S> {
    stream: S,
    read: BytesMut,
    write: BytesMut,
}

impl<S: AsyncRead + AsyncWrite + Unpin> Wire<S> {
    fn new(stream: S) -> Self {
        Self { stream, read: BytesMut::with_capacity(64 << 10), write: BytesMut::with_capacity(64 << 10) }
    }

    /// The next frame; `None` when the other side closed cleanly between frames.
    async fn next(&mut self) -> Result<Option<Frame>> {
        loop {
            if let Some(frame) = ductus_link::decode(&mut self.read)? {
                return Ok(Some(frame));
            }
            if self.stream.read_buf(&mut self.read).await.context("reading")? == 0 {
                if self.read.is_empty() {
                    return Ok(None);
                }
                bail!("the connection closed in the middle of a frame");
            }
        }
    }

    /// A frame already read in full, without waiting for more bytes.
    fn ready(&mut self) -> Result<Option<Frame>> {
        Ok(ductus_link::decode(&mut self.read)?)
    }

    /// Queue `frame` to write with the next `flush`.
    fn put(&mut self, frame: &Frame) -> Result<()> {
        Ok(ductus_link::encode(frame, &mut self.write)?)
    }

    async fn flush(&mut self) -> Result<()> {
        self.stream.write_all_buf(&mut self.write).await.context("writing")?;
        self.stream.flush().await.context("writing")
    }

    async fn send(&mut self, frame: &Frame) -> Result<()> {
        self.put(frame)?;
        self.flush().await
    }
}

// ---------------------------------------------------------------------------------------------
// Receiving

/// The interfaces here that take links, by name: what a `hello` is checked against.
#[derive(Default)]
pub struct Inbound {
    interfaces: Mutex<HashMap<String, Arc<Receiving>>>,
}

struct Receiving {
    intake: Arc<Intake>,
    from: Vec<SubjectPattern>,
}

impl Inbound {
    /// `name` takes links from the engines `from` names (a source starting, or changed in place).
    pub fn add(&self, name: &str, intake: Arc<Intake>, from: &[String]) -> Result<()> {
        let from = from.iter().map(|p| SubjectPattern::parse(p)).collect::<Result<Vec<_>>>()?;
        self.interfaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.into(), Arc::new(Receiving { intake, from }));
        Ok(())
    }

    /// `name` no longer takes links (its source stopped): its open connections end at their next batch.
    pub fn remove(&self, name: &str) {
        self.interfaces.lock().unwrap_or_else(|e| e.into_inner()).remove(name);
    }

    fn get(&self, name: &str) -> Option<Arc<Receiving>> {
        self.interfaces.lock().unwrap_or_else(|e| e.into_inner()).get(name).cloned()
    }
}

/// What the receiving side needs, for every connection.
#[derive(Clone)]
pub struct Receiver {
    pub inbound: Arc<Inbound>,
    pub store: ductus_store::Store,
    /// This engine's name, said in `welcome`.
    pub engine: String,
}

/// Listen on `link.listen` until `stop`, taking each connection on a task of its own.
pub async fn listen(
    settings: &ductus_core::settings::LinkSettings,
    tls: Arc<rustls::ServerConfig>,
    admission: crate::tls::Admission,
    receiver: Receiver,
    stop: CancellationToken,
) -> Result<tokio::task::JoinHandle<()>> {
    let (host, port) = settings.address()?;
    let listener = crate::systemd::listen(&host, port).await.with_context(|| format!("link.listen {host}:{port}"))?;
    let label = format!("Ductus link {host}:{port}");
    let accepting = crate::accepting::Accepting::new(&label, Some(tls), admission);
    tracing::info!(address = %format!("{host}:{port}"), "listening (Ductus link)");
    Ok(tokio::spawn(async move {
        loop {
            let (tcp, peer) = tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok(a) => a,
                    Err(e) => {
                        tracing::warn!(error = %e, "link listener: accept failed");
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        continue;
                    }
                },
                _ = stop.cancelled() => return,
            };
            let (accepting, receiver, stop) = (accepting.clone(), receiver.clone(), stop.clone());
            tokio::spawn(async move {
                let Some(conn) = accepting.accept(tcp, peer).await else { return };
                if let Err(e) = receive(conn, &receiver, &stop).await {
                    tracing::warn!(%peer, error = %format!("{e:#}"), "link connection ended");
                }
            });
        }
    }))
}

/// The sending engine's name, from its certificate: its CN, else its first DNS name.
fn engine_name(presented: &Presented) -> Option<String> {
    presented.subject.iter().find(|(a, _)| a == "CN").map(|(_, v)| v.clone()).or_else(|| presented.dns.first().cloned())
}

/// One sending engine's connection, from its `hello` until it ends.
async fn receive(conn: crate::accepting::Admitted, receiver: &Receiver, stop: &CancellationToken) -> Result<()> {
    let crate::tls::Conn::Tls(tls) = conn.get_ref() else { bail!("a link is TLS only") };
    let session = tls.get_ref().1;
    if session.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3) {
        bail!("refused: TLS 1.3 only, the sender offered {:?}", session.protocol_version());
    }
    let alpn_ok = session.alpn_protocol() == Some(ductus_link::ALPN);
    let presented = session.peer_certificates().and_then(|c| c.first()).and_then(|der| crate::tls::presented(der));
    let mut wire = Wire::new(conn);
    if !alpn_ok {
        let _ = wire.send(&Frame::Bye("this port speaks only ALPN `ductus-link/1`".into())).await;
        bail!("refused: the sender didn't ask for ALPN `ductus-link/1`");
    }
    let presented = presented.context("refused: no client certificate")?;
    let engine = engine_name(&presented).context("refused: the sender's certificate names no CN or DNS name")?;

    let hello = match tokio::time::timeout(HELLO_WITHIN, wire.next()).await {
        Ok(Ok(Some(Frame::Hello(h)))) => h,
        Ok(Ok(Some(other))) => bail!("`{engine}` opened with `{}`, not `hello`", other.name()),
        Ok(Ok(None)) => return Ok(()),
        Ok(Err(e)) => return Err(e),
        Err(_) => bail!("`{engine}` said no `hello` within {HELLO_WITHIN:?}"),
    };
    let refuse = async |wire: &mut Wire<crate::accepting::Admitted>, why: String| {
        let _ = wire.send(&Frame::Refused(why.clone())).await;
        anyhow!("refused `{engine}` for `{}`: {why}", hello.interface)
    };
    if !hello.versions.contains(&1) {
        return Err(refuse(&mut wire, format!("this engine speaks version 1; offered {:?}", hello.versions)).await);
    }
    let Some(receiving) = receiver.inbound.get(&hello.interface) else {
        return Err(refuse(&mut wire, format!("no interface `{}` takes links here", hello.interface)).await);
    };
    if !ductus_core::tls::allowed(&receiving.from, &presented) {
        let why =
            format!("interface `{}`'s `from:` doesn't list this engine's certificate ({engine})", hello.interface);
        return Err(refuse(&mut wire, why).await);
    }
    let stream = receiver.store.link_stream(&engine, &hello.stream, &hello.interface, None).await?;
    wire.send(&Frame::Welcome(Welcome {
        version: 1,
        window: ductus_link::DEFAULT_WINDOW,
        engine: receiver.engine.clone(),
    }))
    .await?;
    tracing::info!(engine = %engine, interface = %hello.interface, resume = hello.resume, "link connected");

    let mut sender_interface: Option<String> = None;
    let mut idle = tokio::time::interval(ductus_link::PING_EVERY);
    idle.tick().await;
    let mut last_heard = tokio::time::Instant::now();
    loop {
        let frame = tokio::select! {
            frame = wire.next() => frame?,
            _ = idle.tick() => {
                if last_heard.elapsed() >= ductus_link::SILENT_FOR {
                    bail!("`{engine}` sent nothing for {:?}", ductus_link::SILENT_FOR);
                }
                wire.send(&Frame::Ping).await?;
                continue;
            }
            _ = stop.cancelled() => {
                let _ = wire.send(&Frame::Bye("the engine is stopping".into())).await;
                return Ok(());
            }
        };
        last_heard = tokio::time::Instant::now();
        let first = match frame {
            None | Some(Frame::Bye(_)) => return Ok(()),
            Some(Frame::Ping) => {
                wire.send(&Frame::Pong).await?;
                continue;
            }
            Some(Frame::Pong) => continue,
            Some(Frame::Message(m)) => m,
            Some(other) => {
                let why = format!("a sender doesn't send `{}`", other.name());
                let _ = wire.send(&Frame::Bye(why.clone())).await;
                bail!("`{engine}`: {why}");
            }
        };
        // A batch: this message and those already here, up to BATCH.
        let mut batch = vec![first];
        while batch.len() < BATCH {
            match wire.ready()? {
                Some(Frame::Message(m)) => batch.push(m),
                Some(Frame::Ping) => wire.put(&Frame::Pong)?,
                Some(Frame::Pong) => {}
                Some(other) => bail!("`{engine}` sent `{}` between messages", other.name()),
                None => break,
            }
        }
        if sender_interface.is_none()
            && let Some(name) = batch[0].meta.interface.clone()
        {
            receiver.store.link_stream(&engine, &hello.stream, &hello.interface, Some(&name)).await?;
            sender_interface = Some(name);
        }
        // The interface may have stopped taking links since the hello (removed, changed).
        let Some(receiving) = receiver.inbound.get(&hello.interface) else {
            let first = &batch[0];
            let why = format!("interface `{}` no longer takes links here", hello.interface);
            let _ = wire.send(&nack(first, &why, Retry::Transient)).await;
            return Ok(());
        };
        match store(&receiving.intake, stream, &batch).await {
            Ok(ack) => wire.send(&Frame::Ack(ack)).await?,
            Err(e) => {
                // Nothing of the batch was stored: say so for its first message, drop the rest
                // of the connection unstored (the sender sends again from each lane's first
                // unacknowledged), and close.
                let error = if e.is::<crate::gate::Closed>() {
                    "the receiving engine is draining".to_string()
                } else {
                    tracing::error!(interface = %hello.interface, error = %format!("{e:#}"), "storing a link's batch failed");
                    "temporarily unable to store the message".to_string()
                };
                let _ = wire.send(&nack(&batch[0], &error, Retry::Transient)).await;
                return Ok(());
            }
        }
    }
}

fn nack(m: &Message, error: &str, retry: Retry) -> Frame {
    Frame::Nack(Nack { lane: m.lane, id: m.id, error: error.into(), retry })
}

/// Store one batch; the `ack` that says so.
async fn store(intake: &Intake, stream: i32, batch: &[Message]) -> Result<Ack> {
    let payloads: Vec<&[u8]> = batch.iter().map(|m| m.payload.as_ref()).collect();
    let ids: Vec<ductus_store::LinkId> = batch
        .iter()
        .map(|m| ductus_store::LinkId {
            lane: m.lane as i32,
            id: m.id as i64,
            resend: m.resend as i32,
            sent_received_at: chrono::DateTime::from_timestamp_micros(m.received_at).unwrap_or_default(),
        })
        .collect();
    let stored = intake.accept_link(stream, &payloads, &ids).await?;
    let mut ack = Ack::default();
    for (m, s) in batch.iter().zip(stored) {
        match s {
            ductus_store::LinkStored::Stored(_) => ack.stored.push(m.link_id()),
            ductus_store::LinkStored::Known => ack.duplicate.push(m.link_id()),
        }
    }
    Ok(ack)
}

// ---------------------------------------------------------------------------------------------
// Sending

/// What became of a message handed to [`Link::send`].
#[derive(Debug)]
pub enum Answer {
    /// Stored by the receiver (now, or before: sent again after a lost ack).
    Stored,
    /// The receiving interface refuses it for good: quarantine it here, with this reason.
    Refused(String),
    /// Not stored, for this reason: send it again later (the receiver's database, a broken
    /// connection, a refused `hello`). Whether it's the one that failed or one dropped after it
    /// is in the reason.
    Failed(String),
}

/// A message to send, and where its answer goes.
struct Request {
    message: Message,
    answer: oneshot::Sender<Answer>,
}

/// Where a `ductus:` destination sends: its connection's settings.
pub struct Target {
    pub host: String,
    pub port: u16,
    /// The interface on the receiving engine.
    pub interface: String,
    pub tls: Arc<rustls::ClientConfig>,
    pub timeout: Duration,
    /// `stream_id`'s parts: this engine's name for itself (its certificate's entry), the sending
    /// interface and destination.
    pub engine: String,
    pub sending_interface: String,
    pub destination: String,
}

/// One `ductus:` destination's connection, shared by its workers.
pub struct Link {
    requests: mpsc::Sender<Request>,
}

impl Link {
    /// The destination's link; its connection opens at the first message, on `io` (the engine's
    /// main runtime: workers run on threads of their own), and ends when every worker holding it
    /// has let it go.
    pub fn new(target: Target, io: &tokio::runtime::Handle) -> Arc<Self> {
        let (requests, rx) = mpsc::channel(BATCH);
        io.spawn(run(target, rx));
        Arc::new(Self { requests })
    }

    /// Hand `message` to the connection; its answer comes on the receiver returned. Waits only
    /// while the receiver's window is full.
    pub async fn send(&self, message: Message) -> oneshot::Receiver<Answer> {
        let (answer, rx) = oneshot::channel();
        if let Err(mpsc::error::SendError(r)) = self.requests.send(Request { message, answer }).await {
            let _ = r.answer.send(Answer::Failed("the link's connection task ended".into()));
        }
        rx
    }
}

/// The connection task: connect when there's something to send, keep at most the window in
/// flight, answer each message, and on any break answer every message in flight `Failed`.
async fn run(target: Target, mut requests: mpsc::Receiver<Request>) {
    let stream_id = ductus_link::stream_id(&target.engine, &target.sending_interface, &target.destination);
    let mut waiting: VecDeque<Request> = VecDeque::new();
    loop {
        // Nothing to send: wait for something (or for every worker to have let go).
        if waiting.is_empty() {
            match requests.recv().await {
                Some(r) => waiting.push_back(r),
                None => return,
            }
        }
        let connected = connect(&target, &stream_id).await;
        let (mut wire, window) = match connected {
            Ok(c) => c,
            Err(e) => {
                let why = format!("{e:#}");
                tracing::warn!(host = %target.host, port = target.port, error = %why, "link: can't connect");
                // What's waiting now fails; the workers' back-off decides when to try again.
                for r in waiting.drain(..) {
                    let _ = r.answer.send(Answer::Failed(why.clone()));
                }
                while let Ok(r) = requests.try_recv() {
                    let _ = r.answer.send(Answer::Failed(why.clone()));
                }
                continue;
            }
        };
        let ended = session(&mut wire, window, &mut waiting, &mut requests).await;
        let why = match &ended {
            Ok(()) => "the receiver closed the connection".to_string(),
            Err(e) => format!("{e:#}"),
        };
        if let Err(e) = &ended {
            tracing::warn!(host = %target.host, port = target.port, error = %format!("{e:#}"), "link connection ended");
        }
        for r in waiting.drain(..) {
            let _ = r.answer.send(Answer::Failed(why.clone()));
        }
        if requests.is_closed() && requests.is_empty() {
            return;
        }
    }
}

type Stream = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;

/// Connect, check the handshake, say `hello`, and read `welcome`: the connection and its window.
async fn connect(target: &Target, stream_id: &str) -> Result<(Wire<Stream>, u32)> {
    let open = async {
        let tcp = tokio::net::TcpStream::connect((target.host.as_str(), target.port))
            .await
            .with_context(|| format!("connecting to {}:{}", target.host, target.port))?;
        let _ = tcp.set_nodelay(true);
        let mut config = (*target.tls).clone();
        config.alpn_protocols = vec![ductus_link::ALPN.to_vec()];
        let name = rustls::pki_types::ServerName::try_from(target.host.clone())
            .map_err(|_| anyhow!("`{}` isn't a host name", target.host))?;
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .map_err(|e| anyhow!("TLS: {}", crate::tls::outbound_failure(&e).unwrap_or_else(|| e.to_string())))?;
        let session = tls.get_ref().1;
        if session.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3) {
            bail!("the receiver speaks {:?}; a link is TLS 1.3 only", session.protocol_version());
        }
        if session.alpn_protocol() != Some(ductus_link::ALPN) {
            bail!("{}:{} isn't a Ductus link port (no ALPN `ductus-link/1`)", target.host, target.port);
        }
        let mut wire = Wire::new(tls);
        wire.send(&Frame::Hello(Hello {
            versions: ductus_link::VERSIONS.to_vec(),
            interface: target.interface.clone(),
            stream: stream_id.into(),
            engine: target.engine.clone(),
            resume: true,
        }))
        .await?;
        match wire.next().await? {
            Some(Frame::Welcome(w)) if w.version == 1 => Ok((wire, w.window)),
            Some(Frame::Welcome(w)) => bail!("the receiver chose version {}", w.version),
            Some(Frame::Refused(why)) => bail!("the receiver refused: {why}"),
            Some(Frame::Bye(why)) => bail!("the receiver closed: {why}"),
            Some(other) => bail!("the receiver answered `hello` with `{}`", other.name()),
            None => bail!("the receiver closed without a `welcome`"),
        }
    };
    tokio::time::timeout(target.timeout, open).await.map_err(|_| anyhow!("no `welcome` within {:?}", target.timeout))?
}

/// One connection's life: send what workers hand over (up to the window in flight), answer
/// what the receiver acknowledges. Returns when the connection ends; `waiting` then holds what
/// was in flight or not yet sent.
async fn session(
    wire: &mut Wire<Stream>,
    mut window: u32,
    waiting: &mut VecDeque<Request>,
    requests: &mut mpsc::Receiver<Request>,
) -> Result<()> {
    // In flight, by link id, in the order sent.
    let mut flight: HashMap<ductus_link::Id, oneshot::Sender<Answer>> = HashMap::new();
    let mut order: VecDeque<ductus_link::Id> = VecDeque::new();
    let mut paused = false;
    // Whether any worker still holds the link (once none does, finish what's in flight and close).
    let mut open = true;
    let mut idle = tokio::time::interval(ductus_link::PING_EVERY);
    idle.tick().await;
    let mut last_heard = tokio::time::Instant::now();
    let result: Result<()> = async {
        loop {
            if !open && flight.is_empty() && waiting.is_empty() {
                let _ = wire.send(&Frame::Bye("the destination stopped".into())).await;
                return Ok(());
            }
            // Send what's waiting, while the window has room.
            let mut wrote = false;
            while !paused && (flight.len() as u32) < window {
                let Some(r) = waiting.pop_front().or_else(|| requests.try_recv().ok()) else { break };
                let id = r.message.link_id();
                wire.put(&Frame::Message(r.message))?;
                flight.insert(id, r.answer);
                order.push_back(id);
                wrote = true;
            }
            if wrote {
                wire.flush().await?;
            }
            let room = !paused && (flight.len() as u32) < window;
            tokio::select! {
                frame = wire.next() => {
                    last_heard = tokio::time::Instant::now();
                    match frame? {
                        None => return Ok(()),
                        Some(Frame::Ack(ack)) => {
                            for id in ack.stored.iter().chain(&ack.duplicate) {
                                if let Some(answer) = flight.remove(id) {
                                    let _ = answer.send(Answer::Stored);
                                }
                            }
                            order.retain(|id| flight.contains_key(id));
                        }
                        Some(Frame::Nack(n)) => {
                            let id = (n.lane, n.id);
                            if let Some(answer) = flight.remove(&id) {
                                let _ = answer.send(match n.retry {
                                    Retry::Never => Answer::Refused(format!("refused by the receiver: {}", n.error)),
                                    Retry::Transient => Answer::Failed(format!("the receiver couldn't store it: {}", n.error)),
                                });
                            }
                            order.retain(|i| *i != id);
                            if n.retry == Retry::Transient {
                                // Everything after it on this connection was dropped unstored.
                                bail!("the receiver couldn't store message {} (lane {}): {}", n.id, n.lane, n.error);
                            }
                        }
                        Some(Frame::Window(n)) => window = n,
                        Some(Frame::Pause(_)) => paused = true,
                        Some(Frame::Resume) => paused = false,
                        Some(Frame::Ping) => wire.send(&Frame::Pong).await?,
                        Some(Frame::Pong) => {}
                        Some(Frame::Bye(why)) => bail!("the receiver closed: {why}"),
                        Some(other) => bail!("the receiver sent `{}`", other.name()),
                    }
                }
                r = requests.recv(), if open && room && waiting.is_empty() => match r {
                    Some(r) => waiting.push_back(r),
                    // Every worker let go: close once nothing's in flight (checked at the top).
                    None => open = false,
                },
                _ = idle.tick() => {
                    if last_heard.elapsed() >= ductus_link::SILENT_FOR {
                        bail!("the receiver sent nothing for {:?}", ductus_link::SILENT_FOR);
                    }
                    wire.send(&Frame::Ping).await?;
                }
            }
        }
    }
    .await;
    // What was in flight, unanswered: failed (sent again later; the receiver knows what it stored).
    let why = match &result {
        Ok(()) => "the connection closed before the receiver answered".to_string(),
        Err(e) => format!("{e:#}"),
    };
    for id in order {
        if let Some(answer) = flight.remove(&id) {
            let _ = answer.send(Answer::Failed(why.clone()));
        }
    }
    result
}
