//! Delivery to a destination.

use crate::fault::Fault;
use ductus_core::InterfaceConfig;
use ductus_core::config::{AckMode, Destination, DestinationConfig, OnReject};
use ductus_core::format::Format;
use ductus_core::resources::{Api, SftpServer};
use ductus_hl7::Message;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

pub enum SendError {
    /// Worth retrying: connection refused, timeout, AE, HTTP 5xx/408/429.
    Transient(Fault),
    /// Retrying won't help: AR (unless configured to retry), other HTTP 4xx. Quarantined.
    Permanent(Fault),
}

pub enum Sender {
    Mllp {
        client: ductus_mllp::Client,
        ack: AckMode,
        on_reject: OnReject,
    },
    /// `flush`: on the disk before it counts as delivered (the destination's `flush`, default on).
    File {
        dir: PathBuf,
        extension: String,
        seal: Option<crate::pgp::Seal>,
        flush: bool,
    },
    Http {
        client: reqwest::Client,
        method: reqwest::Method,
        url: String,
        headers: reqwest::header::HeaderMap,
        /// The API's `oauth2:` token, put in `Authorization` at each send (`oauth::source`).
        token: Option<Arc<crate::oauth::TokenSource>>,
    },
    Sftp {
        connection: Box<crate::sftp::Connection>,
        dir: String,
        extension: String,
        seal: Option<crate::pgp::Seal>,
        flush: bool,
    },
}

/// A file's extension: the format's, then `.pgp`/`.asc` when it's sealed (`1234.hl7.pgp`).
fn file_extension(format: &Format, seal: &Option<crate::pgp::Seal>) -> String {
    match seal {
        Some(s) => format!("{}.{}", extension(format), s.extension()),
        None => extension(format).to_string(),
    }
}

/// `payload` as the file to write: sealed when the destination has `pgp:`. A key that can't be
/// used now (expired, say) is worth retrying: the message waits for a working key.
fn sealed<'a>(seal: &Option<crate::pgp::Seal>, payload: &'a [u8]) -> Result<std::borrow::Cow<'a, [u8]>, SendError> {
    match seal {
        None => Ok(std::borrow::Cow::Borrowed(payload)),
        Some(s) => s
            .apply(payload)
            .map(std::borrow::Cow::Owned)
            .map_err(|e| SendError::Transient(Fault::plain(format!("OpenPGP: {e:#}")))),
    }
}

/// Content-Type for a format's serialized output.
pub fn content_type(format: &Format) -> &'static str {
    match format {
        Format::Json => "application/json",
        Format::Xml(_) => "application/xml",
        Format::Csv(_) => "text/csv",
        Format::Hl7 => "x-application/hl7-v2+er7",
        Format::Text | Format::Fixed(_) => "text/plain; charset=utf-8",
    }
}

/// File extension for a format's serialized output.
fn extension(format: &Format) -> &'static str {
    match format {
        Format::Hl7 => "hl7",
        Format::Json => "json",
        Format::Xml(_) => "xml",
        Format::Csv(_) => "csv",
        Format::Text | Format::Fixed(_) => "txt",
    }
}

