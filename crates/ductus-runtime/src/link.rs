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

use crate::fault::Fault;
use crate::ingest::Intake;
use crate::provenance::{Arrived, Chains, Checker};
use anyhow::{Context, Result, anyhow, bail};
use bytes::BytesMut;
use chrono::{DateTime, Utc};
use ductus_core::config::{LinkContract, OnMismatch};
use ductus_core::tls::{Presented, SubjectPattern};
use ductus_link::{Ack, Frame, Hello, Message, Nack, Retry, Welcome};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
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

/// What a link says when its interface's gate is closed (`ductus drain`).
const DRAINING: &str = "the receiving engine is draining";

/// An operator's pause of a link-sourced interface (`ductus pause <interface> --link`): its
/// sending engines hold their messages until `until`, or until it's resumed. Saved (migration
/// 0039), so it holds across a restart of this engine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkPause {
    pub at: DateTime<Utc>,
    /// The API token that paused it.
    pub by: String,
    pub reason: Option<String>,
    /// When it ends by itself (none: when someone resumes it).
    pub until: Option<DateTime<Utc>>,
}

impl LinkPause {
    /// The pause a stored row holds, if it's still on.
    pub fn from_row(row: ductus_store::LinkPauseRow) -> Option<Self> {
        let pause = Self {
            at: row.link_paused_at?,
            by: row.link_paused_by.unwrap_or_default(),
            reason: row.link_pause_reason,
            until: row.link_paused_until,
        };
        pause.on(Utc::now()).then_some(pause)
    }

    /// Whether it's still on at `now`: a pause ends by itself at its `until`.
    pub fn on(&self, now: DateTime<Utc>) -> bool {
        self.until.is_none_or(|u| u > now)
    }
}

