//! Who may call an HTTP source, how often, and with what body (1.1.6): `auth` (named API keys,
//! JWT bearer tokens checked against a JWK Set), `limit` (a token bucket per caller) and `schema`
//! (a JSON Schema every body must match).
//!
//! `admit` runs before the body is read (a middleware on the interface's route): a caller
//! without a key or token gets 401, one over its limit 429, and neither costs reading the body.
//! `check_body` runs on the body, before it's stored or reaches the code. Nothing here runs
//! between requests: the JWK Set is read when a request needs it (the first, then hourly, or for
//! a key it doesn't list, at most once a minute).

use anyhow::{Context, Result, anyhow, bail};
use aws_lc_rs::signature;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use ductus_core::config::{CallerLimit, InterfaceConfig, JwtAuth, Source};
use std::collections::{BTreeMap, HashMap};
use std::net::IpAddr;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How old a JWK Set may be before a request reads it again.
const JWKS_FRESH: Duration = Duration::from_secs(3600);
/// A token naming a key the set doesn't list reads the set again, at most this often.
const JWKS_RETRY: Duration = Duration::from_secs(60);
/// Clock difference allowed on `exp` and `nbf`.
const LEEWAY: u64 = 60;
/// How many of a body's schema errors the answer lists.
const ERRORS_SHOWN: usize = 5;
/// Buckets kept before idle, full ones are dropped (callers by address can be many).
const BUCKETS_KEPT: usize = 10_000;

/// Who called, as the code (`req.caller`) and the metrics see it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Caller {
    pub name: String,
    /// `key` or `jwt`.
    pub how: &'static str,
}

pub struct Callers {
    interface: String,
    /// Each named caller's key, hashed: the key itself isn't kept.
    keys: Vec<(String, [u8; 32])>,
    jwt: Option<Jwt>,
    limit: Option<CallerLimit>,
    buckets: Mutex<HashMap<String, Bucket>>,
    schema: Option<jsonschema::Validator>,
}

impl Callers {
    /// For an HTTP source with `auth`, `limit` or `schema`; `None` without any (nothing to check).
    pub fn new(config: &InterfaceConfig) -> Result<Option<Arc<Self>>> {
        let Source::Http { auth, limit, schema, .. } = &config.source else { return Ok(None) };
        if auth.is_none() && limit.is_none() && schema.is_none() {
            return Ok(None);
        }
        let keys = auth.iter().flat_map(|a| &a.keys).map(|(name, key)| (name.clone(), digest(key.trim()))).collect();
        let jwt = auth.as_ref().and_then(|a| a.jwt.clone()).map(Jwt::new).transpose()?;
        let schema = match schema {
            Some(file) => {
                Some(compile(&config.dir.join(file)).with_context(|| format!("source.http.schema `{file}`"))?)
            }
            None => None,
        };
        Ok(Some(Arc::new(Self {
            interface: config.name.clone(),
            keys,
            jwt,
            limit: limit.clone(),
            buckets: Mutex::default(),
            schema,
        })))
    }

    fn authenticates(&self) -> bool {
        !self.keys.is_empty() || self.jwt.is_some()
    }

    /// Before the body: who it is (with `auth`), and whether it's within its limit.
    pub async fn admit(&self, headers: &HeaderMap, peer: Option<IpAddr>) -> Result<Option<Caller>, Box<Response>> {
        let caller = if self.authenticates() {
            match self.authenticate(headers).await {
                Ok(c) => Some(c),
                Err(refusal) => {
                    count(&self.interface, "", refusal.answer);
                    return Err(Box::new(refusal.response(self.jwt.is_some())));
                }
            }
        } else {
            None
        };
        if let Some(limit) = &self.limit {
            let who = caller.as_ref().map(|c| c.name.clone()).or(peer.map(|p| p.to_string())).unwrap_or_default();
            if let Some(wait) = self.take(&who, limit) {
                count(&self.interface, caller.as_ref().map_or("", |c| &c.name), "limited");
                let seconds = wait.as_secs_f64().ceil().max(1.0) as u64;
                let mut response = json(
                    StatusCode::TOO_MANY_REQUESTS,
                    &format!(
                        "over this endpoint's limit of {} requests a minute: try again in {seconds} s",
                        limit.per_minute
                    ),
                );
                response.headers_mut().insert("retry-after", seconds.into());
                return Err(Box::new(response));
            }
        }
        Ok(caller)
    }