impl Sender {
    /// A sender for one of `config`'s destinations. `server`: an SFTP destination's server;
    /// `api`: an HTTP destination's API; both from resources.yaml. `tls`: the client settings for
    /// an MLLP destination over TLS, or an HTTPS one naming a CA or client certificate (from
    /// `Certificates::client`). `seal`: a file or SFTP destination's `pgp:`, its keys loaded.
    /// `None` for a route to another interface: nothing is sent, the worker stores the messages
    /// there (`Intake::accept_routed`); and for a Ductus link, whose workers share one connection
    /// (`crate::link::Link`).
    pub fn new(
        config: &InterfaceConfig,
        destination: &DestinationConfig,
        server: Option<SftpServer>,
        api: Option<Api>,
        tls: Option<Arc<rustls::ClientConfig>>,
        seal: Option<crate::pgp::Seal>,
    ) -> Option<Self> {
        let output = config.output_for(destination);
        Some(match &destination.connector {
            // A route stores; a link has its own connection, shared by the destination's workers
            // (`Outlet::link`).
            Destination::Interface(_) | Destination::Ductus(_) => return None,
            Destination::Sftp { server: name, dir, flush, .. } => Sender::Sftp {
                connection: Box::new(crate::sftp::Connection::new(name, server.expect("checked at startup"))),
                dir: dir.clone(),
                extension: file_extension(output, &seal),
                seal,
                flush: *flush,
            },
            Destination::Mllp { host, port, timeout, ack, on_reject, tls: _ } => {
                let timeout = *timeout;
                let client = match tls {
                    Some(tls) => crate::tls::mllp_client(host, *port, timeout, tls),
                    None => ductus_mllp::Client::new(format!("{host}:{port}"), timeout),
                };
                Sender::Mllp { client, ack: *ack, on_reject: *on_reject }
            }
            Destination::File { dir, flush, .. } => Sender::File {
                dir: config.dir.join(dir),
                extension: file_extension(output, &seal),
                seal,
                flush: *flush,
            },
            Destination::Http { url, api: api_name, path, method, headers, timeout, .. } => {
                let mut map = reqwest::header::HeaderMap::new();
                map.insert(
                    reqwest::header::CONTENT_TYPE,
                    reqwest::header::HeaderValue::from_static(content_type(output)),
                );
                // The API's headers first, so the destination's own win.
                let api_headers = api.iter().flat_map(|a| a.headers.iter());
                let url = match (&api, url) {
                    (Some(a), _) => a.url_for(path.as_deref().unwrap_or("")),
                    (None, Some(u)) => u.clone(),
                    (None, None) => unreachable!("validated: an HTTP destination has `url` or `api`"),
                };
                let timeout = timeout.or(api.as_ref().and_then(|a| a.timeout)).unwrap_or(Duration::from_secs(10));
                for (k, v) in api_headers.chain(headers) {
                    match (k.parse::<reqwest::header::HeaderName>(), v.parse::<reqwest::header::HeaderValue>()) {
                        (Ok(k), Ok(v)) => {
                            map.insert(k, v);
                        }
                        _ => tracing::error!(interface = %config.name, header = %k, "invalid HTTP header ignored"),
                    }
                }
                let client = crate::tls::http_client(tls.as_ref(), reqwest::Client::builder().timeout(timeout))
                    .expect("building HTTP client");
                // A key that doesn't load stopped the start already (`SharedServices`).
                let token = match (api_name, &api) {
                    (Some(name), Some(a)) if !map.contains_key(reqwest::header::AUTHORIZATION) => crate::oauth::source(
                        name, a, &client,
                    )
                    .unwrap_or_else(|e| {
                        tracing::error!(interface = %config.name, error = %format!("{e:#}"), "OAuth2 settings ignored");
                        None
                    }),
                    _ => None,
                };
                Sender::Http {
                    client,
                    method: method.to_ascii_uppercase().parse().unwrap_or(reqwest::Method::POST),
                    url,
                    headers: map,
                    token,
                }
            }
        })
    }

