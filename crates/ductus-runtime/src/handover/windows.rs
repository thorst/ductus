//! The handover on Windows: asked for over a named pipe (`CONTROL`), the new engine started by
//! `ductus-service.exe` (`crate::launcher`), which carries the two engines' conversation.

use super::*;
use std::ffi::OsStr;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, AsyncWriteExt, BufReader, Lines};
use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions};
use tokio::sync::oneshot;
use windows_sys::Win32::Foundation::{ERROR_PIPE_BUSY, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::System::Pipes::{GetNamedPipeServerProcessId, GetNamedPipeServerSessionId};

/// Where the service's engine listens for `ductus handover` and `ductus reload`.
pub const CONTROL: &str = r"\\.\pipe\ductus-control";

/// Who may ask: SYSTEM, administrators, and the engine's own account (the pipe's owner). Nobody
/// else may even open it.
const MAY_ASK: &str = "D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;OW)";

/// A line to write, and who waits to hear it was.
type Line = (Vec<u8>, Option<oneshot::Sender<io::Result<()>>>);

/// One JSON value per line, both ways.
pub(super) struct Lined {
    read: Lines<BufReader<Box<dyn AsyncRead + Send + Unpin>>>,
    /// To a task that writes, so a `Drop` can send without waiting.
    write: mpsc::UnboundedSender<Line>,
}

impl Lined {
    fn new(pipe: impl AsyncRead + AsyncWrite + Send + 'static) -> Self {
        let (read, mut out) = tokio::io::split(pipe);
        let (write, mut lines) = mpsc::unbounded_channel::<Line>();
        tokio::spawn(async move {
            while let Some((line, written)) = lines.recv().await {
                let mut result = out.write_all(&line).await;
                if result.is_ok() {
                    result = out.flush().await;
                }
                let failed = result.is_err();
                if let Some(written) = written {
                    let _ = written.send(result);
                }
                if failed {
                    break;
                }
            }
        });
        let read: Box<dyn AsyncRead + Send + Unpin> = Box::new(read);
        Self { read: BufReader::new(read).lines(), write }
    }

    pub(super) async fn send<T: Serialize>(&mut self, value: &T) -> io::Result<()> {
        let mut line = serde_json::to_vec(value).map_err(io::Error::other)?;
        line.push(b'\n');
        let gone = || io::Error::from(io::ErrorKind::BrokenPipe);
        let (written, done) = oneshot::channel();
        self.write.send((line, Some(written))).map_err(|_| gone())?;
        done.await.map_err(|_| gone())?
    }

    /// The next value; None once the other side closed.
    pub(super) async fn receive<T: DeserializeOwned>(&mut self) -> io::Result<Option<T>> {
        match self.read.next_line().await {
            Ok(Some(line)) => serde_json::from_str(&line).map(Some).map_err(io::Error::other),
            Ok(None) => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Without waiting (from a `Drop`).
    pub(super) fn try_send<T: Serialize>(&self, value: &T) {
        let mut line = serde_json::to_vec(value).unwrap_or_default();
        line.push(b'\n');
        let _ = self.write.send((line, None));
    }
}

/// Another instance of the pipe at `path`, for one asker.
fn instance(path: &OsStr) -> io::Result<NamedPipeServer> {
    let text: Vec<u16> = MAY_ASK.encode_utf16().chain([0]).collect();
    let mut descriptor = std::ptr::null_mut();
    // SAFETY: a NUL-terminated string and a pointer to fill in; what it allocates is freed below.
    let made = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text.as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        )
    };
    if made == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut attributes = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    // SAFETY: valid attributes, alive through the call; the system copies what it needs.
    let server =
        unsafe { ServerOptions::new().create_with_security_attributes_raw(path, (&raw mut attributes).cast()) };
    // SAFETY: allocated by the conversion above, used by nothing any more.
    unsafe { LocalFree(descriptor) };
    server
}

/// Listen at `path`. Returns a sender for requests from inside the engine, and where all requests
/// arrive. Ends once their receiver is gone: an engine that handed over may run for a while yet,
/// and the one that took over listens on the same pipe.
pub(super) fn listen(
    path: &Path,
    busy: Arc<AtomicBool>,
) -> Result<(mpsc::Sender<Requested>, mpsc::Receiver<Requested>)> {
    let mut waiting =
        instance(path.as_os_str()).with_context(|| format!("listening for `ductus handover` at {}", path.display()))?;
    let path = path.as_os_str().to_owned();
    let (tx, rx) = mpsc::channel(1);
    let inside = tx.clone();
    tokio::spawn(async move {
        loop {
            let connected = tokio::select! {
                connected = waiting.connect() => connected,
                _ = tx.closed() => return,
            };
            let next = loop {
                match instance(&path) {
                    Ok(next) => break next,
                    Err(e) => {
                        tracing::warn!(error = %e, "the control pipe couldn't be opened again");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            };
            let pipe = std::mem::replace(&mut waiting, next);
            if connected.is_ok() {
                tokio::spawn(take(Lined::new(pipe), tx.clone(), busy.clone()));
            }
        }
    });
    Ok((inside, rx))
}

async fn open(path: &Path) -> io::Result<NamedPipeClient> {
    let until = Instant::now() + Duration::from_secs(5);
    let pipe = loop {
        match ClientOptions::new().open(path) {
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) && Instant::now() < until => {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            result => break result?,
        }
    };
    // Anyone may make a pipe of this name while the service doesn't run: only a service's (they're
    // all in session 0) is believed.
    if path.as_os_str() == CONTROL {
        use std::os::windows::io::AsRawHandle;
        let mut session = u32::MAX;
        // SAFETY: an open pipe's handle and a number to fill in.
        let read = unsafe { GetNamedPipeServerSessionId(pipe.as_raw_handle(), &mut session) };
        if read == 0 || session != 0 {
            return Err(io::Error::new(io::ErrorKind::NotFound, "the program that answers there isn't a service"));
        }
    }
    Ok(pipe)
}

/// The process Windows names for the pipe at `path`: the one that made its first instance, kept
/// for as long as any instance is open, even after that process ended. After a handover where the
/// new engine opened its instance before the old one closed its last, that's the old engine, for
/// as long as the new one runs (`windows_service.rs` saw it in CI, and in 2 of 15 runs on a desktop). Right while only
/// one engine ever listened (after a start); else ask the engine (`Done::pid`).
pub async fn engine_at(path: &Path) -> io::Result<u32> {
    use std::os::windows::io::AsRawHandle;
    let pipe = open(path).await?;
    let mut pid = 0;
    // SAFETY: an open pipe's handle and a number to fill in.
    match unsafe { GetNamedPipeServerProcessId(pipe.as_raw_handle(), &mut pid) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(pid),
    }
}

/// An engine answers at `path`, and this account may ask it.
pub(super) async fn reachable(path: &Path) -> bool {
    open(path).await.is_ok()
}

pub(super) async fn ask(path: &Path, request: &Request, say: impl FnMut(&str)) -> Result<Done> {
    let pipe = open(path).await.map_err(|e| match e.kind() {
        io::ErrorKind::NotFound => anyhow::anyhow!(
            "no engine answers at {} ({e}): is the service running (`Get-Service Ductus`)? A `ductus run` in a \
             terminal listens there only when DUCTUS_CONTROL names a pipe for it",
            path.display()
        ),
        io::ErrorKind::PermissionDenied => {
            anyhow::anyhow!("{}: {e}: run it from an elevated shell (as an administrator)", path.display())
        }
        _ => anyhow::anyhow!("connecting to {}: {e}", path.display()),
    })?;
    converse(Lined::new(pipe), request, say).await
}

/// Have the launcher start the engine installed now, and tell it who it takes over from.
pub(super) async fn spawn(me: &Predecessor) -> Result<Started> {
    let launcher = crate::launcher::current().context("this engine isn't the service's")?;
    let crate::launcher::Successor { pid, engine, words, ended } = launcher.start_successor().await?;
    let what = format!("{engine} (pid {pid})");
    let unready = Unready::Launched(Some(ended)); // stopped if anything below fails
    let mut link = Link::Launcher(words);
    link.send(ToNew::From(me.clone())).await.context("telling the new engine who it takes over from")?;
    Ok(Started { unready, what, link, in_process: None })
}

/// After a failure: wait a little for the new process to exit (it says why first), else stop it.
/// How it ended, in words.
pub(super) async fn end(ended: Option<tokio::sync::watch::Receiver<Option<String>>>) -> String {
    let Some(mut ended) = ended else { return "gone".into() };
    if tokio::time::timeout(Duration::from_secs(10), ended.wait_for(Option::is_some)).await.is_err()
        && let Some(launcher) = crate::launcher::current()
    {
        launcher.stop_successor();
    }
    match ended.wait_for(Option::is_some).await {
        Ok(how) => how.clone().unwrap_or_default(),
        Err(_) => "gone".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Asked over the pipe, answered over it: the steps, then how it ended; and a request while
    /// another is under way is told so.
    #[tokio::test]
    async fn a_request_over_the_pipe_is_answered() {
        let path = PathBuf::from(format!(r"\\.\pipe\ductus-test-{}", std::process::id()));
        let busy = Arc::new(AtomicBool::new(false));
        assert!(!reachable(&path).await);
        let (_inside, mut requests) = listen(&path, busy.clone()).unwrap();
        assert!(reachable(&path).await, "and asking only that disturbs nothing");
        assert_eq!(engine_at(&path).await.unwrap(), std::process::id());
        let engine = tokio::spawn(async move {
            let mut asked = requests.recv().await.unwrap();
            assert_eq!(asked.request.timeout_secs, 7);
            asked.say("starting").await;
            asked.done(true, "handed over".into()).await;
            requests
        });
        let mut said = Vec::new();
        let request = Request { timeout_secs: 7, ..Request::default() };
        let done = ask(&path, &request, |line| said.push(line.to_string())).await.unwrap();
        assert!(done.ok && done.text == "handed over", "{done:?}");
        // Who answered, which the installer waits for (the pipe can't say it after a handover).
        assert_eq!(done.pid, Some(std::process::id()));
        assert_eq!(said, ["starting"]);
        let mut requests = engine.await.unwrap();

        busy.store(true, Ordering::SeqCst);
        let done = ask(&path, &request, |_| {}).await.unwrap();
        assert!(!done.ok && done.text.contains("another handover is under way"), "{done:?}");
        busy.store(false, Ordering::SeqCst);

        // Dropped unanswered (the engine stopped): still said.
        let dropped = tokio::spawn(async move { drop(requests.recv().await) });
        let done = ask(&path, &request, |_| {}).await.unwrap();
        assert!(!done.ok && done.text.contains("stopped before the handover finished"), "{done:?}");
        dropped.await.unwrap();
    }
}
