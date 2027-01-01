//! Signed provenance over the Ductus link (`docs/link-protocol.md`, "Provenance"): each engine on
//! a message's way signs a **step**: what it received, what it sent, and the step before. The
//! first engine's signature can't cover what the third one gets, since the second one's code may
//! change the message; the chain says who changed it, and a change nobody signed for shows.
//!
//! A step is signed with the certificate the engine presents on the link. It travels as the very
//! text that was signed, so no two implementations need to agree on how JSON is written.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use ductus_core::config::{LinkSigned, OnMismatch};
use ductus_core::tls::SubjectPattern;
use ductus_link::Step;
use rustls::SignatureScheme;
use rustls::pki_types::{CertificateDer, UnixTime};
use rustls::sign::CertifiedKey;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Before what's signed: the key also signs TLS handshakes, and neither may pass for the other.
const CONTEXT: &[u8] = b"ductus-link-provenance/1\n";

/// The most engines on a message's way: a loop between engines ends here, not in a header that
/// no longer fits.
pub const MOST_STEPS: usize = 16;

/// The most bytes of JSON they may take with their certificates, in a part of the frame that holds
/// 65,535 with everything else in it.
pub const MOST_BYTES: usize = 60_000;

/// What one engine says it did with the message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Said {
    pub v: u32,
    /// Its name: its certificate's.
    pub engine: String,
    pub interface: String,
    pub destination: String,
    /// The message's id there, and how many times a person resent it.
    pub id: u64,
    pub resend: u32,
    /// When it received it, µs since the Unix epoch.
    pub received_at: i64,
    /// SHA-256 of what it received and of what it sent, in hex.
    #[serde(rename = "in")]
    pub received: String,
    #[serde(rename = "out")]
    pub sent: String,
    /// SHA-256 of the text of the step before; none for the first engine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

/// Certificates by fingerprint, each with its intermediates (leaf first).
pub type Chains = HashMap<String, Vec<CertificateDer<'static>>>;

pub fn sha256(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(bytes.len() * 2), |mut out, b| {
        let _ = write!(out, "{b:02x}");
        out
    })
}

fn to_sign(said: &str) -> Vec<u8> {
    [CONTEXT, said.as_bytes()].concat()
}

/// Sign `said` with the certificate this engine presents.
pub fn sign(key: &CertifiedKey, said: &Said) -> anyhow::Result<Step> {
    use anyhow::Context;
    const SCHEMES: [SignatureScheme; 6] = [
        SignatureScheme::ECDSA_NISTP256_SHA256,
        SignatureScheme::ECDSA_NISTP384_SHA384,
        SignatureScheme::ED25519,
        SignatureScheme::RSA_PSS_SHA256,
        SignatureScheme::RSA_PSS_SHA384,
        SignatureScheme::RSA_PSS_SHA512,
    ];
    let signer =
        key.key.choose_scheme(&SCHEMES).context("the link's certificate has a key of a kind that can't sign")?;
    let said = serde_json::to_string(said)?;
    let signature = signer.sign(&to_sign(&said)).context("signing the message's provenance")?;
    Ok(Step {
        cert: sha256(key.cert.first().context("the link's certificate is empty")?),
        alg: signer.scheme().into(),
        sig: BASE64.encode(signature),
        said,
    })
}

/// The message a chain came with: what its last step must say.
pub struct Arrived<'a> {
    /// The sending engine, by the certificate of its connection.
    pub engine: &'a str,
    pub id: u64,
    pub resend: u32,
    pub received_at: i64,
    pub payload: &'a [u8],
}

