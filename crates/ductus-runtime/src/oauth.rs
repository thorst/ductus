//! OAuth 2.0 tokens for `apis:` entries with `oauth2:` (1.1.6): the client-credentials grant,
//! the client proven by its secret or by a JWT signed with its private key (RFC 7523, as SMART
//! Backend Services ask).
//!
//! One token per entry per engine, whoever calls (code's `api()`, an `http` destination): held in
//! memory, fetched again a minute before it expires, or after the API answered 401 to it. One fetch
//! at a time; calls made meanwhile wait for it. After a failed fetch the next waits 5 s, so a
//! broken setup costs the token server one request every 5 s, not one per message.

use anyhow::{Context, Result, anyhow, bail};
use aws_lc_rs::rand::SecureRandom;
use aws_lc_rs::signature::{self, EcdsaKeyPair, KeyPair, RsaKeyPair};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ductus_core::resources::{Api, ClientAuth, OAuth2};
use ductus_script::TRANSIENT;
use rustls::pki_types::{PrivateKeyDer, pem::PemObject};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How long a signed client assertion is good for: SMART allows at most 5 minutes.
const ASSERTION_LIFETIME: u64 = 240;
/// After a failed token request, the next waits this long.
const AFTER_FAILURE: Duration = Duration::from_secs(5);
/// A token without `expires_in` is used this long.
const UNSAID_LIFETIME: Duration = Duration::from_secs(300);

/// The token source for an `apis:` entry with `oauth2:`, shared by everything in this engine that
/// calls that API; `None` for an entry without. A changed `oauth2:` (after a reload) is a new
/// source, so a token is never sent under settings other than the ones that got it.
pub fn source(name: &str, api: &Api, client: &reqwest::Client) -> Result<Option<Arc<TokenSource>>> {
    let Some(config) = &api.oauth2 else { return Ok(None) };
    static SOURCES: LazyLock<Mutex<HashMap<String, Arc<TokenSource>>>> = LazyLock::new(Mutex::default);
    let key = format!("{name}\u{0}{}", fingerprint(config));
    let mut sources = SOURCES.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(found) = sources.get(&key) {
        return Ok(Some(found.clone()));
    }
    let made = Arc::new(TokenSource::new(name, config, client.clone())?);
    sources.retain(|k, _| !k.starts_with(&format!("{name}\u{0}")));
    sources.insert(key, made.clone());
    Ok(Some(made))
}

