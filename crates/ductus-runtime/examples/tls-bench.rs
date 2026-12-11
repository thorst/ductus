//! Measures what a sender meets at a TLS listener, for `scripts/bench-tls.sh`:
//!
//! ```text
//! tls-bench connect 127.0.0.1:6762 500 [--ca FILE] [--cert FILE --key FILE] [--resume]
//!     500 connections one after another, each to the end of its handshake (TCP only without
//!     --ca); full handshakes unless --resume: p50/p95/mean in ms. Post-quantum key exchange
//!     (X25519MLKEM768) unless --classic (X25519 only, as a peer without it)
//! tls-bench hold 127.0.0.1:6762 1000 [--ca FILE] [--cert FILE --key FILE]
//!     open 1,000 connections and keep them idle until SIGTERM
//! tls-bench http https://localhost:6766/ping 2000 [--ca FILE] [--new]
//!     2,000 GETs one after another, on one kept-alive connection or (--new) a new connection and
//!     full handshake each: p50/p95/mean in ms
//! tls-bench pg-connect 'postgres://u:p@127.0.0.1:5432/d?sslmode=verify-full&sslrootcert=ca.pem' 200
//!     200 Postgres connections one after another, as the store's pool opens them (TLS and
//!     login): p50/p95/mean in ms (for `scripts/bench-pgtls.sh`)
//! tls-bench mssql-connect sa:password@localhost:1433 100 [--ca FILE] [--strict]
//!     100 SQL Server connections one after another, as `db()`'s pool opens them (PRELOGIN, TLS,
//!     login, a first query): verified with --ca, else `trust_server_certificate`; --strict for
//!     TDS 8 (for `scripts/bench-mssqltls.sh`)
//! tls-bench mssql-check sa:password@localhost:1433 50 --ca FILE [--strict]
//!     50 of doctor's certificate checks of that SQL Server, one after another (connect, PRELOGIN,
//!     the handshake inside it, and the wait every TLS check makes for a late refusal)
//! ```
//!
//! An example, not part of the `ductus` binary: `cargo build --release -p ductus-runtime --example tls-bench`.

use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::net::TcpStream;

struct Args {
    mode: String,
    target: String,
    count: usize,
    ca: Option<String>,
    pair: Option<(String, String)>,
    resume: bool,
    new: bool,
    /// Offer only X25519, as a peer without post-quantum key exchange does.
    classic: bool,
    /// SQL Server's TDS 8 (`encrypt: strict`).
    strict: bool,
}

fn args() -> Args {
    let mut it = std::env::args().skip(1);
    let usage = "usage: tls-bench connect|hold|http|pg-connect|mssql-connect|mssql-check TARGET COUNT [--ca FILE] [--cert FILE --key FILE] [--resume] [--new] [--classic] [--strict]";
    let (mode, target, count) = (it.next().expect(usage), it.next().expect(usage), it.next().expect(usage));
    let count = count.parse().expect(usage);
    let mut a =
        Args { mode, target, count, ca: None, pair: None, resume: false, new: false, classic: false, strict: false };
    let (mut cert, mut key) = (None, None);
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--ca" => a.ca = it.next(),
            "--cert" => cert = it.next(),
            "--key" => key = it.next(),
            "--resume" => a.resume = true,
            "--new" => a.new = true,
            "--classic" => a.classic = true,
            "--strict" => a.strict = true,
            _ => panic!("{usage}"),
        }
    }
    a.pair = cert.zip(key);
    a
}

/// Client settings trusting `ca`, presenting the pair; resumption only when asked (a sender that
/// opens a connection now and then rarely resumes).
fn client(a: &Args) -> rustls::ClientConfig {
    let mut roots = rustls::RootCertStore::empty();
    let ca = std::fs::read(a.ca.as_ref().expect("--ca")).expect("reading --ca");
    for cert in CertificateDer::pem_slice_iter(&ca) {
        roots.add(cert.expect("a certificate")).expect("a CA");
    }
    let mut provider = rustls::crypto::aws_lc_rs::default_provider();
    if a.classic {
        provider.kx_groups = vec![rustls::crypto::aws_lc_rs::kx_group::X25519];
    }
    let builder = rustls::ClientConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots);
    let mut config = match &a.pair {
        None => builder.with_no_client_auth(),
        Some((cert, key)) => {
            let chain = CertificateDer::pem_file_iter(cert).unwrap().collect::<Result<Vec<_>, _>>().unwrap();
            builder.with_client_auth_cert(chain, PrivateKeyDer::from_pem_file(key).unwrap()).unwrap()
        }
    };
    if !a.resume {
        config.resumption = rustls::client::Resumption::disabled();
    }
    config
}

fn report(what: &str, mut ms: Vec<f64>) {
    ms.sort_by(f64::total_cmp);
    let at = |q: f64| ms[((ms.len() as f64 * q) as usize).min(ms.len() - 1)];
    let mean = ms.iter().sum::<f64>() / ms.len() as f64;
    println!("{what}: n={} p50={:.3} p95={:.3} mean={:.3} ms", ms.len(), at(0.5), at(0.95), mean);
}