/// What a link connection says about taking messages: a pause (the interface's gate closed by a
/// drain, or an operator's pause still on), or nothing (it takes them).
fn holding(open: bool, operator: Option<&LinkPause>) -> Option<ductus_link::Pause> {
    if !open {
        return Some(ductus_link::Pause { until: None, reason: DRAINING.into() });
    }
    operator.map(|p| ductus_link::Pause {
        until: p.until.map(|u| u.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
        reason: p.reason.clone().unwrap_or_else(|| "paused by an operator (no reason given yet)".into()),
    })
}

/// The window a receiving connection asks for, from how long its batches take to store: halved
/// when one takes longer than [`Pace::SLOW`] (the store is falling behind: fewer in flight means
/// less to send again after a failure and acks that say so sooner), doubled back after
/// [`Pace::FAST_RUN`] batches in a row under [`Pace::FAST`]. Never below [`Pace::LEAST`]: a link
/// never stops its sender this way (a pause does that, and says why).
#[derive(Debug)]
struct Pace {
    window: u32,
    fast: u32,
}

impl Pace {
    const SLOW: Duration = Duration::from_secs(1);
    const FAST: Duration = Duration::from_millis(250);
    const FAST_RUN: u32 = 4;
    const LEAST: u32 = 16;

    fn new() -> Self {
        Self { window: ductus_link::DEFAULT_WINDOW, fast: 0 }
    }

    /// A batch took `took` to store: the new window to say, if it changed.
    fn after(&mut self, took: Duration) -> Option<u32> {
        let before = self.window;
        if took > Self::SLOW {
            self.fast = 0;
            self.window = (self.window / 2).max(Self::LEAST);
        } else if took < Self::FAST {
            self.fast += 1;
            if self.fast >= Self::FAST_RUN {
                self.fast = 0;
                self.window = (self.window * 2).min(ductus_link::DEFAULT_WINDOW);
            }
        } else {
            self.fast = 0;
        }
        (self.window != before).then_some(self.window)
    }
}

/// The interfaces here that take links, by name: what a `hello` is checked against.
#[derive(Default)]
pub struct Inbound {
    interfaces: Mutex<HashMap<String, Arc<Receiving>>>,
    /// Operators' pauses, by interface: apart from `interfaces`, so a pause outlives its source's
    /// restart in place. Each connection to the interface watches its switch.
    pauses: Mutex<HashMap<String, Arc<watch::Sender<Option<LinkPause>>>>>,
}

struct Receiving {
    intake: Arc<Intake>,
    from: Vec<SubjectPattern>,
    /// What the interface takes (`welcome`'s contract), and what a sender that differs gets.
    expects: ductus_link::Contract,
    on_mismatch: OnMismatch,
    /// Checks what the engines on a message's way signed (`signed`).
    signed: Option<Checker>,
}

/// One side's contract: its format, its ordering key as written, and what it declares.
pub fn contract(format: &str, key: Option<&ductus_core::keys::Key>, declared: &LinkContract) -> ductus_link::Contract {
    ductus_link::Contract {
        format: format.to_string(),
        key: key.map(ToString::to_string),
        types: declared.types.clone(),
        version: declared.version.clone(),
    }
}

impl Inbound {
    /// `name` takes links from the engines `from` names (a source starting, or changed in place),
    /// expecting what `expects` says.
    pub fn add(
        &self,
        name: &str,
        intake: Arc<Intake>,
        from: &[String],
        expects: ductus_link::Contract,
        on_mismatch: OnMismatch,
        signed: Option<Checker>,
    ) -> Result<()> {
        let from = from.iter().map(|p| SubjectPattern::parse(p)).collect::<Result<Vec<_>>>()?;
        self.interfaces
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.into(), Arc::new(Receiving { intake, from, expects, on_mismatch, signed }));
        Ok(())
    }

    /// `name` no longer takes links (its source stopped): its open connections end at their next batch.
    pub fn remove(&self, name: &str) {
        self.interfaces.lock().unwrap_or_else(|e| e.into_inner()).remove(name);
    }

    fn get(&self, name: &str) -> Option<Arc<Receiving>> {
        self.interfaces.lock().unwrap_or_else(|e| e.into_inner()).get(name).cloned()
    }

    /// Whether `name` takes links here now.
    pub fn takes(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    fn pause_switch(&self, name: &str) -> Arc<watch::Sender<Option<LinkPause>>> {
        let mut pauses = self.pauses.lock().unwrap_or_else(|e| e.into_inner());
        pauses.entry(name.into()).or_insert_with(|| Arc::new(watch::Sender::new(None))).clone()
    }

    /// Set (or end, with `None`) `name`'s pause: its connections say it to their senders at once.
    pub fn set_pause(&self, name: &str, pause: Option<LinkPause>) {
        self.pause_switch(name).send_replace(pause);
    }

    /// `name`'s pause, if one is on.
    pub fn paused(&self, name: &str) -> Option<LinkPause> {
        let pauses = self.pauses.lock().unwrap_or_else(|e| e.into_inner());
        pauses.get(name).and_then(|p| p.borrow().clone()).filter(|p| p.on(Utc::now()))
    }

    /// The saved pauses still on (at the listener's start, beside the engine's: a connection taken
    /// before they're read waits for them, so none is welcomed as unpaused by mistake).
    async fn load_pauses(&self, store: &ductus_store::Store) -> Result<()> {
        for (name, row) in store.link_pauses().await? {
            if let Some(pause) = LinkPause::from_row(row) {
                tracing::warn!(interface = %name, by = %pause.by, until = ?pause.until, "links paused: sending engines hold their messages until `ductus resume {name} --link`");
                self.set_pause(&name, Some(pause));
            }
        }
        Ok(())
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
        // Before the first connection: none is welcomed unpaused while its interface is paused.
        // Until they're read, connections wait in the listen backlog (with the database out of
        // reach, nothing they sent could be stored anyway).
        let mut said = false;
        while let Err(e) = receiver.inbound.load_pauses(&receiver.store).await {
            if !said {
                tracing::error!(error = %format!("{e:#}"), "link listener: can't read the saved link pauses; trying again every second");
                said = true;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                _ = stop.cancelled() => return,
            }
        }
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
pub(crate) fn engine_name(presented: &Presented) -> Option<String> {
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
        // `ductus doctor` on the sending engine: the handshake was its check.
        Ok(Ok(Some(Frame::Bye(_)))) => {
            tracing::debug!(engine = %engine, "a link checked (handshake, then `bye`)");
            return Ok(());
        }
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
    // What the sender says it sends against what this interface takes (a 1.0 sender says
    // nothing: nothing to compare).
    let differs = hello.contract.as_ref().map(|c| ductus_link::differences(c, &receiving.expects)).unwrap_or_default();
    if !differs.is_empty() {
        if receiving.on_mismatch == OnMismatch::Refuse {
            let why = format!("interface `{}`'s contract differs: {}", hello.interface, differs.join("; "));
            return Err(refuse(&mut wire, why).await);
        }
        tracing::warn!(
            engine = %engine, interface = %hello.interface, differs = %differs.join("; "),
            "a sending engine's link contract differs from this interface's (taken: `on_mismatch: warn`)"
        );
    }
    let stream = receiver.store.link_stream(&engine, &hello.stream, &hello.interface, None).await?;
    // What it watches to say whether it takes messages (the operator's pause, the interface's
    // drain gate), and what it says now: in `welcome` itself, since a sender starts sending on it
    // (a `pause` right after came too late: what was sent before it was stored while paused).
    let mut pauses = receiver.inbound.pause_switch(&hello.interface).subscribe();
    let mut gate = receiving.intake.gate.watch();
    let operator = pauses.borrow_and_update().clone().filter(|p| p.on(Utc::now()));
    let mut said = holding(*gate.borrow_and_update(), operator.as_ref());
    wire.send(&Frame::Welcome(Welcome {
        version: 1,
        window: ductus_link::DEFAULT_WINDOW,
        engine: receiver.engine.clone(),
        pause: said.clone(),
        contract: Some(receiving.expects.clone()),
    }))
    .await?;
    tracing::info!(engine = %engine, interface = %hello.interface, resume = hello.resume, paused = said.is_some(), "link connected");

    let mut sender_interface: Option<String> = None;
    let mut idle = tokio::time::interval(ductus_link::PING_EVERY);
    idle.tick().await;
    let mut last_heard = tokio::time::Instant::now();
    let mut pace = Pace::new();
    // The signers' certificates this connection brought: each comes once.
    let mut chains = Chains::new();
    let mut unproven_said: Option<tokio::time::Instant> = None;
    loop {
        // A pause began, changed or ended (by an operator, a drain, or its `until`): say so.
        let now = Utc::now();
        let operator = pauses.borrow_and_update().clone().filter(|p| p.on(now));
        let wanted = holding(*gate.borrow_and_update(), operator.as_ref());
        if wanted != said {
            match &wanted {
                Some(p) => {
                    tracing::info!(engine = %engine, interface = %hello.interface, until = ?p.until, reason = %p.reason, "link: told the sender to pause");
                    wire.send(&Frame::Pause(p.clone())).await?;
                }
                None => {
                    tracing::info!(engine = %engine, interface = %hello.interface, "link: told the sender to resume");
                    wire.send(&Frame::Resume).await?;
                }
            }
            said = wanted;
        }
        let ends = operator.and_then(|p| p.until).map(|u| (u - now).to_std().unwrap_or_default());
        let frame = tokio::select! {
            frame = wire.next() => frame?,
            Ok(()) = pauses.changed() => continue,
            Ok(()) = gate.changed() => continue,
            _ = tokio::time::sleep(ends.unwrap_or_default()), if ends.is_some() => continue,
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
        // Messages that were on their way when a pause was said are stored as any others: a
        // pause asks the sender to send no more, it doesn't refuse what's here (a drain's closed
        // gate does, below).
        let started = std::time::Instant::now();
        let brought: Vec<_> = (batch.iter().filter_map(|m| m.meta.provenance.as_ref()))
            .flat_map(|p| crate::provenance::from_wire(&p.certs))
            .filter(|(name, _)| !chains.contains_key(name))
            .collect();
        chains.extend(brought.iter().cloned());
        if chains.len() > MOST_CERTIFICATES {
            bail!("`{engine}` sent more than {MOST_CERTIFICATES} signers' certificates on one connection");
        }
        let mut refused = Vec::new();
        if let Some(checker) = &receiving.signed {
            let now = rustls::pki_types::UnixTime::now();
            batch.retain(|m| {
                let steps = m.meta.provenance.as_ref().map(|p| p.steps.as_slice()).unwrap_or_default();
                let Err(why) = checker.check(steps, &chains, &arrived(&engine, m), now) else { return true };
                crate::stats::add(&receiving.intake.stats.unproven);
                // Each refused one is in the sender's quarantine with its reason; here, once a minute.
                if unproven_said.is_none_or(|t| t.elapsed() >= Duration::from_secs(60)) {
                    unproven_said = Some(tokio::time::Instant::now());
                    tracing::warn!(engine = %engine, interface = %hello.interface, id = m.id, refused = checker.refuse, why = %why, "link: where a message comes from isn't proven");
                }
                if checker.refuse {
                    refused.push(nack(m, &format!("where it comes from isn't proven: {why}"), Retry::Never));
                }
                !checker.refuse
            });
        }
        let kept = async {
            let chains: Vec<_> =
                brought.iter().map(|(name, c)| (name.clone(), c.iter().map(|d| d.to_vec()).collect())).collect();
            receiver.store.keep_link_certificates(&chains).await?;
            if batch.is_empty() { Ok(Ack::default()) } else { store(&receiving.intake, stream, &batch).await }
        };
        match kept.await {
            Ok(ack) => {
                for nack in &refused {
                    wire.put(nack)?;
                }
                if !batch.is_empty() {
                    wire.put(&Frame::Ack(ack))?;
                }
                if let Some(window) = pace.after(started.elapsed()) {
                    tracing::info!(engine = %engine, interface = %hello.interface, window, took = ?started.elapsed(), "link: asked the sender for a different window");
                    wire.put(&Frame::Window(window))?;
                }
                wire.flush().await?;
            }
            Err(e) => {
                // Nothing of the batch was stored: say so for its first message, drop the rest
                // of the connection unstored (the sender sends again from each lane's first
                // unacknowledged), and close. In a drain the sender was told to pause first (at
                // the top of the loop), so it holds these without counting a failure.
                let error = if e.is::<crate::gate::Closed>() {
                    // The gate closed while this batch was being read: the pause before the nack,
                    // so the sender holds these instead of counting a failure.
                    if said.as_ref().is_none_or(|p| p.reason != DRAINING) {
                        wire.put(&Frame::Pause(ductus_link::Pause { until: None, reason: DRAINING.into() }))?;
                    }
                    DRAINING.to_string()
                } else {
                    tracing::error!(interface = %hello.interface, error = %format!("{e:#}"), "storing a link's batch failed");
                    "temporarily unable to store the message".to_string()
                };
                // Those refused are sent again with the rest, and refused then.
                let Some(first) = batch.first() else { bail!("keeping a signer's certificate: {e:#}") };
                let _ = wire.send(&nack(first, &error, Retry::Transient)).await;
                return Ok(());
            }
        }
    }
}

/// The most signers' certificates one connection may bring: an engine relaying for more than this
/// many others is sent on to a new connection, which starts counting again.
const MOST_CERTIFICATES: usize = 1024;

/// What a message's last step must say.
fn arrived<'a>(engine: &'a str, m: &'a Message) -> Arrived<'a> {
    Arrived { engine, id: m.id, resend: m.resend, received_at: m.received_at, payload: &m.payload }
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
            first: m.meta.origin.as_ref().map(|o| ductus_store::LinkFirst {
                engine: o.engine.clone(),
                id: o.id as i64,
                received_at: chrono::DateTime::from_timestamp_micros(o.received_at).unwrap_or_default(),
            }),
            provenance: m.meta.provenance.as_ref().and_then(|p| serde_json::to_string(&p.steps).ok()),
        })
        .collect();
    let traces: Vec<Option<&str>> = batch.iter().map(|m| m.meta.trace.as_deref()).collect();
    let stored = intake.accept_link(stream, &payloads, &ids, &traces).await?;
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
#[derive(Debug, PartialEq, Eq)]
pub enum Answer {
    /// Stored by the receiver (now, or before: sent again after a lost ack).
    Stored,
    /// The receiving interface refuses it for good: quarantine it here, with this reason.
    Refused(Fault),
    /// Not stored, for this reason: send it again later (the receiver's database, a broken
    /// connection, a refused `hello`). Whether it's the one that failed or one dropped after it
    /// is in the reason. Counts toward the destination's `retry.max_attempts`.
    Failed(Fault),
    /// Not stored because the receiver paused this link (a drain, an operator's planned pause):
    /// send it again once it takes messages. Not a failure: no attempt is counted.
    Held(String),
}

/// A message to send, and where its answer goes.
struct Request {
    message: Message,
    answer: oneshot::Sender<Answer>,
}

/// Where a `ductus:` destination sends: its connection's settings.
pub struct Target {
    /// The receiving engines, in the order tried: the destination's `host:port`, then each
    /// `standby`.
    pub receivers: Vec<(String, u16)>,
    /// The interface on the receiving engine.
    pub interface: String,
    pub tls: Arc<rustls::ClientConfig>,
    pub timeout: Duration,
    /// `stream_id`'s parts: this engine's name for itself (its certificate's entry), the sending
    /// interface and destination.
    pub engine: String,
    pub sending_interface: String,
    pub destination: String,
    /// What this destination sends (`hello`'s contract).
    pub contract: ductus_link::Contract,
    /// Signs each message's provenance with the certificate it presents (`sign: true`).
    pub signer: Option<Arc<crate::tls::Pair>>,
}

/// What a `ductus:` destination's receiver last said about taking messages: shown on the
/// destination's page (`Engine::diagnose`), and what its stall alert waits for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    /// Connected now: a `welcome` taken, and the connection not ended since.
    pub connected: bool,
    /// The receiving engine's name, from its `welcome`.
    pub engine: Option<String>,
    /// How many messages it takes in flight: its `welcome`'s, then its latest `window`.
    pub window: u32,
    /// Its pause, while it holds this destination's messages.
    pub paused: Option<Held>,
    /// How what this destination sends differs from what the receiving interface takes (its
    /// `welcome`'s contract): empty when they agree, or when the receiver said nothing (1.0).
    pub differs: Vec<String>,
    /// The receiver connected to last (`host:port`), and whether it's a `standby` (1.2.9): kept
    /// while disconnected, since the next connection tries it first.
    pub receiver: Option<String>,
    pub standby: bool,
    /// Since when it has sent to a standby (the first connection to one after `host`); none
    /// while on `host`.
    pub standby_since: Option<DateTime<Utc>>,
    /// How many times the link has moved to another receiver.
    pub switches: u64,
}

impl Default for Said {
    fn default() -> Self {
        Self {
            connected: false,
            engine: None,
            window: ductus_link::DEFAULT_WINDOW,
            paused: None,
            differs: Vec::new(),
            receiver: None,
            standby: false,
            standby_since: None,
            switches: 0,
        }
    }
}

/// A receiver's pause, as this side knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Held {
    /// When it was first said (kept across a reconnect that says it again).
    pub since: DateTime<Utc>,
    /// When the receiver said it ends (none: when it says `resume`).
    pub until: Option<DateTime<Utc>>,
    pub reason: String,
}

impl Held {
    /// Kept while disconnected: a pause with an end still ahead (the receiving engine restarted
    /// in its maintenance window). One without an end isn't: a receiver gone without saying when
    /// it's back is down, as any receiver can be (spec "Backpressure and planned pauses").
    fn kept(&self, now: DateTime<Utc>) -> bool {
        self.until.is_some_and(|u| u > now)
    }

    fn of(pause: &ductus_link::Pause, before: Option<&Held>) -> Self {
        Held {
            since: before.map(|h| h.since).unwrap_or_else(Utc::now),
            until: pause.until.as_deref().and_then(|u| DateTime::parse_from_rfc3339(u).ok()).map(|u| u.to_utc()),
            reason: pause.reason.clone(),
        }
    }
}

/// One `ductus:` destination's connection, shared by its workers.
pub struct Link {
    requests: mpsc::Sender<Request>,
    said: Arc<watch::Sender<Said>>,
    signer: Option<Arc<crate::tls::Pair>>,
}

impl Link {
    /// The destination's link; its connection opens at the first message, on `io` (the engine's
    /// main runtime: workers run on threads of their own), and ends when every worker holding it
    /// has let it go.
    pub fn new(target: Target, io: &tokio::runtime::Handle) -> Arc<Self> {
        let (requests, rx) = mpsc::channel(BATCH);
        let said = Arc::new(watch::Sender::new(Said::default()));
        let signer = target.signer.clone();
        io.spawn(run(target, rx, said.clone()));
        Arc::new(Self { requests, said, signer })
    }

    /// What signs each message, when it's to be signed.
    pub fn signer(&self) -> Option<&Arc<crate::tls::Pair>> {
        self.signer.as_ref()
    }

    /// Hand `message` to the connection; its answer comes on the receiver returned. Waits only
    /// while the receiver's window is full, or it paused this link.
    pub async fn send(&self, message: Message) -> oneshot::Receiver<Answer> {
        let (answer, rx) = oneshot::channel();
        if let Err(mpsc::error::SendError(r)) = self.requests.send(Request { message, answer }).await {
            let _ = r.answer.send(Answer::Failed(Fault::plain("the link's connection task ended")));
        }
        rx
    }

    /// What the receiver last said, as it changes (the destination's page reads it).
    pub fn watch(&self) -> watch::Receiver<Said> {
        self.said.subscribe()
    }

    /// Wait until the receiver takes messages (its `resume`, or a reconnect that finds it
    /// unpaused), at most `most`.
    pub async fn taking(&self, most: Duration) {
        let mut said = self.said.subscribe();
        let _ = tokio::time::timeout(most, said.wait_for(|s| s.paused.is_none())).await;
    }
}

/// The connection task: connect when there's something to send, keep at most the window in
/// flight, answer each message, and on any break answer every message in flight (`Failed`, or
/// `Held` while the receiver had paused the link).
async fn run(target: Target, mut requests: mpsc::Receiver<Request>, said: Arc<watch::Sender<Said>>) {
    let stream_id = ductus_link::stream_id(&target.engine, &target.sending_interface, &target.destination);
    let mut waiting: VecDeque<Request> = VecDeque::new();
    // The receiver tried first: the one that answered last (a link stays with a standby).
    let mut current = 0;
    loop {
        // Nothing to send: wait for something (or for every worker to have let go).
        if waiting.is_empty() {
            match requests.recv().await {
                Some(r) => waiting.push_back(r),
                None => return,
            }
        }
        let connected = connect_any(&target, &stream_id, current).await;
        let (mut wire, welcome, at) = match connected {
            Ok(c) => c,
            Err(why) => {
                // What's waiting now fails (or is held, while a pause said to be on is); the
                // workers' back-off decides when to try again.
                let answer = |why: &str| match said.borrow().paused.as_ref().filter(|h| h.kept(Utc::now())) {
                    Some(h) => Answer::Held(format!("{}: {why}", held_words(h))),
                    None => Answer::Failed(Fault::plain(why)),
                };
                for r in waiting.drain(..) {
                    let _ = r.answer.send(answer(&why));
                }
                while let Ok(r) = requests.try_recv() {
                    let _ = r.answer.send(answer(&why));
                }
                continue;
            }
        };
        // A pause said before is said again in `welcome` if it's still on; its start is kept then.
        // The session starts paused when `welcome` says so: nothing is sent before it.
        let before = said.borrow().paused.clone();
        let paused = welcome.pause.as_ref().map(|p| Held::of(p, before.as_ref()));
        // What the receiving interface takes against what this destination sends: said once per
        // connection, and shown on the destination's page while it lasts.
        let differs = welcome
            .contract
            .as_ref()
            .map(|theirs| ductus_link::differences(&target.contract, theirs))
            .unwrap_or_default();
        if !differs.is_empty() {
            tracing::warn!(
                receiver = %format!("{}:{}", target.receivers[at].0, target.receivers[at].1),
                interface = %target.interface, differs = %differs.join("; "),
                "link: what this destination sends differs from what the receiving interface takes"
            );
        }
        let (host, port) = &target.receivers[at];
        let receiver = format!("{host}:{port}");
        if at != current {
            let from = &target.receivers[current];
            tracing::warn!(
                from = %format!("{}:{}", from.0, from.1), to = %receiver, interface = %target.sending_interface,
                destination = %target.destination, "link: switched to another receiver"
            );
        }
        let switched = at != current;
        current = at;
        said.send_modify(|s| {
            let standby_since = match at {
                0 => None,
                _ => s.standby_since.filter(|_| s.standby).or_else(|| Some(Utc::now())),
            };
            *s = Said {
                connected: true,
                engine: Some(welcome.engine.clone()),
                window: welcome.window,
                paused,
                differs,
                receiver: Some(receiver.clone()),
                standby: at > 0,
                standby_since,
                switches: s.switches + u64::from(switched),
            }
        });
        let ended = session(&mut wire, &mut waiting, &mut requests, &said, before).await;
        let why = match &ended {
            Ok(()) => "the receiver closed the connection".to_string(),
            Err(e) => format!("{e:#}"),
        };
        if let Err(e) = &ended {
            tracing::warn!(receiver = %receiver, error = %format!("{e:#}"), "link connection ended");
        }
        let held = said.borrow().paused.clone();
        for r in waiting.drain(..) {
            let _ = r.answer.send(match &held {
                Some(h) => Answer::Held(format!("{}: {why}", held_words(h))),
                None => Answer::Failed(Fault::plain(&why)),
            });
        }
        said.send_modify(|s| {
            s.connected = false;
            if s.paused.as_ref().is_some_and(|h| !h.kept(Utc::now())) {
                s.paused = None;
            }
        });
        if requests.is_closed() && requests.is_empty() {
            return;
        }
    }
}

/// A receiver's pause in a sentence, for a held message's reason.
fn held_words(h: &Held) -> String {
    match h.until {
        Some(until) => {
            format!("held: the receiver paused this link until {}: {}", until.format("%Y-%m-%d %H:%M UTC"), h.reason)
        }
        None => format!("held: the receiver paused this link: {}", h.reason),
    }
}

type Stream = tokio_rustls::client::TlsStream<tokio::net::TcpStream>;

/// Connect to the first receiver that answers, starting at `first` and going round the list:
/// the connection, what it said, and which receiver it is. When none answers, why each didn't
/// (one line for a destination without a standby, as before 1.2.9).
async fn connect_any(target: &Target, stream_id: &str, first: usize) -> Result<(Wire<Stream>, Welcome, usize), String> {
    let n = target.receivers.len();
    let mut failed = Vec::new();
    for at in (0..n).map(|i| (first + i) % n) {
        let (host, port) = &target.receivers[at];
        match connect(target, host, *port, stream_id).await {
            Ok((wire, welcome)) => return Ok((wire, welcome, at)),
            Err(e) => {
                let why = format!("{e:#}");
                tracing::warn!(host = %host, port, error = %why, "link: can't connect");
                failed.push(if n == 1 { why } else { format!("{host}:{port}: {why}") });
            }
        }
    }
    Err(failed.join("; "))
}

/// Connect and check the handshake: a TLS 1.3 connection speaking ALPN `ductus-link/1`.
async fn handshake(target: &Target, host: &str, port: u16) -> Result<Stream> {
    let tcp =
        tokio::net::TcpStream::connect((host, port)).await.with_context(|| format!("connecting to {host}:{port}"))?;
    let _ = tcp.set_nodelay(true);
    let mut config = (*target.tls).clone();
    config.alpn_protocols = vec![ductus_link::ALPN.to_vec()];
    let name =
        rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|_| anyhow!("`{host}` isn't a host name"))?;
    let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|e| anyhow!("TLS: {}", crate::tls::outbound_failure(&e).unwrap_or_else(|| e.to_string())))?;
    let session = tls.get_ref().1;
    if session.protocol_version() != Some(rustls::ProtocolVersion::TLSv1_3) {
        bail!("the receiver speaks {:?}; a link is TLS 1.3 only", session.protocol_version());
    }
    if session.alpn_protocol() != Some(ductus_link::ALPN) {
        bail!("{host}:{port} isn't a Ductus link port (no ALPN `ductus-link/1`)");
    }
    Ok(tls)
}