/// The settings that make a token, hashed (the secret and key among them, never kept as text).
fn fingerprint(c: &OAuth2) -> String {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    for part in [
        Some(&c.token_url),
        Some(&c.client_id),
        c.client_secret.as_ref(),
        c.private_key.as_ref(),
        c.key_id.as_ref(),
        c.scope.as_ref(),
    ] {
        h.update(part.map(String::as_bytes).unwrap_or(b"-"));
        h.update([0]);
    }
    h.update([c.client_auth as u8]);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub struct TokenSource {
    api: String,
    config: OAuth2,
    signer: Option<Signer>,
    client: reqwest::Client,
    held: tokio::sync::Mutex<Held>,
}

#[derive(Default)]
struct Held {
    token: Option<(String, Instant)>,
    failed: Option<(String, Instant)>,
}

impl TokenSource {
    /// A source of its own, not shared (`ductus doctor` asks the server afresh); the engine's
    /// calls use `source`.
    pub fn new(api: &str, config: &OAuth2, client: reqwest::Client) -> Result<Self> {
        let signer = match &config.private_key {
            Some(pem) => Some(Signer::from_pem(pem).with_context(|| format!("api `{api}`: oauth2.private_key"))?),
            None => None,
        };
        Ok(Self { api: api.to_string(), config: config.clone(), signer, client, held: Default::default() })
    }

    /// A token to send: the one held while it's good, else a new one. A failure is temporary
    /// (the message waits and is tried again).
    pub async fn bearer(&self) -> Result<String> {
        let mut held = self.held.lock().await;
        let now = Instant::now();
        if let Some((token, renew_at)) = &held.token
            && now < *renew_at
        {
            return Ok(token.clone());
        }
        if let Some((why, at)) = &held.failed
            && now < *at + AFTER_FAILURE
        {
            bail!("{TRANSIENT} {why}");
        }
        match self.fetch().await {
            Ok((token, lifetime)) => {
                held.token = Some((token.clone(), now + renew_in(lifetime)));
                held.failed = None;
                Ok(token)
            }
            Err(e) => {
                let why = format!("api `{}`: couldn't get a token from {}: {e:#}", self.api, self.config.token_url);
                tracing::warn!(api = %self.api, error = %why, "OAuth2 token request failed");
                held.failed = Some((why.clone(), now));
                held.token = None;
                bail!("{TRANSIENT} {why}")
            }
        }
    }

    /// The API answered 401 to `token`: drop it, so the next `bearer` fetches a new one (unless
    /// another caller already has).
    pub async fn refused(&self, token: &str) {
        let mut held = self.held.lock().await;
        if held.token.as_ref().is_some_and(|(t, _)| t == token) {
            held.token = None;
        }
    }

    /// One token request. Its answer's `access_token` and `expires_in`.
    async fn fetch(&self) -> Result<(String, Option<Duration>)> {
        let c = &self.config;
        let mut form: Vec<(&str, String)> = vec![("grant_type", "client_credentials".into())];
        if let Some(scope) = &c.scope {
            form.push(("scope", scope.clone()));
        }
        let mut request = self.client.post(&c.token_url).timeout(Duration::from_secs(30));
        match (&self.signer, &c.client_secret) {
            (Some(signer), _) => {
                let assertion = signer.assertion(&c.client_id, &c.token_url, c.key_id.as_deref())?;
                form.push(("client_assertion_type", "urn:ietf:params:oauth:client-assertion-type:jwt-bearer".into()));
                form.push(("client_assertion", assertion));
            }
            (None, Some(secret)) if c.client_auth == ClientAuth::Post => {
                form.push(("client_id", c.client_id.clone()));
                form.push(("client_secret", secret.clone()));
            }
            (None, Some(secret)) => {
                // RFC 6749 2.3.1: each form-encoded before Basic.
                let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
                request = request.basic_auth(enc(&c.client_id), Some(enc(secret)));
            }
            (None, None) => bail!("no client_secret or private_key"),
        }
        let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(form).finish();
        let response = request
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .header(reqwest::header::ACCEPT, "application/json")
            .body(body)
            .send()
            .await
            .map_err(|e| anyhow!("{}", plain(&e)))?;
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        let json: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        if !status.is_success() {
            let error = json["error"].as_str().unwrap_or("");
            let description = json["error_description"].as_str().map(|d| format!(" ({d})")).unwrap_or_default();
            let said = if error.is_empty() { text.chars().take(200).collect::<String>() } else { error.to_string() };
            bail!("{} {said}{description}", status.as_u16());
        }
        let token = json["access_token"]
            .as_str()
            .filter(|t| !t.is_empty())
            .ok_or_else(|| anyhow!("its answer has no access_token"))?;
        if let Some(kind) = json["token_type"].as_str()
            && !kind.eq_ignore_ascii_case("bearer")
        {
            bail!("it gave a `{kind}` token: only Bearer tokens are supported");
        }
        // A number, or a number in a string (some servers).
        let expires_in =
            json["expires_in"].as_u64().or_else(|| json["expires_in"].as_str().and_then(|s| s.parse().ok()));
        Ok((token.to_string(), expires_in.map(Duration::from_secs)))
    }
}

/// When to fetch again: a minute before it expires, or halfway for a short-lived one.
fn renew_in(lifetime: Option<Duration>) -> Duration {
    match lifetime {
        None => UNSAID_LIFETIME,
        Some(l) if l > Duration::from_secs(120) => l - Duration::from_secs(60),
        Some(l) => l / 2,
    }
}

/// A reqwest error with its causes, without the URL (it's said beside).
fn plain(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "timed out after 30 s".into();
    }
    let mut why = e.to_string();
    if let Some(u) = e.url() {
        why = why.replace(&format!(" ({u})"), "").replace(u.as_str(), "the token URL");
    }
    let mut source = std::error::Error::source(e);
    while let Some(s) = source {
        why = format!("{why}: {s}");
        source = s.source();
    }
    why
}