    pub async fn send(&mut self, id: i64, payload: &[u8]) -> Result<(), SendError> {
        match self {
            Sender::Mllp { client, ack: AckMode::None, .. } => client.send_no_ack(payload).await.map_err(mllp_error),
            Sender::Mllp { client, ack: AckMode::Wait, on_reject } => {
                let ack = client.send(payload).await.map_err(mllp_error)?;
                let ack = String::from_utf8_lossy(&ack);
                let ack = Message::parse(&ack).map_err(|e| {
                    SendError::Transient(Fault::quoting("unreadable ACK", format!("unreadable ACK: {e}")))
                })?;
                match ack.value("MSA-1") {
                    "AA" | "CA" => Ok(()),
                    "AR" | "CR" => {
                        let error = Fault::quoting("rejected (AR)", format!("rejected (AR): {}", ack.value("MSA-3")));
                        Err(match on_reject {
                            OnReject::Quarantine => SendError::Permanent(error),
                            OnReject::Retry => SendError::Transient(error),
                        })
                    }
                    code => {
                        // Only a code HL7 has is repeated: the field can hold anything.
                        let known = match code {
                            "AE" | "CE" => format!("the receiver answered {code}"),
                            _ => "the receiver's ACK has an unknown code (MSA-1)".to_string(),
                        };
                        let full = format!("{code}: {}", ack.value("MSA-3"));
                        Err(SendError::Transient(Fault::quoting(known, full)))
                    }
                }
            }
            Sender::File { dir, extension, seal, flush } => {
                let payload = sealed(seal, payload)?.into_owned();
                let (dir, name, flush) = (dir.clone(), format!("{id}.{extension}"), *flush);
                tokio::task::spawn_blocking(move || write_file(&dir, id, &name, &payload, flush))
                    .await
                    .map_err(|e| SendError::Transient(Fault::plain(e.to_string())))?
                    .map_err(|e| SendError::Transient(Fault::plain(e.to_string())))
            }
            Sender::Sftp { connection, dir, extension, seal, flush } => {
                let payload = sealed(seal, payload)?;
                connection.put(dir, &format!("{id}.{extension}"), &payload, *flush).await.map_err(|e| {
                    connection.reset();
                    SendError::Transient(Fault::plain(format!("{e:#}")))
                })
            }
            Sender::Http { client, method, url, headers, token } => {
                let send = |bearer: Option<&str>| {
                    let mut request = client.request(method.clone(), url.as_str()).headers(headers.clone());
                    if let Some(t) = bearer {
                        request = request.bearer_auth(t);
                    }
                    request.body(payload.to_vec()).send()
                };
                let transient = |e: String| SendError::Transient(Fault::plain(e));
                let fetched = |e: anyhow::Error| {
                    transient(format!("{e:#}").trim_start_matches(ductus_script::TRANSIENT).trim().to_string())
                };
                let response = match token {
                    None => send(None).await.map_err(|e| transient(e.to_string()))?,
                    Some(t) => {
                        let first = t.bearer().await.map_err(fetched)?;
                        let answer = send(Some(&first)).await.map_err(|e| transient(e.to_string()))?;
                        if answer.status() == reqwest::StatusCode::UNAUTHORIZED {
                            // Expired early, or forgotten: once more with a new token.
                            t.refused(&first).await;
                            let second = t.bearer().await.map_err(fetched)?;
                            send(Some(&second)).await.map_err(|e| transient(e.to_string()))?
                        } else {
                            answer
                        }
                    }
                };
                let status = response.status();
                if status.is_success() {
                    return Ok(());
                }
                let body: String = response.text().await.unwrap_or_default().chars().take(500).collect();
                let error = Fault::quoting(format!("HTTP {status}"), format!("HTTP {status}: {body}"));
                // With `oauth2:`, a 401 even to a new token is the setup (scope, the client's rights),
                // not this message: it waits, as a failed token request does.
                let refused_token = token.is_some() && status == reqwest::StatusCode::UNAUTHORIZED;
                if status.is_server_error() || status.as_u16() == 408 || status.as_u16() == 429 || refused_token {
                    Err(SendError::Transient(error))
                } else {
                    Err(SendError::Permanent(error))
                }
            }
        }
    }
}

/// A failed MLLP send: worth retrying, said plainly when TLS refused it.
fn mllp_error(e: std::io::Error) -> SendError {
    SendError::Transient(Fault::plain(crate::tls::outbound_failure(&e).unwrap_or_else(|| e.to_string())))
}