    /// The body, against `schema`: the first errors, as the 400 to answer.
    pub fn check_body(&self, caller: Option<&Caller>, body: &[u8]) -> Result<(), Box<Response>> {
        let name = caller.map_or("", |c| c.name.as_str());
        if let Some(schema) = &self.schema {
            let value: serde_json::Value = match serde_json::from_slice(body) {
                Ok(v) => v,
                Err(e) => {
                    count(&self.interface, name, "invalid");
                    return Err(Box::new(json(StatusCode::BAD_REQUEST, &format!("the body isn't JSON: {e}"))));
                }
            };
            let errors: Vec<String> = schema
                .iter_errors(&value)
                .take(ERRORS_SHOWN)
                .map(|e| {
                    let at = e.instance_path().to_string();
                    if at.is_empty() { e.to_string() } else { format!("{at}: {e}") }
                })
                .collect();
            if !errors.is_empty() {
                count(&self.interface, name, "invalid");
                let body =
                    serde_json::json!({ "error": "the body doesn't match this endpoint's schema", "errors": errors });
                return Err(Box::new(
                    (StatusCode::BAD_REQUEST, [("content-type", "application/json")], body.to_string()).into_response(),
                ));
            }
        }
        count(&self.interface, name, "accepted");
        Ok(())
    }

    async fn authenticate(&self, headers: &HeaderMap) -> Result<Caller, Refusal> {
        let header = |n: &str| headers.get(n).and_then(|v| v.to_str().ok()).map(str::trim);
        let authorization = header("authorization").unwrap_or("");
        let key = header("x-api-key").or_else(|| strip_scheme(authorization, "apikey"));
        if let Some(key) = key.filter(|_| !self.keys.is_empty()) {
            let presented = digest(key);
            // Every key compared, each in constant time: neither the match nor its place shows.
            let found =
                self.keys.iter().fold(None, |found, (name, k)| if same(k, &presented) { Some(name) } else { found });
            return match found {
                Some(name) => Ok(Caller { name: name.clone(), how: "key" }),
                None => Err(Refusal::new("unauthorized", "this API key isn't one this endpoint takes")),
            };
        }
        if let (Some(jwt), Some(token)) = (&self.jwt, strip_scheme(authorization, "bearer")) {
            return jwt.check(token).await.map(|name| Caller { name, how: "jwt" });
        }
        let wants = match (self.keys.is_empty(), self.jwt.is_some()) {
            (false, true) => "an API key (`X-API-Key`) or a bearer token",
            (false, false) => "an API key (`X-API-Key`)",
            _ => "a bearer token (`Authorization: Bearer …`)",
        };
        Err(Refusal::new("unauthorized", &format!("this endpoint needs {wants}")))
    }

    /// One request from `who`: `None` if its bucket had a token, else how long until it will.
    fn take(&self, who: &str, limit: &CallerLimit) -> Option<Duration> {
        let now = Instant::now();
        let per_second = f64::from(limit.per_minute) / 60.0;
        let capacity = f64::from(limit.burst());
        let mut buckets = self.buckets.lock().unwrap_or_else(|p| p.into_inner());
        if buckets.len() >= BUCKETS_KEPT && !buckets.contains_key(who) {
            // The idle ones are full again: forgetting them changes nothing.
            buckets.retain(|_, b| b.tokens(now, per_second, capacity) < capacity);
        }
        let bucket = buckets.entry(who.to_string()).or_insert(Bucket { tokens: capacity, at: now });
        let tokens = bucket.tokens(now, per_second, capacity);
        bucket.at = now;
        if tokens >= 1.0 {
            bucket.tokens = tokens - 1.0;
            None
        } else {
            bucket.tokens = tokens;
            Some(Duration::from_secs_f64((1.0 - tokens) / per_second))
        }
    }
}

struct Bucket {
    tokens: f64,
    at: Instant,
}

impl Bucket {
    fn tokens(&self, now: Instant, per_second: f64, capacity: f64) -> f64 {
        (self.tokens + now.duration_since(self.at).as_secs_f64() * per_second).min(capacity)
    }
}