/// A client's private key: RS384 for RSA, ES384 for P-384 (the two SMART Backend Services names).
pub enum Signer {
    Rsa(RsaKeyPair),
    Ec(EcdsaKeyPair),
}

impl Signer {
    /// From PEM text: PKCS#8 (`PRIVATE KEY`), PKCS#1 (`RSA PRIVATE KEY`) or SEC1 (`EC PRIVATE KEY`).
    pub fn from_pem(pem: &str) -> Result<Self> {
        let der = PrivateKeyDer::from_pem_slice(pem.trim().as_bytes())
            .map_err(|_| anyhow!("not a PEM private key (it starts `-----BEGIN PRIVATE KEY-----`)"))?;
        let p384 = &signature::ECDSA_P384_SHA384_FIXED_SIGNING;
        let made = match &der {
            PrivateKeyDer::Pkcs1(k) => RsaKeyPair::from_der(k.secret_pkcs1_der()).map(Signer::Rsa).ok(),
            PrivateKeyDer::Sec1(k) => {
                EcdsaKeyPair::from_private_key_der(p384, k.secret_sec1_der()).map(Signer::Ec).ok()
            }
            PrivateKeyDer::Pkcs8(k) => RsaKeyPair::from_pkcs8(k.secret_pkcs8_der())
                .map(Signer::Rsa)
                .or_else(|_| EcdsaKeyPair::from_pkcs8(p384, k.secret_pkcs8_der()).map(Signer::Ec))
                .ok(),
            _ => None,
        };
        made.ok_or_else(|| {
            anyhow!("not an RSA (2048 bits or more) or P-384 key: SMART asks for RS384 or ES384 (`ductus api key` makes one)")
        })
    }

    /// `RS384` or `ES384`.
    pub fn algorithm(&self) -> &'static str {
        match self {
            Signer::Rsa(_) => "RS384",
            Signer::Ec(_) => "ES384",
        }
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>> {
        let rng = aws_lc_rs::rand::SystemRandom::new();
        match self {
            Signer::Rsa(k) => {
                let mut out = vec![0; k.public_modulus_len()];
                k.sign(&signature::RSA_PKCS1_SHA384, &rng, message, &mut out).map_err(|_| anyhow!("signing failed"))?;
                Ok(out)
            }
            Signer::Ec(k) => Ok(k.sign(&rng, message).map_err(|_| anyhow!("signing failed"))?.as_ref().to_vec()),
        }
    }

    /// The public half as a JWK (RFC 7517), with `kid` and what it's for.
    pub fn jwk(&self, kid: Option<&str>) -> serde_json::Value {
        let mut jwk = self.public_members();
        let kid = kid.map(str::to_string).unwrap_or_else(|| self.thumbprint());
        let o = jwk.as_object_mut().expect("an object");
        o.insert("alg".into(), self.algorithm().into());
        o.insert("use".into(), "sig".into());
        o.insert("kid".into(), kid.into());
        jwk
    }

