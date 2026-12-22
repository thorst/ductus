//! SFTP connections (pure Rust: russh + russh-sftp), shared by SFTP sources and destinations.
//!
//! One connection per source or destination, opened on first use and kept open. After any
//! error the caller calls `reset`, and the next use reconnects.

use anyhow::{Context, Result, anyhow, bail};
use ductus_core::resources::SftpServer;
use russh::client::{AuthResult, KeyboardInteractiveAuthResponse};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{MethodKind, MethodSet, Preferred, cipher, kex, mac};
use russh_sftp::client::SftpSession;
use russh_sftp::client::error::Error as SftpError;
use russh_sftp::protocol::StatusCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncWriteExt;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

pub struct Connection {
    /// The server's name in resources.yaml, for messages.
    name: String,
    server: SftpServer,
    session: Option<Session>,
}

struct Session {
    ssh: russh::client::Handle<HostKeyCheck>,
    sftp: SftpSession,
}

/// Accepts the server only if its key matches `host_key`; remembers the key it saw so a refusal
/// can say which fingerprint to check.
struct HostKeyCheck {
    expected: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
}

impl russh::client::Handler for HostKeyCheck {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let fingerprint = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.fingerprint(HashAlg::Sha256),
            PublicKeyOrCertificate::Certificate(cert) => cert.public_key().fingerprint(HashAlg::Sha256),
        }
        .to_string();
        let accepted = match self.expected.as_deref().map(str::trim) {
            Some("any") => true,
            Some(expected) => expected == fingerprint,
            None => false,
        };
        *self.seen.lock().expect("host key lock") = Some(fingerprint);
        Ok(accepted)
    }
}

impl Connection {
    pub fn new(name: &str, server: SftpServer) -> Self {
        Self { name: name.to_string(), server, session: None }
    }

    /// Drop the connection (after an error); the next call reconnects.
    pub fn reset(&mut self) {
        self.session = None;
    }

    pub async fn sftp(&mut self) -> Result<&SftpSession> {
        if self.session.as_ref().is_some_and(|s| s.ssh.is_closed()) {
            self.session = None;
        }
        if self.session.is_none() {
            self.session = Some(self.connect().await?);
        }
        Ok(&self.session.as_ref().expect("connected").sftp)
    }