/// A refused caller: why, in words for them, and how the metrics count it.
struct Refusal {
    answer: &'static str,
    status: StatusCode,
    why: String,
}

impl Refusal {
    fn new(answer: &'static str, why: &str) -> Self {
        Self { answer, status: StatusCode::UNAUTHORIZED, why: why.to_string() }
    }

    fn unavailable(why: String) -> Self {
        Self { answer: "unavailable", status: StatusCode::SERVICE_UNAVAILABLE, why }
    }

    fn response(&self, bearer: bool) -> Response {
        let mut response = json(self.status, &self.why);
        if self.status == StatusCode::UNAUTHORIZED {
            let challenge = if bearer { "Bearer" } else { "ApiKey" };
            response.headers_mut().insert("www-authenticate", axum::http::HeaderValue::from_static(challenge));
        } else {
            response.headers_mut().insert("retry-after", axum::http::HeaderValue::from_static("30"));
        }
        response
    }
}

fn json(status: StatusCode, error: &str) -> Response {
    (status, [("content-type", "application/json")], serde_json::json!({ "error": error }).to_string()).into_response()
}

/// `Scheme value` → `value`, the scheme in any case.
fn strip_scheme<'a>(header: &'a str, scheme: &str) -> Option<&'a str> {
    let (s, rest) = header.split_once(' ')?;
    s.eq_ignore_ascii_case(scheme).then(|| rest.trim()).filter(|r| !r.is_empty())
}

fn digest(key: &str) -> [u8; 32] {
    use sha2::Digest;
    sha2::Sha256::digest(key.as_bytes()).into()
}

/// Two digests equal, in time that doesn't depend on where they differ.
fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

/// For `ductus validate`: an HTTP source's `schema` compiled, and each JSON file in the
/// interface's `fixtures/` it rejects, with the first thing wrong (DUC128, DUC218). Files that
/// aren't JSON (a test's expected HL7) are left out. `Ok(vec![])` without a schema.
pub fn fixtures_against_schema(config: &InterfaceConfig) -> Result<Vec<(String, String)>> {
    let Source::Http { schema: Some(file), .. } = &config.source else { return Ok(Vec::new()) };
    let schema = compile(&config.dir.join(file)).with_context(|| format!("`schema: {file}`"))?;
    let Ok(entries) = std::fs::read_dir(config.dir.join("fixtures")) else { return Ok(Vec::new()) };
    let mut files: Vec<_> = entries.filter_map(|e| e.ok().map(|e| e.path())).filter(|p| p.is_file()).collect();
    files.sort();
    let mut rejected = Vec::new();
    for path in files {
        let Some(value) = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        else {
            continue;
        };
        if let Some(e) = schema.iter_errors(&value).next() {
            let at = e.instance_path().to_string();
            let what = if at.is_empty() { e.to_string() } else { format!("{at}: {e}") };
            rejected.push((path.file_name().unwrap_or_default().to_string_lossy().into_owned(), what));
        }
    }
    Ok(rejected)
}

fn compile(file: &std::path::Path) -> Result<jsonschema::Validator> {
    let text = std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
    let schema: serde_json::Value = serde_json::from_str(&text).context("it isn't JSON")?;
    jsonschema::validator_for(&schema).map_err(|e| anyhow!("it isn't a JSON Schema: {e}"))
}

/// A provider's tokens: its settings, and its JWK Set as last read.
struct Jwt {
    config: JwtAuth,
    client: reqwest::Client,
    set: tokio::sync::Mutex<KeySet>,
}

#[derive(Default)]
struct KeySet {
    keys: Vec<serde_json::Value>,
    read_at: Option<Instant>,
    tried_at: Option<Instant>,
}

impl Jwt {
    fn new(config: JwtAuth) -> Result<Self> {
        let client = crate::tls::http_client(None, reqwest::Client::builder().timeout(Duration::from_secs(10)))
            .context("an HTTP client for the JWK Set")?;
        Ok(Self { config, client, set: Default::default() })
    }