/// Connect, check the handshake, say `hello`, and read `welcome`: the connection, and what the
/// receiver said.
async fn connect(target: &Target, host: &str, port: u16, stream_id: &str) -> Result<(Wire<Stream>, Welcome)> {
    let open = async {
        let mut wire = Wire::new(handshake(target, host, port).await?);
        wire.send(&Frame::Hello(Hello {
            versions: ductus_link::VERSIONS.to_vec(),
            interface: target.interface.clone(),
            stream: stream_id.into(),
            engine: target.engine.clone(),
            resume: true,
            contract: Some(target.contract.clone()),
        }))
        .await?;
        match wire.next().await? {
            Some(Frame::Welcome(w)) if w.version == 1 => Ok((wire, w)),
            Some(Frame::Welcome(w)) => bail!("the receiver chose version {}", w.version),
            Some(Frame::Refused(why)) => bail!("the receiver refused: {why}"),
            Some(Frame::Bye(why)) => bail!("the receiver closed: {why}"),
            Some(other) => bail!("the receiver answered `hello` with `{}`", other.name()),
            None => bail!("the receiver closed without a `welcome`"),
        }
    };
    tokio::time::timeout(target.timeout, open).await.map_err(|_| anyhow!("no `welcome` within {:?}", target.timeout))?
}