#[tokio::main]
async fn main() {
    let a = args();
    let host = a.target.rsplit_once(':').map(|(h, _)| h.to_string()).unwrap_or_default();
    match a.mode.as_str() {
        "connect" => {
            let tls = a.ca.is_some().then(|| tokio_rustls::TlsConnector::from(Arc::new(client(&a))));
            let mut ms = Vec::with_capacity(a.count);
            for _ in 0..a.count {
                let started = Instant::now();
                let tcp = TcpStream::connect(&a.target).await.expect("connecting");
                tcp.set_nodelay(true).unwrap();
                if let Some(tls) = &tls {
                    let name = ServerName::try_from(host.clone()).unwrap();
                    let stream = tls.connect(name, tcp).await.expect("handshake");
                    ms.push(started.elapsed().as_secs_f64() * 1000.0);
                    drop(stream);
                } else {
                    ms.push(started.elapsed().as_secs_f64() * 1000.0);
                }
            }
            report(if a.ca.is_some() { "handshake" } else { "tcp connect" }, ms);
        }
        "hold" => {
            let tls = a.ca.is_some().then(|| tokio_rustls::TlsConnector::from(Arc::new(client(&a))));
            let mut held: Vec<Box<dyn Send>> = Vec::with_capacity(a.count);
            for _ in 0..a.count {
                let tcp = TcpStream::connect(&a.target).await.expect("connecting");
                match &tls {
                    Some(tls) => {
                        let name = ServerName::try_from(host.clone()).unwrap();
                        held.push(Box::new(tls.connect(name, tcp).await.expect("handshake")));
                    }
                    None => held.push(Box::new(tcp)),
                }
            }
            println!("holding {} connections", held.len());
            wait_for_term().await;
        }
        "http" => {
            let mut builder = reqwest::Client::builder().timeout(Duration::from_secs(10));
            if a.new {
                builder = builder.pool_max_idle_per_host(0);
            }
            if a.target.starts_with("https:") {
                let mut config = client(&a);
                config.alpn_protocols = vec![b"http/1.1".to_vec()];
                builder = builder.tls_backend_preconfigured(config);
            }
            let http = builder.build().unwrap();
            let mut ms = Vec::with_capacity(a.count);
            for _ in 0..a.count {
                let started = Instant::now();
                let answer = http.get(&a.target).send().await.expect("a request");
                assert!(answer.status().is_success(), "{}", answer.status());
                answer.bytes().await.unwrap();
                ms.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            report(if a.new { "new connection each" } else { "kept alive" }, ms);
        }
        "pg-connect" => {
            use sqlx::Connection;
            // As the store's pool opens a connection: the URL's TLS (sqlx: the system's
            // certificates, read at each one, plus sslrootcert), then the login.
            let options: sqlx::postgres::PgConnectOptions = a.target.parse().expect("a Postgres URL");
            let mut ms = Vec::with_capacity(a.count);
            for _ in 0..a.count {
                let started = Instant::now();
                let connection = sqlx::PgConnection::connect_with(&options).await.expect("connecting");
                ms.push(started.elapsed().as_secs_f64() * 1000.0);
                connection.close().await.ok();
            }
            report("connect and log in", ms);
        }
        "mssql-connect" => {
            let c = sql_server(&a);
            let ca = a.ca.as_ref().map(|f| std::fs::read(f).expect("reading --ca"));
            let mut ms = Vec::with_capacity(a.count);
            for _ in 0..a.count {
                // A new pool each time: its first query opens the connection.
                let pool = ductus_runtime::mssql::Pool::new(&c, ca.as_deref());
                let started = Instant::now();
                pool.query("SELECT 1 AS ok", Vec::new()).await.expect("a query");
                ms.push(started.elapsed().as_secs_f64() * 1000.0);
            }
            report("connect, log in and SELECT 1", ms);
        }
        "mssql-check" => {
            use ductus_runtime::doctor;
            let ca = std::fs::read_to_string(a.ca.as_ref().expect("--ca")).expect("reading --ca");
            let entry = ductus_core::resources::CertificateEntry { ca_pem: Some(ca), ..Default::default() };
            let certificates = Arc::new(
                ductus_runtime::tls::Certificates::load(&std::collections::BTreeMap::from([("ca".into(), entry)]))
                    .expect("the CA"),
            );
            let c = ductus_core::resources::SqlServerConnection { ca: Some("ca".into()), ..sql_server(&a) };
            let target = doctor::Target::Database("bench".into(), ductus_core::resources::Database::Sqlserver(c));
            let probe = doctor::Probe { what: "bench".into(), target, used_by: Vec::new(), resource: None };
            let mut ms = Vec::with_capacity(a.count);
            for _ in 0..a.count {
                let started = Instant::now();
                let checks = doctor::check_with(
                    vec![probe.clone()],
                    Duration::from_secs(5),
                    doctor::Mode::Certificates,
                    &certificates,
                )
                .await;
                ms.push(started.elapsed().as_secs_f64() * 1000.0);
                assert_eq!(checks[0].outcome, doctor::Outcome::Ok, "{checks:#?}");
            }
            report("doctor's certificate check", ms);
        }
        other => panic!("no mode {other}"),
    }
}

/// `user:password@host:port` as a resources.yaml `sqlserver` entry: `trust_server_certificate`
/// without --ca.
fn sql_server(a: &Args) -> ductus_core::resources::SqlServerConnection {
    let (credentials, address) = a.target.rsplit_once('@').expect("user:password@host:port");
    let (user, password) = credentials.split_once(':').expect("user:password");
    let (host, port) = address.rsplit_once(':').expect("host:port");
    serde_json::from_value(serde_json::json!({
        "host": host, "port": port.parse::<u16>().expect("a port"), "database": "master", "user": user,
        "password": password, "max_connections": 1, "trust_server_certificate": a.ca.is_none(),
        "encrypt": if a.strict { "strict" } else { "mandatory" },
    }))
    .expect("a sqlserver entry")
}

async fn wait_for_term() {
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).unwrap();
        term.recv().await;
    }
    #[cfg(not(unix))]
    tokio::signal::ctrl_c().await.unwrap();
}