    /// The token's caller, if the provider signed it for this API and it's in date.
    async fn check(&self, token: &str) -> Result<String, Refusal> {
        let refused = |why: &str| Refusal::new("unauthorized", &format!("the bearer token: {why}"));
        let mut parts = token.split('.');
        let (Some(h), Some(c), Some(s), None) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
            return Err(refused("not a JWT"));
        };
        let decode = |p: &str| B64.decode(p).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok());
        let (Some(header), Some(claims), Ok(signature)) = (decode(h), decode(c), B64.decode(s)) else {
            return Err(refused("not a JWT"));
        };
        let alg = header["alg"].as_str().unwrap_or("");
        let kid = header["kid"].as_str();
        let key = self.key(kid, alg).await?.ok_or_else(|| refused("signed with a key the provider doesn't list"))?;
        if !verify(&key, alg, format!("{h}.{c}").as_bytes(), &signature) {
            return Err(refused("its signature doesn't verify"));
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        if claims["iss"].as_str() != Some(self.config.issuer.as_str()) {
            return Err(refused("from another issuer"));
        }
        let audience = &self.config.audience;
        let for_us = match &claims["aud"] {
            serde_json::Value::String(a) => a == audience,
            serde_json::Value::Array(all) => all.iter().any(|a| a.as_str() == Some(audience)),
            _ => false,
        };
        if !for_us {
            return Err(refused("for another audience"));
        }
        match claims["exp"].as_u64() {
            Some(exp) if exp + LEEWAY >= now => {}
            Some(_) => return Err(refused("expired")),
            None => return Err(refused("no `exp`")),
        }
        if claims["nbf"].as_u64().is_some_and(|nbf| nbf > now + LEEWAY) {
            return Err(refused("not valid yet"));
        }
        let claim = &self.config.caller_claim;
        claims[claim]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| refused(&format!("no `{claim}` claim to name the caller")))
    }

    /// The key `kid` names (or the only one for `alg` without a `kid`), reading the set when it's
    /// stale, or when it lacks that key and wasn't just read.
    async fn key(&self, kid: Option<&str>, alg: &str) -> Result<Option<serde_json::Value>, Refusal> {
        let mut set = self.set.lock().await;
        let now = Instant::now();
        let stale = set.read_at.is_none_or(|at| now.duration_since(at) > JWKS_FRESH);
        let found = |set: &KeySet| {
            set.keys
                .iter()
                .filter(|k| match kid {
                    Some(kid) => k["kid"].as_str() == Some(kid),
                    None => k["alg"].as_str().is_none_or(|a| a == alg),
                })
                .find(|k| k["kty"].as_str() == Some(if alg.starts_with("ES") { "EC" } else { "RSA" }))
                .cloned()
        };
        if !stale && let Some(key) = found(&set) {
            return Ok(Some(key));
        }
        if set.tried_at.is_some_and(|at| now.duration_since(at) < JWKS_RETRY) {
            return if set.keys.is_empty() {
                Err(Refusal::unavailable("can't check bearer tokens now: the provider's keys couldn't be read".into()))
            } else {
                Ok(found(&set))
            };
        }
        set.tried_at = Some(now);
        match self.read().await {
            Ok(keys) => {
                (set.keys, set.read_at) = (keys, Some(now));
                Ok(found(&set))
            }
            Err(e) => {
                tracing::warn!(jwks = %self.config.jwks, error = %format!("{e:#}"), "couldn't read the JWK Set");
                if set.keys.is_empty() {
                    Err(Refusal::unavailable(
                        "can't check bearer tokens now: the provider's keys couldn't be read".into(),
                    ))
                } else {
                    // The keys read before still check tokens.
                    Ok(found(&set))
                }
            }
        }
    }

    async fn read(&self) -> Result<Vec<serde_json::Value>> {
        let response = self.client.get(&self.config.jwks).send().await.map_err(|e| anyhow!("{}", e.without_url()))?;
        if !response.status().is_success() {
            bail!("it answered {}", response.status());
        }
        let text = response.text().await.map_err(|e| anyhow!("{}", e.without_url()))?;
        let set: serde_json::Value = serde_json::from_str(&text).map_err(|e| anyhow!("not a JWK Set: {e}"))?;
        set["keys"].as_array().cloned().ok_or_else(|| anyhow!("not a JWK Set: no `keys`"))
    }
}