    /// The members RFC 7638 hashes, in its order.
    fn public_members(&self) -> serde_json::Value {
        match self {
            Signer::Rsa(k) => {
                let p = k.public_key();
                serde_json::json!({
                    "e": B64.encode(p.exponent().big_endian_without_leading_zero()),
                    "kty": "RSA",
                    "n": B64.encode(p.modulus().big_endian_without_leading_zero()),
                })
            }
            Signer::Ec(k) => {
                // The uncompressed point: 0x04, then x and y, 48 bytes each.
                let point = k.public_key().as_ref();
                let (x, y) = point[1..].split_at((point.len() - 1) / 2);
                serde_json::json!({ "crv": "P-384", "kty": "EC", "x": B64.encode(x), "y": B64.encode(y) })
            }
        }
    }

    /// The key's RFC 7638 thumbprint: the default `kid`.
    pub fn thumbprint(&self) -> String {
        // serde_json writes an object's members sorted and without spaces: RFC 7638's form.
        let canonical = self.public_members().to_string();
        B64.encode(aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, canonical.as_bytes()))
    }

    /// A client assertion for the token endpoint `audience` (RFC 7523 3; SMART's claims).
    pub fn assertion(&self, client_id: &str, audience: &str, kid: Option<&str>) -> Result<String> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let mut jti = [0u8; 16];
        aws_lc_rs::rand::SystemRandom::new().fill(&mut jti).map_err(|_| anyhow!("no random bytes"))?;
        let kid = kid.map(str::to_string).unwrap_or_else(|| self.thumbprint());
        let header = serde_json::json!({ "alg": self.algorithm(), "typ": "JWT", "kid": kid });
        let claims = serde_json::json!({
            "iss": client_id,
            "sub": client_id,
            "aud": audience,
            "iat": now,
            "exp": now + ASSERTION_LIFETIME,
            "jti": B64.encode(jti),
        });
        self.signed(&header, &claims)
    }

    /// A compact JWS of `claims` under `header` (which names the algorithm: this key's).
    pub fn signed(&self, header: &serde_json::Value, claims: &serde_json::Value) -> Result<String> {
        let signing_input = format!("{}.{}", B64.encode(header.to_string()), B64.encode(claims.to_string()));
        let signature = self.sign(signing_input.as_bytes())?;
        Ok(format!("{signing_input}.{}", B64.encode(signature)))
    }
}

/// A new P-384 private key, as PEM (PKCS#8): `ductus api key`.
pub fn new_key_pem() -> Result<String> {
    let rng = aws_lc_rs::rand::SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P384_SHA384_FIXED_SIGNING, &rng)
        .map_err(|_| anyhow!("couldn't make a key"))?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(pkcs8.as_ref());
    let lines: Vec<&str> =
        b64.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).expect("base64 is ASCII")).collect();
    Ok(format!("-----BEGIN PRIVATE KEY-----\n{}\n-----END PRIVATE KEY-----\n", lines.join("\n")))
}