    async fn connect(&self) -> Result<Session> {
        let (name, s) = (&self.name, &self.server);
        let seen = Arc::new(Mutex::new(None));
        let check = HostKeyCheck { expected: s.host_key.clone(), seen: seen.clone() };
        let config = Arc::new(russh::client::Config {
            keepalive_interval: Some(Duration::from_secs(30)),
            preferred: algorithms(s.legacy_algorithms),
            ..Default::default()
        });
        let connecting = russh::client::connect(config, (s.host.as_str(), s.port), check);
        let mut ssh = match tokio::time::timeout(CONNECT_TIMEOUT, connecting).await {
            Err(_) => bail!("sftp `{name}`: timed out connecting to {}:{}", s.host, s.port),
            Ok(Ok(ssh)) => ssh,
            Ok(Err(e)) => {
                let seen = seen.lock().expect("host key lock").clone();
                return Err(match (seen, s.host_key.as_deref()) {
                    (Some(fp), None) => anyhow!(
                        "sftp `{name}`: {}:{} has host key {fp}. If that's the right server, add `host_key: {fp}` to it in resources.yaml",
                        s.host,
                        s.port
                    ),
                    (Some(fp), Some(expected)) if expected.trim() != "any" && expected.trim() != fp => anyhow!(
                        "sftp `{name}`: host key mismatch for {}:{}: expected {expected}, got {fp}. If the server's key was changed on purpose, update host_key",
                        s.host,
                        s.port
                    ),
                    _ => match nothing_in_common(&e, s.legacy_algorithms) {
                        Some(words) => anyhow!("sftp `{name}`: {}:{} {words}", s.host, s.port),
                        None => anyhow!(e).context(format!("sftp `{name}`: connecting to {}:{}", s.host, s.port)),
                    },
                });
            }
        };

        let mut tried = Vec::new();
        // What the server takes: said with each refusal.
        let mut takes = None;
        let mut accepted = false;
        if let Some(pem) = &s.private_key {
            let key = russh::keys::decode_secret_key(pem, s.passphrase.as_deref())
                .with_context(|| format!("sftp `{name}`: reading private_key"))?;
            let hash = ssh.best_supported_rsa_hash().await?.flatten();
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), hash);
            tried.push("private_key");
            accepted = outcome(ssh.authenticate_publickey(&s.user, key).await?, &mut takes);
        }
        if !accepted && let Some(password) = &s.password {
            // Asked first when no key was tried: a server that only takes passwords as answers to
            // its prompts would count a plain one as a failed login.
            if takes.is_none() {
                accepted = outcome(ssh.authenticate_none(&s.user).await?, &mut takes);
            }
            let offers = |m: MethodKind| takes.as_ref().is_none_or(|t: &MethodSet| t.contains(&m));
            if accepted {
                // No password wanted at all.
            } else if offers(MethodKind::Password) {
                tried.push("password");
                accepted = outcome(ssh.authenticate_password(&s.user, password).await?, &mut takes);
            } else if offers(MethodKind::KeyboardInteractive) {
                tried.push("password (as the answer to its prompt)");
                accepted = answer_prompts(&mut ssh, &s.user, password, &mut takes)
                    .await
                    .with_context(|| format!("sftp `{name}`: {}:{} refused the login", s.host, s.port))?;
            }
        }
        if !accepted {
            let takes: Vec<String> = takes.iter().flat_map(|t| t.iter()).map(|m| <&str>::from(m).to_string()).collect();
            bail!(
                "sftp `{name}`: {}:{} refused the login for user `{}` (tried: {}; it takes: {})",
                s.host,
                s.port,
                s.user,
                if tried.is_empty() { "nothing it takes".to_string() } else { tried.join(", ") },
                if takes.is_empty() { "nothing more".to_string() } else { takes.join(", ") },
            );
        }
        let channel = ssh.channel_open_session().await.context("opening SSH channel")?;
        channel.request_subsystem(true, "sftp").await.context("starting SFTP")?;
        let sftp = SftpSession::new(channel.into_stream()).await.context("starting SFTP")?;
        tracing::info!(server = %name, host = %s.host, "SFTP connected");
        Ok(Session { ssh, sftp })
    }

    /// Write a file whole: under a temporary dot-name first, then renamed, so a reader never
    /// sees half a file (and SFTP sources, ours included, skip dot-names). `flush`: on the server's
    /// disk first, where it can say so (the destination's `flush`).
    pub async fn put(&mut self, dir: &str, name: &str, data: &[u8], flush: bool) -> Result<()> {
        let sftp = self.sftp().await?;
        if !exists(sftp, dir).await?.unwrap_or(true) {
            sftp.create_dir(dir).await.with_context(|| format!("creating {dir}"))?;
        }
        let tmp = join(dir, &format!(".{name}.tmp"));
        let target = join(dir, name);
        let mut file = match sftp.create(&tmp).await {
            Ok(file) => file,
            // One left by a crash, on a server that won't open a file to overwrite it (ProFTPD's
            // default).
            Err(_) if sftp.remove_file(&tmp).await.is_ok() => {
                sftp.create(&tmp).await.with_context(|| format!("creating {tmp}"))?
            }
            Err(e) => return Err(anyhow!(e).context(format!("creating {tmp}"))),
        };
        file.write_all(data).await.with_context(|| format!("writing {tmp}"))?;
        // On the server's disk before it counts as delivered, where the server can say so
        // (OpenSSH's fsync@openssh.com; others skip it, and their disk is theirs): a file the server
        // still held in memory is lost if it loses power, as a local one was in the soak's hard reset.
        if flush {
            file.flush().await.with_context(|| format!("writing {tmp}"))?;
            file.sync_all().await.with_context(|| format!("flushing {tmp} to the server's disk"))?;
        }
        file.shutdown().await.with_context(|| format!("closing {tmp}"))?;
        // A plain rename doesn't replace a file on most servers. One with this name is an earlier
        // attempt at the same message (re-sent after a crash), so replacing it is right: in one
        // step where the server can (OpenSSH's posix-rename), else the old one goes first.
        let renaming = || format!("renaming {tmp} to {target} (the account must be allowed to rename there)");
        if exists(sftp, &target).await? == Some(true) {
            if sftp.posix_rename(&tmp, &target).await.unwrap_or(false) {
                return Ok(());
            }
            sftp.remove_file(&target).await.with_context(|| format!("replacing {target}"))?;
        }
        sftp.rename(&tmp, &target).await.with_context(renaming)?;
        Ok(())
    }
}