/// A JWS signature by a JWK: RS256/384/512 and ES256/384.
fn verify(key: &serde_json::Value, alg: &str, input: &[u8], sig: &[u8]) -> bool {
    let b = |m: &str| key[m].as_str().and_then(|v| B64.decode(v).ok());
    match alg {
        "RS256" | "RS384" | "RS512" => {
            let (Some(n), Some(e)) = (b("n"), b("e")) else { return false };
            let params = match alg {
                "RS256" => &signature::RSA_PKCS1_2048_8192_SHA256,
                "RS384" => &signature::RSA_PKCS1_2048_8192_SHA384,
                _ => &signature::RSA_PKCS1_2048_8192_SHA512,
            };
            // JWKs give n without a leading zero; some providers add one anyway.
            let strip = |v: Vec<u8>| v.into_iter().skip_while(|b| *b == 0).collect::<Vec<u8>>();
            signature::RsaPublicKeyComponents { n: strip(n), e: strip(e) }.verify(params, input, sig).is_ok()
        }
        "ES256" | "ES384" => {
            let (Some(x), Some(y)) = (b("x"), b("y")) else { return false };
            let algorithm =
                if alg == "ES256" { &signature::ECDSA_P256_SHA256_FIXED } else { &signature::ECDSA_P384_SHA384_FIXED };
            let point = [vec![4], x, y].concat();
            signature::UnparsedPublicKey::new(algorithm, point).verify(input, sig).is_ok()
        }
        _ => false,
    }
}