/// Check every step, first to last; what they say, or the first thing wrong, in words for a person.
///
/// A certificate is judged at the time the *next* engine received the message (which that engine
/// signed), the last one at `now`: a message that waited past a renewal stays good.
pub fn check(
    steps: &[Step],
    chains: &Chains,
    roots: &rustls::RootCertStore,
    arrived: &Arrived<'_>,
    now: UnixTime,
) -> Result<Vec<Said>, String> {
    if steps.is_empty() {
        return Err("it isn't signed".into());
    }
    if steps.len() > MOST_STEPS {
        return Err(format!(
            "{} engines on its way, more than {MOST_STEPS}: do two links send to each other?",
            steps.len()
        ));
    }
    let mut said: Vec<Said> = Vec::with_capacity(steps.len());
    for (i, step) in steps.iter().enumerate() {
        let s: Said = serde_json::from_str(&step.said).map_err(|e| format!("step {} can't be read: {e}", i + 1))?;
        if s.v != 1 {
            return Err(format!("step {} is version {}, this engine reads 1", i + 1, s.v));
        }
        match (i.checked_sub(1).map(|p| (&steps[p], &said[p])), &s.before) {
            (None, None) => {}
            (None, Some(_)) => return Err(format!("`{}` names a step before it that isn't here", s.engine)),
            (Some((before, _)), named) if named.as_deref() != Some(&sha256(before.said.as_bytes())) => {
                return Err(format!("`{}` didn't sign for the step before it", s.engine));
            }
            (Some((_, before)), _) if before.sent != s.received => {
                return Err(format!(
                    "changed between `{}` and `{}`: one sent something else than the other received",
                    before.engine, s.engine
                ));
            }
            _ => {}
        }
        said.push(s);
    }
    for (i, (step, s)) in steps.iter().zip(&said).enumerate() {
        let at = match said.get(i + 1) {
            Some(next) => UnixTime::since_unix_epoch(std::time::Duration::from_micros(next.received_at.max(0) as u64)),
            None => now,
        };
        signed(step, s, chains, roots, at).map_err(|why| format!("`{}`: {why}", s.engine))?;
    }
    let last = said.last().expect("not empty");
    if last.engine != arrived.engine {
        return Err(format!("signed last by `{}`, but sent by `{}`", last.engine, arrived.engine));
    }
    if (last.id, last.resend, last.received_at) != (arrived.id, arrived.resend, arrived.received_at) {
        return Err(format!("`{}` signed for its message {}, not this one", last.engine, last.id));
    }
    if last.sent != sha256(arrived.payload) {
        return Err(format!("it isn't what `{}` signed for", last.engine));
    }
    Ok(said)
}

/// Whether `step` is signed by the certificate it names, which is `s.engine`'s and trusted at `at`.
fn signed(step: &Step, s: &Said, chains: &Chains, roots: &rustls::RootCertStore, at: UnixTime) -> Result<(), String> {
    let chain = chains.get(&step.cert).ok_or("its certificate didn't come with it")?;
    let (leaf, intermediates) = chain.split_first().ok_or("its certificate didn't come with it")?;
    // By content, not by what the sender called it.
    if sha256(leaf) != step.cert {
        return Err("its certificate isn't the one named".into());
    }
    let cert = webpki::EndEntityCert::try_from(leaf).map_err(|e| format!("its certificate can't be read: {e}"))?;
    let algorithms = rustls::crypto::aws_lc_rs::default_provider().signature_verification_algorithms;
    cert.verify_for_usage(algorithms.all, &roots.roots, intermediates, at, webpki::KeyUsage::client_auth(), None, None)
        .map_err(|e| format!("its certificate isn't trusted here: {e}"))?;
    let presented = crate::tls::presented(leaf).ok_or("its certificate can't be read")?;
    if crate::link::engine_name(&presented).as_deref() != Some(&s.engine) {
        return Err("its certificate is another engine's".into());
    }
    let scheme = SignatureScheme::from(step.alg);
    let (_, tried) = algorithms
        .mapping
        .iter()
        .find(|(known, _)| *known == scheme)
        .ok_or_else(|| format!("signed with {scheme:?}, which this engine doesn't check"))?;
    let signature = BASE64.decode(&step.sig).map_err(|_| "its signature can't be read")?;
    let message = to_sign(&step.said);
    if tried.iter().any(|a| cert.verify_signature(*a, &message, &signature).is_ok()) {
        Ok(())
    } else {
        Err("its signature doesn't match what it says".into())
    }
}