/// Whether `path` is there; None when the account may not look (a folder it can only write to).
pub async fn exists(sftp: &SftpSession, path: &str) -> Result<Option<bool>> {
    match sftp.try_exists(path).await {
        Ok(there) => Ok(Some(there)),
        Err(SftpError::Status(s)) if s.status_code == StatusCode::PermissionDenied => Ok(None),
        Err(e) => Err(anyhow!(e).context(format!("looking for {path}"))),
    }
}

/// The algorithms offered: russh's modern ones and the NIST curves (all that some servers in FIPS
/// mode have); with `legacy`, the ones of servers from before ~2014 last.
fn algorithms(legacy: bool) -> Preferred {
    let mut p = Preferred::DEFAULT;
    let kex = p.kex.to_mut();
    // Before the markers russh ends the list with (extensions, not algorithms).
    let end = kex.iter().position(|n| *n == kex::EXTENSION_SUPPORT_AS_CLIENT).unwrap_or(kex.len());
    let mut more = vec![kex::ECDH_SHA2_NISTP256, kex::ECDH_SHA2_NISTP384, kex::ECDH_SHA2_NISTP521];
    if legacy {
        more.extend([kex::DH_GEX_SHA1, kex::DH_G14_SHA1]);
        p.mac.to_mut().extend([mac::HMAC_SHA1_ETM, mac::HMAC_SHA1]);
        p.cipher.to_mut().extend([cipher::AES_256_CBC, cipher::AES_192_CBC, cipher::AES_128_CBC]);
    }
    p.kex.to_mut().splice(end..end, more);
    p
}

/// A server with no algorithm in common, in words; None for any other error.
fn nothing_in_common(e: &russh::Error, legacy: bool) -> Option<String> {
    let russh::Error::NoCommonAlgo { kind, theirs, .. } = e else { return None };
    let advice = if legacy {
        "nothing this engine accepts, even with `legacy_algorithms`: its owner must turn on a newer one"
    } else {
        "nothing this engine accepts by default: ask its owner to turn on a newer one, or set \
         `legacy_algorithms: true` on this server in resources.yaml if they can't"
    };
    Some(format!("offers only old algorithms ({kind:?}: {}): {advice}", theirs.join(", ")))
}

/// Whether the login is done; if not, what the server would take next.
fn outcome(result: AuthResult, takes: &mut Option<MethodSet>) -> bool {
    match result {
        AuthResult::Success => true,
        AuthResult::Failure { remaining_methods, .. } => {
            *takes = Some(remaining_methods);
            false
        }
    }
}

/// Keyboard-interactive: the server asks for the password with a prompt of its own (PAM,
/// ProFTPD and many appliances). Only a single hidden prompt, once, is answered with it: anything
/// else is a question the configuration has no answer to (a one-time code).
async fn answer_prompts(
    ssh: &mut russh::client::Handle<HostKeyCheck>,
    user: &str,
    password: &str,
    takes: &mut Option<MethodSet>,
) -> Result<bool> {
    let mut answered = false;
    let mut reply = ssh.authenticate_keyboard_interactive_start(user, None).await?;
    loop {
        let answers = match reply {
            KeyboardInteractiveAuthResponse::Success => return Ok(true),
            KeyboardInteractiveAuthResponse::Failure { remaining_methods, .. } => {
                *takes = Some(remaining_methods);
                return Ok(false);
            }
            // A message without a question still wants its (empty) answer.
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } if prompts.is_empty() => Vec::new(),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. }
                if !answered && prompts.len() == 1 && !prompts[0].echo =>
            {
                answered = true;
                vec![password.to_string()]
            }
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let asked: Vec<&str> = prompts.iter().map(|p| p.prompt.trim()).collect();
                bail!(
                    "it asks for more than the password ({}): an interface can't answer that, so ask its owner for an \
                     account that signs in with a key",
                    asked.join("; ")
                );
            }
        };
        reply = ssh.authenticate_keyboard_interactive_respond(answers).await?;
    }
}

/// `dir/name` on the server (SFTP paths always use `/`).
pub fn join(dir: &str, name: &str) -> String {
    match dir.trim_end_matches('/') {
        "" if dir.starts_with('/') => format!("/{name}"),
        "" | "." => name.to_string(),
        d => format!("{d}/{name}"),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn joins_paths() {
        assert_eq!(super::join("out", "a.csv"), "out/a.csv");
        assert_eq!(super::join("/data/out/", "a.csv"), "/data/out/a.csv");
        assert_eq!(super::join("/", "a.csv"), "/a.csv");
        assert_eq!(super::join(".", "a.csv"), "a.csv");
    }
}
