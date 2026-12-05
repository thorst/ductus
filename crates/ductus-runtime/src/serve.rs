//! Serving HTTP on our listeners (the HTTP sources' and the REST API's): an axum router over
//! hyper, as `axum::serve` does, plus what that leaves out (0.9.3, the listeners' review):
//!
//! - **A request's head must arrive within `HEADER_READ_TIMEOUT`.** hyper has the timeout, but it
//!   runs only with a timer, and `axum::serve` gives it none: a caller that opened a connection
//!   and sent a byte now and then (slowloris) held it for good, and enough of them held every
//!   connection the listener allows. An idle keep-alive connection closes after it too, as with
//!   most servers (clients open a new one).
//! - **The caller's address** is on every request (`ConnectInfo`), as axum's
//!   `into_make_service_with_connect_info` puts it: the audit log names it.
//! - **On `shutdown`** the port closes, each connection finishes the request in hand (told to
//!   close after it), and `serve` returns once all have, as axum's graceful shutdown.

use axum::Router;
use axum::extract::ConnectInfo;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use std::future::Future;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;
use tower::ServiceExt;

/// How long a caller has to send a request's head (method, path, headers), counted from when
/// the connection is ready for one: hyper's own default for the setting.
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Serve `app` on `listener` until `shutdown`, then return once the open connections have
/// finished what's in flight.
pub async fn serve(listener: crate::tls::Listener, app: Router, shutdown: impl Future<Output = ()>) {
    serve_timed(listener, app, shutdown, HEADER_READ_TIMEOUT).await
}

/// `serve` with another timeout for a request's head (tests).
async fn serve_timed(
    mut listener: crate::tls::Listener,
    app: Router,
    shutdown: impl Future<Output = ()>,
    header_read_timeout: Duration,
) {
    let closing = CancellationToken::new();
    let connections = TaskTracker::new();
    tokio::pin!(shutdown);
    loop {
        let (io, peer) = tokio::select! {
            conn = axum::serve::Listener::accept(&mut listener) => conn,
            () = &mut shutdown => break,
        };
        let (app, closing) = (app.clone(), closing.clone());
        connections.spawn(async move {
            let service = tower::service_fn(move |mut request: axum::http::Request<hyper::body::Incoming>| {
                request.extensions_mut().insert(ConnectInfo(peer));
                app.clone().oneshot(request.map(axum::body::Body::new))
            });
            let mut builder = Builder::new(TokioExecutor::new());
            builder.http1().timer(TokioTimer::new()).header_read_timeout(header_read_timeout);
            builder.http2().timer(TokioTimer::new());
            let service = hyper_util::service::TowerToHyperService::new(service);
            let conn = builder.serve_connection_with_upgrades(TokioIo::new(io), service);
            tokio::pin!(conn);
            tokio::select! {
                _ = conn.as_mut() => return,
                () = closing.cancelled() => conn.as_mut().graceful_shutdown(),
            }
            let _ = conn.await;
        });
    }
    drop(listener);
    closing.cancel();
    connections.close();
    connections.wait().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    const TIMEOUT: Duration = Duration::from_millis(300);

    async fn server() -> (std::net::SocketAddr, CancellationToken, tokio::task::JoinHandle<()>) {
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = tcp.local_addr().unwrap();
        let listener = crate::tls::Listener::new(tcp, None, "test", None).unwrap();
        let app = Router::new().route(
            "/",
            axum::routing::get(
                |ConnectInfo(peer): ConnectInfo<std::net::SocketAddr>| async move { peer.ip().to_string() },
            ),
        );
        let stop = CancellationToken::new();
        let task = tokio::spawn(serve_timed(listener, app, stop.clone().cancelled_owned(), TIMEOUT));
        (addr, stop, task)
    }

    /// A request is answered, with the caller's address there for the handler.
    #[tokio::test]
    async fn requests_are_answered_with_the_callers_address() {
        let (addr, stop, task) = server().await;
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        tcp.write_all(b"GET / HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n").await.unwrap();
        let mut answer = String::new();
        tcp.read_to_string(&mut answer).await.unwrap();
        assert!(answer.starts_with("HTTP/1.1 200") && answer.ends_with("127.0.0.1"), "{answer}");
        stop.cancel();
        task.await.unwrap();
    }

    /// Slowloris: a head that never finishes is cut off at the timeout, not held for good.
    #[tokio::test]
    async fn a_head_that_never_finishes_is_cut_off() {
        let (addr, stop, task) = server().await;
        let mut tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        tcp.write_all(b"GET / HTTP/1.1\r\nhost: x\r\n").await.unwrap();
        let mut rest = Vec::new();
        let read = tokio::time::timeout(TIMEOUT * 10, tcp.read_to_end(&mut rest)).await;
        assert!(read.is_ok(), "still open after ten times the timeout");
        stop.cancel();
        task.await.unwrap();
    }
}
