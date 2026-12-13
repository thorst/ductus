//! What the launcher rests on: a listening socket shared by processes, each accepting on it under
//! tokio, and kept listening while none does. This test binary is its own "engine" (`an_engine`,
//! which does nothing in a plain run).
#![cfg(windows)]

use ductus_service::sockets;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const ENGINE: &str = "DUCTUS_TEST_ENGINE";

/// Accepts on the socket its first line describes, answering each connection with its process id,
/// until its next line.
#[test]
fn an_engine() {
    if std::env::var_os(ENGINE).is_none() {
        return;
    }
    let mut first = String::new();
    std::io::stdin().read_line(&mut first).unwrap();
    let listener = sockets::open(first.trim()).unwrap();
    listener.set_nonblocking(true).unwrap();
    let (stop, mut stopped) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let _ = std::io::stdin().read_line(&mut String::new());
        let _ = stop.send(());
    });
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        use tokio::io::AsyncWriteExt;
        let listener = tokio::net::TcpListener::from_std(listener).unwrap();
        eprintln!("accepting");
        loop {
            tokio::select! {
                biased;
                _ = &mut stopped => break,
                accepted = listener.accept() => {
                    let (mut sender, _) = accepted.unwrap();
                    sender.write_all(&std::process::id().to_le_bytes()).await.unwrap();
                }
            }
        }
    });
}

fn engine(listener: &TcpListener) -> Child {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["an_engine", "--exact", "--nocapture"])
        .env(ENGINE, "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let described = sockets::duplicate(listener, child.id()).unwrap();
    writeln!(child.stdin.as_mut().unwrap(), "{described}").unwrap();
    let mut said = String::new();
    BufReader::new(child.stderr.as_mut().unwrap()).read_line(&mut said).unwrap();
    assert_eq!(said.trim(), "accepting");
    child
}

fn stop(mut engine: Child) {
    writeln!(engine.stdin.as_mut().unwrap(), "stop").unwrap();
    assert!(engine.wait().unwrap().success());
}

#[test]
fn processes_accept_on_one_socket_and_it_listens_while_none_does() {
    let kept = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = kept.local_addr().unwrap().port();
    let over = Arc::new(AtomicBool::new(false));
    // Connections one after another, 4 at a time and paced: Windows has 16,384 outgoing ports and
    // keeps each for 2 minutes after it's closed.
    let senders: Vec<_> = (0..4)
        .map(|_| {
            let over = over.clone();
            std::thread::spawn(move || {
                let mut answered = BTreeMap::<u32, u32>::new();
                while !over.load(Ordering::SeqCst) {
                    let mut sender = TcpStream::connect(("127.0.0.1", port)).expect("never refused");
                    sender.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
                    let mut pid = [0; 4];
                    sender.read_exact(&mut pid).expect("every connection is answered");
                    *answered.entry(u32::from_le_bytes(pid)).or_default() += 1;
                    std::thread::sleep(Duration::from_millis(10));
                }
                answered
            })
        })
        .collect();
    let a_while = || std::thread::sleep(Duration::from_millis(700));

    let old = engine(&kept);
    a_while();
    let new = engine(&kept); // beside it: both accept
    let (old_pid, new_pid) = (old.id(), new.id());
    a_while();
    stop(old);
    a_while();
    stop(new);
    a_while(); // none: senders wait
    let again = engine(&kept);
    let again_pid = again.id();
    a_while();
    over.store(true, Ordering::SeqCst);
    let mut answered = BTreeMap::<u32, u32>::new();
    for sender in senders {
        for (pid, n) in sender.join().unwrap() {
            *answered.entry(pid).or_default() += n;
        }
    }
    for pid in [old_pid, new_pid, again_pid] {
        assert!(answered.get(&pid).is_some_and(|n| *n > 0), "{pid} answered some: {answered:?}");
    }
    stop(again);

    // Killed, not stopped: still listening; and once the last copy closed, not.
    let mut killed = engine(&kept);
    killed.kill().unwrap();
    killed.wait().unwrap();
    drop(TcpStream::connect(("127.0.0.1", port)).expect("waits in the backlog"));
    drop(kept);
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "closed with its last copy");
}

#[test]
fn what_isnt_a_socket_is_refused() {
    for text in ["", "zz", "00"] {
        assert!(sockets::open(text).is_err());
    }
    assert!(sockets::open(&"0".repeat(744)).is_err());
}

/// The program itself, which makes cargo build it for the tests that run it (ductus-cli's).
#[test]
fn it_says_its_version() {
    let out = Command::new(env!("CARGO_BIN_EXE_ductus-service")).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), format!("ductus-service {}", env!("CARGO_PKG_VERSION")));
}