/// The JWK Set to register with the server for a private key.
pub fn jwks(pem: &str, kid: Option<&str>) -> Result<serde_json::Value> {
    Ok(serde_json::json!({ "keys": [Signer::from_pem(pem)?.jwk(kid)] }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::post;

    fn verify(jwt: &str, jwk: &serde_json::Value) -> serde_json::Value {
        let (input, sig) = jwt.rsplit_once('.').unwrap();
        let sig = B64.decode(sig).unwrap();
        let b = |m: &str| B64.decode(jwk[m].as_str().unwrap()).unwrap();
        match jwk["kty"].as_str().unwrap() {
            "RSA" => signature::RsaPublicKeyComponents { n: b("n"), e: b("e") }
                .verify(&signature::RSA_PKCS1_2048_8192_SHA384, input.as_bytes(), &sig)
                .unwrap(),
            _ => {
                let point = [vec![4], b("x"), b("y")].concat();
                signature::UnparsedPublicKey::new(&signature::ECDSA_P384_SHA384_FIXED, point)
                    .verify(input.as_bytes(), &sig)
                    .unwrap()
            }
        }
        let claims = input.split('.').nth(1).unwrap();
        serde_json::from_slice(&B64.decode(claims).unwrap()).unwrap()
    }

    #[test]
    fn a_new_key_signs_assertions_its_jwks_verifies() {
        let pem = new_key_pem().unwrap();
        let signer = Signer::from_pem(&pem).unwrap();
        assert_eq!(signer.algorithm(), "ES384");
        let set = jwks(&pem, None).unwrap();
        let jwk = &set["keys"][0];
        assert_eq!(jwk["kid"], signer.thumbprint());
        assert_eq!((jwk["crv"].as_str(), jwk["alg"].as_str()), (Some("P-384"), Some("ES384")));
        let jwt = signer.assertion("client-1", "https://auth.example/token", None).unwrap();
        let claims = verify(&jwt, jwk);
        assert_eq!((claims["iss"].as_str(), claims["sub"].as_str()), (Some("client-1"), Some("client-1")));
        assert_eq!(claims["aud"], "https://auth.example/token");
        assert!(claims["exp"].as_u64().unwrap() - claims["iat"].as_u64().unwrap() <= 300);
        // A fresh jti each time.
        let again = signer.assertion("client-1", "https://auth.example/token", Some("k2")).unwrap();
        assert_ne!(verify(&again, jwk)["jti"], claims["jti"]);
        let header: serde_json::Value =
            serde_json::from_slice(&B64.decode(again.split('.').next().unwrap()).unwrap()).unwrap();
        assert_eq!((header["alg"].as_str(), header["kid"].as_str()), (Some("ES384"), Some("k2")));
    }

    #[test]
    fn an_rsa_key_signs_rs384_and_the_wrong_keys_are_said() {
        let rsa = rcgen::KeyPair::generate_for(&rcgen::PKCS_RSA_SHA256).unwrap();
        let signer = Signer::from_pem(&rsa.serialize_pem()).unwrap();
        assert_eq!(signer.algorithm(), "RS384");
        let jwt = signer.assertion("c", "https://a/token", None).unwrap();
        verify(&jwt, &signer.jwk(None));
        let p256 = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let e = Signer::from_pem(&p256.serialize_pem()).err().unwrap().to_string();
        assert!(e.contains("P-384"), "{e}");
        let e = Signer::from_pem("hello").err().unwrap().to_string();
        assert!(e.contains("not a PEM private key"), "{e}");
    }

    /// A token server: counts requests; answers 401 invalid_client to a wrong secret, else a
    /// token numbered by the request.
    async fn token_server(expires_in: u64) -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = count.clone();
        let app = axum::Router::new().route(
            "/token",
            post(move |h: axum::http::HeaderMap, body: String| {
                let seen = seen.clone();
                async move {
                    let n = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                    let basic = h.get("authorization").and_then(|v| v.to_str().ok()).unwrap_or("");
                    let good = basic
                        == format!("Basic {}", base64::engine::general_purpose::STANDARD.encode("ductus:s%26cret"))
                        || body.contains("client_secret=s%26cret")
                        || body.contains("client_assertion=");
                    if !good || !body.contains("grant_type=client_credentials") {
                        return (
                            axum::http::StatusCode::UNAUTHORIZED,
                            r#"{"error":"invalid_client","error_description":"bad secret"}"#.to_string(),
                        );
                    }
                    (
                        axum::http::StatusCode::OK,
                        format!(r#"{{"access_token":"t{n}","token_type":"bearer","expires_in":{expires_in}}}"#),
                    )
                }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/token", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        (url, count)
    }

    fn config(token_url: &str, secret: &str, auth: ClientAuth) -> OAuth2 {
        OAuth2 {
            token_url: token_url.into(),
            client_id: "ductus".into(),
            client_secret: Some(secret.into()),
            private_key: None,
            key_id: None,
            scope: Some("system/Patient.read".into()),
            client_auth: auth,
        }
    }

    #[tokio::test]
    async fn a_token_is_held_until_refused_and_a_failure_waits() {
        let (url, count) = token_server(3600).await;
        let n = || count.load(std::sync::atomic::Ordering::SeqCst);
        let source =
            TokenSource::new("epic", &config(&url, "s&cret", ClientAuth::Basic), reqwest::Client::new()).unwrap();
        assert_eq!(source.bearer().await.unwrap(), "t1");
        assert_eq!(source.bearer().await.unwrap(), "t1");
        assert_eq!(n(), 1, "held, not fetched again");
        source.refused("someone else's").await;
        assert_eq!(source.bearer().await.unwrap(), "t1");
        source.refused("t1").await;
        assert_eq!(source.bearer().await.unwrap(), "t2");

        let post = TokenSource::new("p", &config(&url, "s&cret", ClientAuth::Post), reqwest::Client::new()).unwrap();
        assert_eq!(post.bearer().await.unwrap(), "t3");

        let wrong = TokenSource::new("w", &config(&url, "nope", ClientAuth::Basic), reqwest::Client::new()).unwrap();
        let e = wrong.bearer().await.unwrap_err().to_string();
        assert!(e.starts_with(TRANSIENT), "{e}");
        assert!(
            e.contains("api `w`: couldn't get a token from") && e.contains("401 invalid_client (bad secret)"),
            "{e}"
        );
        let before = n();
        let again = wrong.bearer().await.unwrap_err().to_string();
        assert_eq!((again, n()), (e, before), "the failure is said again without asking for 5 s");
    }

    #[tokio::test]
    async fn a_call_carries_the_token_and_tries_once_more_after_a_401() {
        use ductus_script::{FetchRequest, FetchResponse};
        let (url, count) = token_server(3600).await;
        let source = Arc::new(
            TokenSource::new("a", &config(&url, "s&cret", ClientAuth::Basic), reqwest::Client::new()).unwrap(),
        );
        let sent = Arc::new(Mutex::new(Vec::new()));
        // The API takes t2 only: t1 "expired early".
        let send = |r: FetchRequest| {
            let sent = sent.clone();
            async move {
                let auth = r.headers.get("authorization").cloned().unwrap_or_default();
                sent.lock().unwrap().push(auth.clone());
                let status = if auth == "Bearer t1" { 401 } else { 200 };
                Ok(FetchResponse { status, headers: Default::default(), body: String::new() })
            }
        };
        let request = |headers: &[(&str, &str)]| FetchRequest {
            api: None,
            url: "https://api.example/x".into(),
            method: "GET".into(),
            headers: headers.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            body: None,
            timeout_ms: None,
            keep: None,
        };
        let answer = crate::services::with_token(Some(&source), request(&[]), send).await.unwrap();
        assert_eq!(answer.status, 200);
        assert_eq!(*sent.lock().unwrap(), ["Bearer t1", "Bearer t2"]);
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
        // The code's own Authorization wins, and no token is asked for.
        crate::services::with_token(Some(&source), request(&[("authorization", "Basic mine")]), send).await.unwrap();
        assert_eq!(sent.lock().unwrap().last().map(String::as_str), Some("Basic mine"));
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_short_token_is_renewed_halfway_and_a_key_signs_in() {
        let (url, count) = token_server(2).await;
        let mut c = config(&url, "", ClientAuth::Basic);
        c.client_secret = None;
        c.private_key = Some(new_key_pem().unwrap());
        let source = TokenSource::new("smart", &c, reqwest::Client::new()).unwrap();
        assert_eq!(source.bearer().await.unwrap(), "t1");
        tokio::time::sleep(Duration::from_millis(1100)).await;
        assert_eq!(source.bearer().await.unwrap(), "t2");
        assert_eq!(count.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(renew_in(Some(Duration::from_secs(3600))), Duration::from_secs(3540));
        assert_eq!(renew_in(None), UNSAID_LIFETIME);
    }
}