/// An interface's `signed:`, ready to check with.
pub struct Checker {
    roots: Arc<rustls::RootCertStore>,
    origins: Vec<SubjectPattern>,
    /// Refuse what doesn't check out (`on_failure: refuse`), or take it and say so.
    pub refuse: bool,
}

impl Checker {
    pub fn new(signed: &LinkSigned, certificates: &crate::tls::Certificates) -> anyhow::Result<Self> {
        Ok(Self {
            roots: certificates.roots(&signed.ca)?,
            origins: signed.origins.iter().map(|o| SubjectPattern::parse(o)).collect::<anyhow::Result<_>>()?,
            refuse: signed.on_failure == OnMismatch::Refuse,
        })
    }

    /// [`check`], and that the first engine is one of `origins`.
    pub fn check(
        &self,
        steps: &[Step],
        chains: &Chains,
        arrived: &Arrived<'_>,
        now: UnixTime,
    ) -> Result<Vec<Said>, String> {
        let said = check(steps, chains, &self.roots, arrived, now)?;
        if !self.origins.is_empty() {
            let first = chains.get(&steps[0].cert).and_then(|c| crate::tls::presented(c.first()?));
            if !first.is_some_and(|p| ductus_core::tls::allowed(&self.origins, &p)) {
                return Err(format!("it comes first from `{}`, which `signed.origins` doesn't list", said[0].engine));
            }
        }
        Ok(said)
    }
}