/// A file destination's write: under a dot-name, then renamed, so a reader never sees half a file.
/// With `flush` (the destination's, on by default) it's on the disk before it counts as
/// delivered: the file's data is flushed (`sync_all`) before the rename and, on Unix, the folder
/// after it (the new name is in the folder's own data). Without both, a power cut seconds after the
/// delivery was recorded could leave no file, or an empty one under the right name, which the
/// soak's hard reset of its server did (1.0.0-rc.3: three files empty after the reboot, their
/// messages marked delivered). The flushes cost 3.7-7.2 ms a file where 0.05-0.1 without them
/// (WSL; a SATA SSD under load): `flush: false` skips them for a folder that can lose files. All
/// through the blocking pool in one call.
///
/// The folder is made when the write finds it missing (the first message, or someone deleted it),
/// not checked before every message.
fn write_file(dir: &std::path::Path, id: i64, name: &str, payload: &[u8], flush: bool) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = dir.join(format!(".{id}.tmp"));
    let create = || std::fs::File::create(&tmp);
    let mut file = match create() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            std::fs::create_dir_all(dir)?;
            create()?
        }
        other => other?,
    };
    file.write_all(payload)?;
    if flush {
        file.sync_all()?;
    }
    drop(file);
    std::fs::rename(&tmp, dir.join(name))?;
    #[cfg(unix)]
    if flush {
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers /charges with the headers it got; /slow takes 2 s.
    async fn server() -> String {
        use axum::routing::post;
        let app = axum::Router::new()
            .route(
                "/v2/charges",
                post(|h: axum::http::HeaderMap| async move {
                    let get = |n: &str| h.get(n).and_then(|v| v.to_str().ok()).unwrap_or("-").to_string();
                    if get("x-key") == "k1" && get("x-mine") == "dest" && get("x-both") == "dest" {
                        axum::http::StatusCode::OK
                    } else {
                        axum::http::StatusCode::BAD_REQUEST
                    }
                }),
            )
            .route("/v2/slow", post(|| async { tokio::time::sleep(Duration::from_secs(2)).await }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn http_destinations_send_through_an_api() {
        let base = server().await;
        let resources: ductus_core::Resources = serde_yaml_ng::from_str(&format!(
            "apis:\n  billing: {{ url: '{base}/v2', headers: {{ X-Key: k1, X-Both: api }}, timeout: 300ms }}\n"
        ))
        .unwrap();
        let config = |path: &str| -> InterfaceConfig {
            serde_yaml_ng::from_str(&format!(
                "name: x\nsource: {{ mllp: {{ port: 1 }} }}\ndestinations: {{ receiver: {{ http: {{ api: billing, path: {path}, headers: {{ X-Mine: dest, X-Both: dest }} }} }} }}\n"
            ))
            .unwrap()
        };
        let api = resources.apis.get("billing").cloned();
        let send = |config: InterfaceConfig| {
            let d = config.destinations.values().next().cloned().unwrap();
            let mut sender = Sender::new(&config, &d, None, api.clone(), None, None).unwrap();
            async move { sender.send(1, b"MSH|").await }
        };
        // The API's URL and headers, the destination's headers winning where both set one.
        assert!(send(config("/charges")).await.is_ok(), "the server checks the headers");
        // The API's timeout applies when the destination has none.
        let start = std::time::Instant::now();
        assert!(matches!(send(config("/slow")).await, Err(SendError::Transient(_))), "a timeout retries");
        assert!(start.elapsed() < Duration::from_secs(1), "gave up after {:?}, not 300ms", start.elapsed());
    }

    #[tokio::test]
    async fn a_file_destination_makes_its_folder_when_a_write_finds_it_missing() {
        let root = tempfile::tempdir().unwrap();
        let mut config: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { mllp: { port: 1 } }\ndestinations: { archive: { file: { dir: out/x } } }\n",
        )
        .unwrap();
        config.dir = root.path().to_path_buf();
        let d = config.destinations.values().next().cloned().unwrap();
        let mut sender = Sender::new(&config, &d, None, None, None, None).unwrap();
        let out = root.path().join("out/x");
        // The first message makes it (two levels), the next writes into it.
        assert!(sender.send(1, b"MSH|1").await.is_ok());
        assert!(sender.send(2, b"MSH|2").await.is_ok());
        // Someone deletes it while the engine runs: the next message makes it again.
        std::fs::remove_dir_all(&out).unwrap();
        assert!(sender.send(3, b"MSH|3").await.is_ok());
        assert_eq!(std::fs::read(out.join("3.hl7")).unwrap(), b"MSH|3");
        assert!(!out.join(".3.tmp").exists() && !out.join("1.hl7").exists());
    }

    /// The flushes themselves can't be seen from here (a hard reset of the machine can: the soak
    /// does one); what can: the file whole under its name, a resend of the same message replacing
    /// it, no dot-file left, and a failed rename an error, never a delivery.
    #[test]
    fn a_file_is_written_whole_and_a_resend_replaces_it() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("a/b");
        write_file(&dir, 7, "7.hl7", b"first", true).unwrap();
        assert_eq!(std::fs::read(dir.join("7.hl7")).unwrap(), b"first");
        write_file(&dir, 7, "7.hl7", b"again", false).unwrap();
        assert_eq!(std::fs::read(dir.join("7.hl7")).unwrap(), b"again");
        assert!(!dir.join(".7.tmp").exists());
        std::fs::create_dir(dir.join("8.hl7")).unwrap();
        assert!(write_file(&dir, 8, "8.hl7", b"x", true).is_err(), "a folder in the way is an error");
    }

    use crate::tls::testing::{ca, connecting, receiver_and_client, receiving};
    use crate::tls::{Certificates, testing::Ca};
    use ductus_core::tls::{ConnectTls, ListenTls};

    /// What a send came to, in words (`SendError` has none of its own).
    fn outcome(r: Result<(), SendError>) -> Result<(), String> {
        r.map_err(|e| match e {
            SendError::Transient(e) => format!("transient: {}", e.full()),
            SendError::Permanent(e) => format!("permanent: {}", e.full()),
        })
    }

    /// An MLLP receiver over TLS (asking senders what `tls` asks) that answers AA; its port.
    async fn tls_receiver(certificates: &Certificates, tls: &ListenTls) -> u16 {
        let acceptor = tokio_rustls::TlsAcceptor::from(certificates.server(tls, &[]).unwrap());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let open = move |tcp, peer| {
            let acceptor = acceptor.clone();
            async move { crate::tls::handshake(&acceptor, "test", tcp, peer).await.map(|s| (s, ductus_mllp::DEFAULT_MAX)) }
        };
        let ack =
            |_m: bytes::Bytes| async { Some(bytes::Bytes::from_static(b"MSH|^~\\&|R||||||ACK|1|P|2.5\rMSA|AA|1\r")) };
        tokio::spawn(ductus_mllp::serve_with(listener, "test", open, ack, ductus_mllp::CancellationToken::new()));
        port
    }

    /// Send one message to an MLLP destination on `port` with `tls`, waiting for the ACK or not.
    async fn send_mllp(
        certificates: &Certificates,
        port: u16,
        tls: Option<ConnectTls>,
        ack: &str,
    ) -> Result<(), String> {
        let config: InterfaceConfig = serde_yaml_ng::from_str(&format!(
            "name: x\nsource: {{ mllp: {{ port: 1 }} }}\ndestinations: {{ receiver: {{ mllp: {{ host: localhost, port: {port}, timeout: 2s, ack: {ack} }} }} }}\n"
        ))
        .unwrap();
        let d = config.destinations.values().next().cloned().unwrap();
        let tls = tls.map(|t| certificates.client(&t).unwrap());
        let mut sender = Sender::new(&config, &d, None, None, tls, None).unwrap();
        outcome(sender.send(1, b"MSH|^~\\&|A||||||ADT^A01|1|P|2.5\r").await)
    }

    #[tokio::test]
    async fn mllp_over_tls_with_a_private_ca_and_a_client_certificate() {
        let (server_ca, client_ca): (Ca, Ca) = (ca("receiver's CA"), ca("clients' CA"));
        let certificates = receiver_and_client(&server_ca, &client_ca);
        let port = tls_receiver(&certificates, &receiving(true)).await;
        let ours = connecting(Some("server-ca"), Some("client"));
        assert_eq!(send_mllp(&certificates, port, Some(ours.clone()), "wait").await, Ok(()));
        assert_eq!(send_mllp(&certificates, port, Some(ours.clone()), "none").await, Ok(()), "without an ACK too");

        // Refusals are temporary (the message waits) and say why.
        let refused = |tls: ConnectTls| {
            let certificates = &certificates;
            async move { send_mllp(certificates, port, Some(tls), "wait").await.unwrap_err() }
        };
        let err = refused(connecting(None, Some("client"))).await;
        assert!(err.starts_with("transient: TLS: the receiver's certificate isn't from a CA we trust"), "{err}");
        let err = refused(connecting(Some("client-ca"), Some("client"))).await;
        assert!(err.contains("isn't from a CA we trust"), "the wrong CA: {err}");
        let err = refused(connecting(Some("server-ca"), None)).await;
        assert!(err.starts_with("transient: TLS: the receiver wants a client certificate"), "none presented: {err}");
        let err = refused(connecting(Some("server-ca"), Some("stranger"))).await;
        assert!(err.starts_with("transient: TLS: the receiver refused our client certificate"), "{err}");

        // A receiver that asks for no client certificate takes one anyway.
        let port = tls_receiver(&certificates, &receiving(false)).await;
        assert_eq!(send_mllp(&certificates, port, Some(ours), "wait").await, Ok(()));
        assert_eq!(send_mllp(&certificates, port, Some(connecting(Some("server-ca"), None)), "wait").await, Ok(()));
    }

    /// A lab receiver whose certificate was made as a CA's (`openssl req -x509` does by default):
    /// accepted when that exact certificate is named in `ca:`, on every OS (docs/nuances/tls-listening.md "A CA's
    /// certificate as a server's"); one a trusted CA issued is refused, in words that say so.
    #[tokio::test]
    async fn a_receiver_presenting_a_ca_certificate_is_accepted_only_when_trusted_itself() {
        let as_ca = |params: &mut rcgen::CertificateParams| {
            params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        };
        let key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        as_ca(&mut params);
        let lab = params.self_signed(&key).unwrap();
        let issuer = ca("receiver's CA");
        let issued_key = rcgen::KeyPair::generate().unwrap();
        let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        as_ca(&mut params);
        let issued = params.signed_by(&issued_key, &issuer.issuer).unwrap();
        let ca_entry =
            |pem: String| ductus_core::resources::CertificateEntry { ca_pem: Some(pem), ..Default::default() };
        let entries = std::collections::BTreeMap::from([
            ("lab".to_string(), crate::tls::testing::entry(&lab.pem(), &key.serialize_pem())),
            ("lab-itself".to_string(), ca_entry(lab.pem())),
            ("issued".to_string(), crate::tls::testing::entry(&issued.pem(), &issued_key.serialize_pem())),
            ("issuer".to_string(), ca_entry(issuer.cert.pem())),
        ]);
        let certificates = Certificates::load(&entries).unwrap();
        let receiver = |name: &str| ListenTls { certificate: name.into(), clients: None };

        let port = tls_receiver(&certificates, &receiver("lab")).await;
        let sent = send_mllp(&certificates, port, Some(connecting(Some("lab-itself"), None)), "wait").await;
        assert_eq!(sent, Ok(()), "the named certificate itself is trusted");

        let port = tls_receiver(&certificates, &receiver("issued")).await;
        let err = send_mllp(&certificates, port, Some(connecting(Some("issuer"), None)), "wait").await.unwrap_err();
        assert!(
            err.starts_with("transient: TLS: the receiver presents a CA's certificate (CA:TRUE) as its own"),
            "{err}"
        );
    }

    #[tokio::test]
    async fn https_destinations_present_a_client_certificate() {
        let (server_ca, client_ca) = (ca("receiver's CA"), ca("clients' CA"));
        let certificates = receiver_and_client(&server_ca, &client_ca);
        let app = axum::Router::new().route("/orders", axum::routing::post(|| async { "taken" }));
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        let tls = certificates.server(&receiving(true), &[b"http/1.1"]).unwrap();
        let listener = crate::tls::Listener::new(tcp, Some(tls), "test", None).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let send = |names: &str| {
            let config: InterfaceConfig = serde_yaml_ng::from_str(&format!(
                "name: x\nsource: {{ mllp: {{ port: 1 }} }}\ndestinations: {{ receiver: {{ http: {{ url: 'https://localhost:{port}/orders'{names} }} }} }}\n"
            ))
            .unwrap();
            let d = config.destinations.values().next().cloned().unwrap();
            let Destination::Http { ca, certificate, .. } = &d.connector else { panic!("an HTTP destination") };
            let tls = certificates.named(&ConnectTls::new(ca, certificate)).unwrap();
            let mut sender = Sender::new(&config, &d, None, None, tls, None).unwrap();
            async move { outcome(sender.send(1, b"{}").await) }
        };
        assert_eq!(send(", ca: server-ca, certificate: client").await, Ok(()));
        let err = send(", ca: server-ca").await.unwrap_err();
        assert!(err.starts_with("transient:"), "no client certificate: {err}");
        let err = send("").await.unwrap_err();
        assert!(err.starts_with("transient:"), "the platform doesn't trust a private CA: {err}");
    }
}