/// Calls by interface, caller and answer (`accepted`, `unauthorized`, `limited`, `invalid`,
/// `unavailable`), since the start: `ductus_http_calls_total`.
type Counts = BTreeMap<(String, String, &'static str), u64>;
static CALLS: LazyLock<Mutex<Counts>> = LazyLock::new(Mutex::default);

fn count(interface: &str, caller: &str, answer: &'static str) {
    let mut calls = CALLS.lock().unwrap_or_else(|p| p.into_inner());
    *calls.entry((interface.to_string(), caller.to_string(), answer)).or_default() += 1;
}

/// Every count so far, for the metrics.
pub fn calls() -> Vec<(String, String, &'static str, u64)> {
    let calls = CALLS.lock().unwrap_or_else(|p| p.into_inner());
    calls.iter().map(|((i, c, a), n)| (i.clone(), c.clone(), *a, *n)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ductus_core::config::HttpAuth;

    fn callers(auth: Option<HttpAuth>, limit: Option<CallerLimit>) -> Callers {
        Callers {
            interface: "orders".into(),
            keys: auth.iter().flat_map(|a| &a.keys).map(|(n, k)| (n.clone(), digest(k))).collect(),
            jwt: auth.and_then(|a| a.jwt).map(|j| Jwt::new(j).unwrap()),
            limit,
            buckets: Mutex::default(),
            schema: None,
        }
    }

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        pairs.iter().map(|(k, v)| (k.parse::<axum::http::HeaderName>().unwrap(), v.parse().unwrap())).collect()
    }

    async fn status(c: &Callers, pairs: &[(&str, &str)]) -> Result<Option<Caller>, (u16, String)> {
        c.admit(&headers(pairs), None).await.map_err(|r| {
            let status = r.status().as_u16();
            let www = r.headers().get("www-authenticate").map(|v| v.to_str().unwrap().to_string()).unwrap_or_default();
            (status, www)
        })
    }

    #[tokio::test]
    async fn a_named_key_admits_its_caller_and_nothing_else_does() {
        let auth = HttpAuth {
            keys: [("clinic-a".to_string(), "k".repeat(20)), ("clinic-b".to_string(), "z".repeat(20))].into(),
            jwt: None,
        };
        let c = callers(Some(auth), None);
        let a = Some(Caller { name: "clinic-a".into(), how: "key" });
        assert_eq!(status(&c, &[("x-api-key", &"k".repeat(20))]).await, Ok(a.clone()));
        assert_eq!(status(&c, &[("authorization", &format!("ApiKey {}", "k".repeat(20)))]).await, Ok(a));
        assert_eq!(status(&c, &[("x-api-key", &"z".repeat(20))]).await.unwrap().unwrap().name, "clinic-b");
        assert_eq!(status(&c, &[("x-api-key", "nope")]).await, Err((401, "ApiKey".into())));
        assert_eq!(status(&c, &[]).await, Err((401, "ApiKey".into())));
        assert_eq!(status(&c, &[("authorization", "Bearer x")]).await, Err((401, "ApiKey".into())));
    }

    #[tokio::test]
    async fn a_caller_over_its_limit_waits_and_the_others_dont() {
        let auth =
            HttpAuth { keys: [("a".to_string(), "a".repeat(16)), ("b".to_string(), "b".repeat(16))].into(), jwt: None };
        let c = callers(Some(auth), Some(CallerLimit { per_minute: 60, burst: Some(2) }));
        let a = [("x-api-key", "a".repeat(16))];
        let a: Vec<(&str, &str)> = a.iter().map(|(k, v)| (*k, v.as_str())).collect();
        assert!(status(&c, &a).await.is_ok());
        assert!(status(&c, &a).await.is_ok());
        let over = c.admit(&headers(&a), None).await.unwrap_err();
        assert_eq!(over.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(over.headers()["retry-after"], "1");
        assert!(status(&c, &[("x-api-key", &"b".repeat(16))]).await.is_ok(), "b has its own bucket");
        // Without auth, by address.
        let open = callers(None, Some(CallerLimit { per_minute: 60, burst: None }));
        let one: IpAddr = "10.0.0.1".parse().unwrap();
        assert!(open.admit(&HeaderMap::new(), Some(one)).await.is_ok());
        assert!(open.admit(&HeaderMap::new(), Some(one)).await.is_err());
        assert!(open.admit(&HeaderMap::new(), Some("10.0.0.2".parse().unwrap())).await.is_ok());
    }

    #[test]
    fn a_body_is_checked_against_the_schema() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("order.schema.json");
        std::fs::write(
            &file,
            r#"{"type":"object","required":["mrn"],"properties":{"mrn":{"type":"string"},"qty":{"type":"integer"}}}"#,
        )
        .unwrap();
        let mut c = callers(None, None);
        c.schema = Some(compile(&file).unwrap());
        assert!(c.check_body(None, br#"{"mrn":"1","qty":2}"#).is_ok());
        let body = |r: Response| {
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            let bytes = rt.block_on(axum::body::to_bytes(r.into_body(), usize::MAX)).unwrap();
            serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()
        };
        let wrong = body(*c.check_body(None, br#"{"qty":"two"}"#).unwrap_err());
        let errors: Vec<&str> = wrong["errors"].as_array().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
        assert!(errors.iter().any(|e| e.contains("\"mrn\" is a required property")), "{errors:?}");
        assert!(errors.iter().any(|e| e.starts_with("/qty: ")), "{errors:?}");
        let not_json = body(*c.check_body(None, b"MSH|").unwrap_err());
        assert!(not_json["error"].as_str().unwrap().starts_with("the body isn't JSON"));
        std::fs::write(&file, r#"{"type": 12}"#).unwrap();
        assert!(compile(&file).unwrap_err().to_string().contains("isn't a JSON Schema"));
    }

    #[test]
    fn validate_finds_the_fixtures_the_schema_rejects() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("fixtures")).unwrap();
        std::fs::write(dir.path().join("o.schema.json"), r#"{"required":["mrn"]}"#).unwrap();
        std::fs::write(dir.path().join("fixtures/good.json"), r#"{"mrn":"1"}"#).unwrap();
        std::fs::write(dir.path().join("fixtures/bad.json"), r#"{"name":"x"}"#).unwrap();
        std::fs::write(dir.path().join("fixtures/expected.hl7"), "MSH|^~\\&|").unwrap();
        let mut config: InterfaceConfig = serde_yaml_ng::from_str(
            "name: o\nsource: { http: { port: 1, path: /o, schema: o.schema.json } }\nformat: json\ndestinations: { r: { mllp: { host: h, port: 1 } } }\n",
        )
        .unwrap();
        config.dir = dir.path().to_path_buf();
        let found = fixtures_against_schema(&config).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "bad.json");
        assert!(found[0].1.contains("\"mrn\" is a required property"), "{found:?}");
        std::fs::write(dir.path().join("o.schema.json"), "not json").unwrap();
        let e = format!("{:#}", fixtures_against_schema(&config).unwrap_err());
        assert!(e.contains("`schema: o.schema.json`") && e.contains("it isn't JSON"), "{e}");
    }

    /// A provider: its JWK Set (one P-384 key, `kid` k1) at /jwks, counting reads.
    async fn provider() -> (String, crate::oauth::Signer, Arc<std::sync::atomic::AtomicUsize>) {
        let pem = crate::oauth::new_key_pem().unwrap();
        let set = crate::oauth::jwks(&pem, Some("k1")).unwrap();
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen = reads.clone();
        let app = axum::Router::new().route(
            "/jwks",
            axum::routing::get(move || {
                seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let set = set.clone();
                async move { axum::Json(set) }
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/jwks", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        (url, crate::oauth::Signer::from_pem(&pem).unwrap(), reads)
    }

    fn token(signer: &crate::oauth::Signer, kid: &str, claims: serde_json::Value) -> String {
        signer.signed(&serde_json::json!({ "alg": "ES384", "kid": kid }), &claims).unwrap()
    }

    #[tokio::test]
    async fn a_bearer_token_is_checked_against_the_providers_keys() {
        let (jwks, signer, reads) = provider().await;
        let auth = HttpAuth {
            keys: Default::default(),
            jwt: Some(JwtAuth {
                jwks,
                issuer: "https://idp".into(),
                audience: "orders".into(),
                caller_claim: "client_id".into(),
            }),
        };
        let c = callers(Some(auth), None);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs();
        let good = serde_json::json!({ "iss": "https://idp", "aud": ["x", "orders"], "exp": now + 300, "client_id": "lab-portal" });
        let bearer = |t: String| format!("Bearer {t}");
        let ok = status(&c, &[("authorization", &bearer(token(&signer, "k1", good.clone())))]).await;
        assert_eq!(ok, Ok(Some(Caller { name: "lab-portal".into(), how: "jwt" })));
        let said = |claims: serde_json::Value, kid: &str| {
            let t = token(&signer, kid, claims);
            let c = &c;
            async move {
                let r = c.admit(&headers(&[("authorization", &format!("Bearer {t}"))]), None).await.unwrap_err();
                assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
                let bytes = axum::body::to_bytes((*r).into_body(), usize::MAX).await.unwrap();
                serde_json::from_slice::<serde_json::Value>(&bytes).unwrap()["error"].as_str().unwrap().to_string()
            }
        };
        let with = |k: &str, v: serde_json::Value| {
            let mut c = good.clone();
            c[k] = v;
            c
        };
        assert_eq!(said(with("iss", "https://other".into()), "k1").await, "the bearer token: from another issuer");
        assert_eq!(said(with("aud", "billing".into()), "k1").await, "the bearer token: for another audience");
        assert_eq!(said(with("exp", (now - 120).into()), "k1").await, "the bearer token: expired");
        assert_eq!(said(with("nbf", (now + 600).into()), "k1").await, "the bearer token: not valid yet");
        assert_eq!(
            said(with("client_id", serde_json::Value::Null), "k1").await,
            "the bearer token: no `client_id` claim to name the caller"
        );
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1, "the set read once");
        assert_eq!(said(good.clone(), "k9").await, "the bearer token: signed with a key the provider doesn't list");
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1, "not again within a minute of the last read");
        c.jwt.as_ref().unwrap().set.lock().await.tried_at = Some(Instant::now() - JWKS_RETRY - Duration::from_secs(1));
        assert_eq!(said(good.clone(), "k9").await, "the bearer token: signed with a key the provider doesn't list");
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2, "an unknown kid reads it again");
        assert_eq!(said(good.clone(), "k9").await, "the bearer token: signed with a key the provider doesn't list");
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 2, "but not twice within a minute");
        // Another key's signature under k1's name.
        let other = crate::oauth::Signer::from_pem(&crate::oauth::new_key_pem().unwrap()).unwrap();
        let forged = token(&other, "k1", good);
        let r = c.admit(&headers(&[("authorization", &bearer(forged))]), None).await.unwrap_err();
        assert_eq!(r.headers()["www-authenticate"], "Bearer");
    }
}