/// A chain of certificates as it travels.
pub fn to_wire(chain: &[CertificateDer<'static>]) -> Vec<String> {
    chain.iter().map(|c| BASE64.encode(c)).collect()
}

/// The certificates that came with a message and are what they're called; others are as absent.
pub fn from_wire(
    certs: &BTreeMap<String, Vec<String>>,
) -> impl Iterator<Item = (String, Vec<CertificateDer<'static>>)> {
    certs.iter().filter_map(|(name, chain)| {
        let chain: Vec<CertificateDer<'static>> =
            chain.iter().map(|c| Some(BASE64.decode(c).ok()?.into())).collect::<Option<_>>()?;
        (sha256(chain.first()?) == *name).then(|| (name.clone(), chain))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tls::testing::{Ca, ca, leaf};
    use rcgen::DnType;

    struct Engine {
        name: &'static str,
        key: Arc<CertifiedKey>,
    }

    fn engine(ca: &Ca, name: &'static str) -> Engine {
        let (cert, key) = leaf(ca, &[(DnType::CommonName, name)], &[name], 30);
        Engine { name, key: crate::tls::testing::certified(&cert, &key) }
    }

    impl Engine {
        fn step(&self, id: u64, received: &[u8], sent: &[u8], before: Option<&Step>) -> Step {
            let said = Said {
                v: 1,
                engine: self.name.into(),
                interface: "adt".into(),
                destination: "next".into(),
                id,
                resend: 0,
                received_at: micros(),
                received: sha256(received),
                sent: sha256(sent),
                before: before.map(|b| sha256(b.said.as_bytes())),
            };
            sign(&self.key, &said).unwrap()
        }
    }

    fn micros() -> i64 {
        UnixTime::now().as_secs() as i64 * 1_000_000
    }

    fn certs(engines: &[&Engine]) -> Chains {
        engines.iter().map(|e| (sha256(&e.key.cert[0]), e.key.cert.clone())).collect()
    }

    fn judge(steps: &[Step], chains: &Chains, ca: &Ca, payload: &[u8]) -> Result<Vec<Said>, String> {
        let last: Said = serde_json::from_str(&steps.last().unwrap().said).unwrap();
        let arrived = Arrived { engine: &last.engine, id: last.id, resend: 0, received_at: last.received_at, payload };
        check(steps, chains, &crate::tls::testing::roots(ca), &arrived, UnixTime::now())
    }

    #[test]
    fn a_relayed_message_says_who_received_it_first_and_who_changed_it() {
        let ca = ca("sites");
        let (a, b) = (engine(&ca, "site-a"), engine(&ca, "hub"));
        let first = a.step(7, b"order", b"order", None);
        let second = b.step(9, b"order", b"order, for the lab", Some(&first));
        let said = judge(&[first, second], &certs(&[&a, &b]), &ca, b"order, for the lab").unwrap();
        assert_eq!((said[0].engine.as_str(), said[0].id), ("site-a", 7));
        assert_eq!(said[0].received, said[0].sent, "site A sent it as it came");
        assert_ne!(said[1].received, said[1].sent, "the hub changed it, and signed for that");
    }

    #[test]
    fn whatever_nobody_signed_for_shows() {
        let (ours, theirs) = (ca("sites"), ca("someone else's"));
        let (a, b, stranger) = (engine(&ours, "site-a"), engine(&ours, "hub"), engine(&theirs, "site-a"));
        let all = certs(&[&a, &b, &stranger]);
        let first = a.step(7, b"x", b"x", None);
        let second = b.step(9, b"x", b"y", Some(&first));
        let wrong = |steps: &[Step], payload: &[u8]| judge(steps, &all, &ours, payload).unwrap_err();

        assert_eq!(wrong(&[first.clone(), second.clone()], b"z"), "it isn't what `hub` signed for");
        assert!(wrong(std::slice::from_ref(&second), b"y").contains("names a step before it that isn't here"));
        // The hub claims to have received something site A never sent.
        let other = b.step(9, b"w", b"y", Some(&first));
        assert!(wrong(&[first.clone(), other], b"y").contains("changed between `site-a` and `hub`"));
        // Another first step than the one the hub signed for.
        let swapped = a.step(8, b"x", b"x", None);
        assert!(wrong(&[swapped, second.clone()], b"y").contains("didn't sign for the step before it"));
        // Words changed after signing, a certificate of a CA we don't trust, one that isn't here.
        let mut edited = first.clone();
        edited.said = edited.said.replace("\"id\":7", "\"id\":8");
        assert_eq!(wrong(&[edited], b"x"), "`site-a`: its signature doesn't match what it says");
        assert!(wrong(&[stranger.step(1, b"x", b"x", None)], b"x").contains("isn't trusted here"));
        assert!(
            judge(std::slice::from_ref(&first), &Chains::new(), &ours, b"x")
                .unwrap_err()
                .contains("didn't come with it")
        );
        // The hub's own certificate under site A's name.
        let mut said: Said = serde_json::from_str(&first.said).unwrap();
        said.id = 3;
        assert!(wrong(&[sign(&b.key, &said).unwrap()], b"x").contains("is another engine's"));
    }

    #[test]
    fn a_step_cant_be_put_on_another_message() {
        let ca = ca("sites");
        let a = engine(&ca, "site-a");
        let step = a.step(7, b"x", b"x", None);
        let at = serde_json::from_str::<Said>(&step.said).unwrap().received_at;
        let check = |engine: &str, id: u64, resend: u32| {
            let arrived = Arrived { engine, id, resend, received_at: at, payload: b"x" };
            check(
                std::slice::from_ref(&step),
                &certs(&[&a]),
                &crate::tls::testing::roots(&ca),
                &arrived,
                UnixTime::now(),
            )
        };
        assert!(check("site-a", 7, 0).is_ok());
        assert!(check("site-a", 8, 0).unwrap_err().contains("not this one"));
        assert!(check("site-a", 7, 1).unwrap_err().contains("not this one"));
        assert!(check("hub", 7, 0).unwrap_err().contains("but sent by `hub`"));
    }
}