/// One connection's life: send what workers hand over (up to the window in flight, nothing while
/// paused), answer what the receiver acknowledges, keep `said` up to date. Returns when the
/// connection ends; `waiting` then holds what was not yet sent. `before`: the pause said on the
/// connection before this one, if any.
async fn session<S: AsyncRead + AsyncWrite + Unpin>(
    wire: &mut Wire<S>,
    waiting: &mut VecDeque<Request>,
    requests: &mut mpsc::Receiver<Request>,
    said: &watch::Sender<Said>,
    before: Option<Held>,
) -> Result<()> {
    // In flight, by link id, in the order sent.
    let mut flight: HashMap<ductus_link::Id, oneshot::Sender<Answer>> = HashMap::new();
    let mut order: VecDeque<ductus_link::Id> = VecDeque::new();
    let mut window = said.borrow().window;
    // `welcome`'s pause, which `run` put in `said`.
    let mut paused = said.borrow().paused.is_some();
    // Whether any worker still holds the link (once none does, finish what's in flight and close).
    let mut open = true;
    let mut idle = tokio::time::interval(ductus_link::PING_EVERY);
    idle.tick().await;
    let mut last_heard = tokio::time::Instant::now();
    // The signers' certificates this connection carried: each goes once.
    let mut carried = std::collections::HashSet::new();
    let result: Result<()> = async {
        loop {
            if !open && flight.is_empty() && waiting.is_empty() {
                let _ = wire.send(&Frame::Bye("the destination stopped".into())).await;
                return Ok(());
            }
            // Send what's waiting, while the window has room.
            let mut wrote = false;
            while !paused && (flight.len() as u32) < window {
                let Some(mut r) = waiting.pop_front().or_else(|| requests.try_recv().ok()) else { break };
                if let Some(p) = &mut r.message.meta.provenance {
                    p.certs.retain(|name, _| carried.insert(name.clone()));
                }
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
                                let held = said.borrow().paused.clone();
                                let _ = answer.send(match (n.retry, held) {
                                    (Retry::Never, _) => Answer::Refused(Fault::quoting(
                                        "refused by the receiver",
                                        format!("refused by the receiver: {}", n.error),
                                    )),
                                    (Retry::Transient, Some(h)) => Answer::Held(held_words(&h)),
                                    (Retry::Transient, None) => Answer::Failed(Fault::quoting(
                                        "the receiver couldn't store it",
                                        format!("the receiver couldn't store it: {}", n.error),
                                    )),
                                });
                            }
                            order.retain(|i| *i != id);
                            if n.retry == Retry::Transient {
                                // Everything after it on this connection was dropped unstored.
                                // Its reason is with the message: another engine's text can quote it.
                                bail!("the receiver couldn't store message {} (lane {})", n.id, n.lane);
                            }
                        }
                        Some(Frame::Window(n)) => {
                            window = n;
                            said.send_modify(|s| s.window = n);
                        }
                        Some(Frame::Pause(p)) => {
                            paused = true;
                            said.send_modify(|s| {
                                let earlier = s.paused.as_ref().or(before.as_ref());
                                s.paused = Some(Held::of(&p, earlier));
                            });
                        }
                        Some(Frame::Resume) => {
                            paused = false;
                            said.send_modify(|s| s.paused = None);
                        }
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
    // What was in flight, unanswered: sent again later (the receiver knows what it stored);
    // held, not failed, while the receiver had paused the link.
    let why = match &result {
        Ok(()) => "the connection closed before the receiver answered".to_string(),
        Err(e) => format!("{e:#}"),
    };
    let held = said.borrow().paused.clone();
    for id in order {
        if let Some(answer) = flight.remove(&id) {
            let _ = answer.send(match &held {
                Some(h) => Answer::Held(format!("{}: {why}", held_words(h))),
                None => Answer::Failed(Fault::plain(&why)),
            });
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_halves_when_storing_is_slow_and_comes_back_when_its_fast() {
        let mut pace = Pace::new();
        let (slow, fast, middling) = (Duration::from_secs(2), Duration::from_millis(20), Duration::from_millis(500));
        assert_eq!(pace.after(fast), None, "already at the most");
        assert_eq!(pace.after(slow), Some(128));
        assert_eq!(pace.after(slow), Some(64));
        assert_eq!(pace.after(slow), Some(32));
        assert_eq!(pace.after(slow), Some(16));
        assert_eq!(pace.after(slow), None, "never below 16: a pause says stop, with a reason");
        // Back up only after four fast batches in a row; a middling one starts the count again.
        for _ in 0..3 {
            assert_eq!(pace.after(fast), None);
        }
        assert_eq!(pace.after(middling), None);
        for _ in 0..3 {
            assert_eq!(pace.after(fast), None);
        }
        assert_eq!(pace.after(fast), Some(32));
        for _ in 0..12 {
            pace.after(fast);
        }
        assert_eq!(pace.window, ductus_link::DEFAULT_WINDOW, "and no further than the default");
    }

    #[test]
    fn a_connection_says_the_drain_first_then_an_operators_pause() {
        let until = Utc::now() + chrono::Duration::hours(2);
        let pause = LinkPause {
            at: Utc::now(),
            by: "ann".into(),
            reason: Some("planned maintenance".into()),
            until: Some(until),
        };
        assert_eq!(holding(true, None), None);
        assert_eq!(
            holding(true, Some(&pause)),
            Some(ductus_link::Pause {
                until: Some(until.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)),
                reason: "planned maintenance".into()
            })
        );
        assert_eq!(holding(false, Some(&pause)).map(|p| p.reason), Some(DRAINING.into()), "the drain wins");
        let unsaid = LinkPause { reason: None, until: None, ..pause.clone() };
        assert_eq!(holding(true, Some(&unsaid)).unwrap().reason, "paused by an operator (no reason given yet)");
        // A pause ends by itself at its `until`.
        assert!(pause.on(until - chrono::Duration::seconds(1)));
        assert!(!pause.on(until));
        assert!(unsaid.on(until + chrono::Duration::days(365)));
    }

    fn message(id: u64) -> Message {
        Message { id, lane: 0, resend: 0, received_at: 0, meta: Default::default(), payload: b"MSH|".to_vec().into() }
    }

    type Receiving = Wire<tokio::io::DuplexStream>;
    type Sending = (Receiving, mpsc::Sender<Request>, Arc<watch::Sender<Said>>, tokio::task::JoinHandle<Result<()>>);

    /// The sending side's session on one end of an in-memory connection; the test is the
    /// receiver on the other. Returns the receiver's end, a way to hand messages over, what the
    /// session keeps up to date, and the session's end.
    fn sending() -> Sending {
        sending_from(None)
    }

    /// As `sending`, with what `run` put in `said` from `welcome`'s pause.
    fn sending_from(paused: Option<Held>) -> Sending {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (tx, mut rx) = mpsc::channel(16);
        let said = Arc::new(watch::Sender::new(Said {
            connected: true,
            engine: Some("site-b".into()),
            paused,
            ..Default::default()
        }));
        let session = tokio::spawn({
            let said = said.clone();
            async move {
                let mut wire = Wire::new(ours);
                let mut waiting = VecDeque::new();
                session(&mut wire, &mut waiting, &mut rx, &said, None).await
            }
        });
        (Wire::new(theirs), tx, said, session)
    }

    async fn hand(tx: &mpsc::Sender<Request>, id: u64) -> oneshot::Receiver<Answer> {
        let (answer, rx) = oneshot::channel();
        tx.send(Request { message: message(id), answer }).await.unwrap();
        rx
    }

    async fn next(wire: &mut Receiving) -> Frame {
        tokio::time::timeout(Duration::from_secs(5), wire.next()).await.expect("a frame in time").unwrap().unwrap()
    }

    async fn until_said(said: &watch::Sender<Said>, what: impl Fn(&Said) -> bool) {
        let mut rx = said.subscribe();
        tokio::time::timeout(Duration::from_secs(5), rx.wait_for(|s| what(s))).await.expect("said in time").unwrap();
    }

    fn pause(until: Option<&str>, reason: &str) -> Frame {
        Frame::Pause(ductus_link::Pause { until: until.map(Into::into), reason: reason.into() })
    }

    #[tokio::test]
    async fn a_paused_link_sends_nothing_until_it_resumes() {
        let (mut receiver, tx, said, _session) = sending();
        receiver.send(&pause(Some("2026-12-03T02:30:00Z"), "planned maintenance")).await.unwrap();
        until_said(&said, |s| s.paused.is_some()).await;
        let held = said.borrow().paused.clone().unwrap();
        assert_eq!(held.until.unwrap().to_rfc3339(), "2026-12-03T02:30:00+00:00");
        assert_eq!(held.reason, "planned maintenance");

        let answer = hand(&tx, 1).await;
        let nothing = tokio::time::timeout(Duration::from_millis(300), receiver.next()).await;
        assert!(nothing.is_err(), "sent while paused: {nothing:?}");

        receiver.send(&Frame::Resume).await.unwrap();
        let Frame::Message(m) = next(&mut receiver).await else { panic!("a message after `resume`") };
        assert_eq!(m.id, 1);
        assert_eq!(said.borrow().paused, None);
        receiver.send(&Frame::Ack(Ack { stored: vec![(0, 1)], duplicate: vec![] })).await.unwrap();
        assert_eq!(answer.await.unwrap(), Answer::Stored);
    }

    #[tokio::test]
    async fn a_signers_certificate_goes_once_per_connection() {
        let (mut receiver, tx, _said, _session) = sending();
        for id in [1, 2] {
            let mut m = message(id);
            let certs = [("aa".to_string(), vec!["AQ==".to_string()])].into();
            m.meta.provenance = Some(ductus_link::Provenance { steps: Vec::new(), certs });
            let (answer, _rx) = oneshot::channel();
            tx.send(Request { message: m, answer }).await.unwrap();
        }
        for brought in [1, 0] {
            let Frame::Message(m) = next(&mut receiver).await else { panic!("not a message") };
            assert_eq!(m.meta.provenance.unwrap().certs.len(), brought, "message {}", m.id);
        }
    }

    /// A receiver already paused says so in `welcome`: the session starts paused and sends
    /// nothing, not even what was waiting when it connected (0.8.10.5: a `pause` right after
    /// `welcome` came after the first batch, which was stored while paused).
    #[tokio::test]
    async fn a_link_paused_at_welcome_sends_nothing_until_it_resumes() {
        let welcome = ductus_link::Pause { until: None, reason: "planned maintenance".into() };
        let (mut receiver, tx, said, _session) = sending_from(Some(Held::of(&welcome, None)));
        let answer = hand(&tx, 1).await;
        let nothing = tokio::time::timeout(Duration::from_millis(300), receiver.next()).await;
        assert!(nothing.is_err(), "sent while paused at welcome: {nothing:?}");
        assert_eq!(said.borrow().paused.as_ref().map(|h| h.reason.as_str()), Some("planned maintenance"));

        receiver.send(&Frame::Resume).await.unwrap();
        let Frame::Message(m) = next(&mut receiver).await else { panic!("a message after `resume`") };
        assert_eq!(m.id, 1);
        receiver.send(&Frame::Ack(Ack { stored: vec![(0, 1)], duplicate: vec![] })).await.unwrap();
        assert_eq!(answer.await.unwrap(), Answer::Stored);
    }

    #[tokio::test]
    async fn what_a_paused_receiver_turns_away_is_held_not_failed() {
        let (mut receiver, tx, said, session) = sending();
        let (first, second) = (hand(&tx, 1).await, hand(&tx, 2).await);
        for id in [1, 2] {
            let Frame::Message(m) = next(&mut receiver).await else { panic!("message {id}") };
            assert_eq!(m.id, id);
        }
        // The receiver drained: it says the pause, then can't store what was on its way.
        receiver.send(&pause(None, DRAINING)).await.unwrap();
        let nack = Nack { lane: 0, id: 1, error: DRAINING.into(), retry: Retry::Transient };
        receiver.send(&Frame::Nack(nack)).await.unwrap();
        for answer in [first, second] {
            match answer.await.unwrap() {
                Answer::Held(why) => {
                    assert!(
                        why.starts_with("held: the receiver paused this link: the receiving engine is draining"),
                        "{why}"
                    )
                }
                other => panic!("held, not {other:?}"),
            }
        }
        assert!(session.await.unwrap().is_err(), "the connection ends after a nack");
        assert!(said.borrow().paused.is_some(), "the session leaves the pause for `run` to judge");

        // Without a pause, the same nack is a failure (it counts toward `max_attempts`).
        let (mut receiver, tx, _, _session) = sending();
        let answer = hand(&tx, 7).await;
        next(&mut receiver).await;
        let nack = Nack { lane: 0, id: 7, error: "disk full".into(), retry: Retry::Transient };
        receiver.send(&Frame::Nack(nack)).await.unwrap();
        assert_eq!(
            answer.await.unwrap(),
            Answer::Failed(Fault::quoting(
                "the receiver couldn't store it",
                "the receiver couldn't store it: disk full"
            ))
        );
    }

    #[tokio::test]
    async fn the_window_bounds_what_is_in_flight_and_is_said() {
        let (mut receiver, tx, said, _session) = sending();
        receiver.send(&Frame::Window(2)).await.unwrap();
        until_said(&said, |s| s.window == 2).await;
        let answers = [hand(&tx, 1).await, hand(&tx, 2).await, hand(&tx, 3).await];
        for id in [1, 2] {
            let Frame::Message(m) = next(&mut receiver).await else { panic!("message {id}") };
            assert_eq!(m.id, id);
        }
        let third = tokio::time::timeout(Duration::from_millis(300), receiver.next()).await;
        assert!(third.is_err(), "a third in flight with a window of 2: {third:?}");
        receiver.send(&Frame::Ack(Ack { stored: vec![(0, 1)], duplicate: vec![] })).await.unwrap();
        let Frame::Message(m) = next(&mut receiver).await else { panic!("the third, once one was acked") };
        assert_eq!(m.id, 3);
        receiver.send(&Frame::Ack(Ack { stored: vec![(0, 3)], duplicate: vec![(0, 2)] })).await.unwrap();
        for answer in answers {
            assert_eq!(answer.await.unwrap(), Answer::Stored);
        }
    }

    #[test]
    fn a_pause_with_an_end_ahead_outlives_a_broken_connection() {
        let now = Utc::now();
        let held = |until| Held { since: now, until, reason: "planned maintenance".into() };
        assert!(held(Some(now + chrono::Duration::minutes(5))).kept(now));
        assert!(!held(Some(now - chrono::Duration::minutes(5))).kept(now));
        assert!(!held(None).kept(now), "a receiver gone without saying when it's back is down");
        // A pause said again after a reconnect keeps its start.
        let again = Held::of(&ductus_link::Pause { until: None, reason: "r".into() }, Some(&held(None)));
        assert_eq!(again.since, now);
    }
}
