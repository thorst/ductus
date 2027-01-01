//! Engine services for interface code: named database pools, HTTP requests, environment
//! variables, secrets.

use crate::lookup_cache::{self, Answer, LookupCache, Says};
use crate::mssql;
use crate::stats::ResourceCalls;
use anyhow::{Result, anyhow, bail};
use ductus_core::console::Consoles;
use ductus_core::pgtls::SslMode;
use ductus_core::resources::{Api, Database, DbConnection};
use ductus_core::{Environment, InterfaceConfig, Resources};
use ductus_script::{BoxFuture, FetchRequest, FetchResponse, Keep, Services, TRANSIENT};
use serde_json::Value;
use sqlx::postgres::{PgConnectOptions, PgPool, PgSslMode};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

/// Bigger responses are refused: interface code holds them in memory.
const MAX_RESPONSE: usize = 16 * 1024 * 1024;

pub(crate) enum Pool {
    Postgres(PgPool),
    Sqlserver(Box<mssql::Pool>),
}

/// Database pools by resource name.
pub(crate) type Pools = Arc<HashMap<String, Pool>>;

/// A pool for the database resource `name`; `size` overrides its `max_connections`. `tls`: what
/// its CA and client certificate name, loaded (SQL Server: only the CA). `read_only`: Postgres
/// sessions refuse writes (`ductus replay`).
fn make_pool(name: &str, db: &Database, size: Option<u32>, tls: Option<&DbTls>, read_only: bool) -> Pool {
    match db {
        Database::Postgres(c) => {
            let c = DbConnection { max_connections: size.unwrap_or(c.max_connections), ..c.clone() };
            Pool::Postgres(postgres_pool(&c, tls.cloned().unwrap_or_default(), read_only))
        }
        Database::Sqlserver(c) => Pool::Sqlserver(Box::new(
            mssql::Pool::new(
                &ductus_core::resources::SqlServerConnection {
                    max_connections: size.unwrap_or(c.max_connections),
                    ..c.clone()
                },
                tls.and_then(|t| t.ca.as_deref()),
            )
            .said_as(name),
        )),
    }
}

/// Shared by every worker thread: connection pools are created once per resource.
pub struct SharedServices {
    /// The environment's variables, secrets and `console:`; swapped by a deploy that changes its
    /// file (0.7.5.2.3), read at each call (`env()`, `secret()`, each `console` line).
    env: std::sync::RwLock<Arc<Environment>>,
    /// Which of the code's `console` lines reach the log: the environment's level, and each
    /// interface's own for a while (`ductus console`).
    consoles: Arc<Consoles>,
    definitions: BTreeMap<String, Database>,
    /// Database resources' CA and client certificate, loaded once (dedicated pools use them too).
    db_tls: HashMap<String, DbTls>,
    databases: HashMap<String, Pool>,
    apis: BTreeMap<String, Api>,
    /// The tokens of APIs with `oauth2:` (one per API in this engine: `oauth::source`).
    tokens: BTreeMap<String, Arc<crate::oauth::TokenSource>>,
    /// `fetch()`'s client and what it may reach (`fetch.allow`; `fetch_guard`).
    http: reqwest::Client,
    fetch_guard: Arc<crate::fetch_guard::Guard>,
    /// `api()`'s client for APIs without TLS settings of their own: redirects stay on the
    /// API's origin, so its headers (tokens) go nowhere else.
    api_plain: reqwest::Client,
    /// APIs that name a CA or client certificate have a client of their own.
    api_http: BTreeMap<String, reqwest::Client>,
    /// Each resource's calls: counted and timed.
    calls: Arc<ResourceCalls>,
    /// Answers the code asked to keep, for every interface (`lookups.cache_mb`).
    lookups: Arc<LookupCache>,
    /// Each worker thread's isolate: its heap and collections (`stats::Isolates`).
    isolates: Arc<crate::stats::Isolates>,
    /// Database and HTTP calls run on the engine's main (multi-threaded) runtime. A socket is served by
    /// the runtime that opened it; if a worker thread's runtime opened it, its replies would
    /// wait while that thread is busy running JavaScript.
    io: tokio::runtime::Handle,
}

impl SharedServices {
    /// Pools connect lazily, so a database that's down at startup doesn't stop the engine;
    /// queries against it fail as temporary errors and the messages wait.
    ///
    /// Must be called on the engine's main runtime.
    pub fn new(env: Environment, resources: &Resources, certificates: &crate::tls::Certificates) -> Result<Self> {
        Self::with(env, resources, certificates, false)
    }

    /// For `ductus replay`: Postgres sessions are read-only (`default_transaction_read_only`), so a
    /// `db().query` that writes is refused by the server. SQL Server has no such session setting.
    pub(crate) fn read_only(
        env: Environment,
        resources: &Resources,
        certificates: &crate::tls::Certificates,
    ) -> Result<Self> {
        Self::with(env, resources, certificates, true)
    }

    fn with(
        env: Environment,
        resources: &Resources,
        certificates: &crate::tls::Certificates,
        read_only: bool,
    ) -> Result<Self> {
        let mut db_tls = HashMap::new();
        for (name, db) in &resources.databases {
            let tls = match db {
                Database::Postgres(c) => DbTls::load(c, certificates),
                Database::Sqlserver(c) => DbTls::load_ca(c.ca.as_deref(), certificates),
            };
            db_tls.insert(name.clone(), tls.map_err(|e| anyhow!("database `{name}`: {e:#}"))?);
        }
        let databases = resources
            .databases
            .iter()
            .map(|(name, db)| (name.clone(), make_pool(name, db, None, db_tls.get(name), read_only)))
            .collect();
        let mut api_http = BTreeMap::new();
        for (name, api) in resources.apis.iter().filter(|(_, a)| a.tls().is_set()) {
            let client = api_client(api, certificates).map_err(|e| anyhow!("api `{name}`: {e:#}"))?;
            api_http.insert(name.clone(), client);
        }
        let fetch_guard = crate::fetch_guard::Guard::fetch(None);
        let api_plain = crate::fetch_guard::guarded(http_builder(), &crate::fetch_guard::Guard::api(), true)
            .build()
            .expect("building the HTTP client");
        let mut tokens = BTreeMap::new();
        for (name, api) in &resources.apis {
            if let Some(source) = crate::oauth::source(name, api, api_http.get(name).unwrap_or(&api_plain))? {
                tokens.insert(name.clone(), source);
            }
        }
        Ok(Self {
            consoles: Arc::new(Consoles::new(env.console())),
            env: std::sync::RwLock::new(Arc::new(env)),
            definitions: resources.databases.clone(),
            db_tls,
            databases,
            apis: resources.apis.clone(),
            tokens,
            http: fetch_client(&fetch_guard),
            fetch_guard,
            api_plain,
            api_http,
            calls: Arc::new(ResourceCalls::new(resources.databases.keys().cloned(), resources.apis.keys().cloned())),
            lookups: Arc::new(LookupCache::new(ductus_core::settings::Lookups::default().cache_bytes())),
            isolates: Arc::default(),
            io: tokio::runtime::Handle::current(),
        })
    }

    /// `fetch()` reaches only what `allow` lists (`fetch.allow` in ductus.yaml), link-local
    /// addresses never.
    pub fn fetch_allow(self, allow: Option<ductus_core::allow::Destinations>) -> Self {
        let fetch_guard = crate::fetch_guard::Guard::fetch(allow);
        Self { http: fetch_client(&fetch_guard), fetch_guard, ..self }
    }

    /// How much the shared cache may hold (`lookups.cache_mb`).
    pub(crate) fn lookups_of(self, settings: &ductus_core::settings::Lookups) -> Self {
        Self { lookups: Arc::new(LookupCache::new(settings.cache_bytes())), ..self }
    }

    pub(crate) fn lookups(&self) -> Arc<LookupCache> {
        self.lookups.clone()
    }

    /// The engine's `console` levels, made before these services (the key thread has them too).
    pub(crate) fn with_consoles(self, consoles: Arc<Consoles>) -> Self {
        Self { consoles, ..self }
    }

    /// The environment the code reads now.
    pub(crate) fn environment(&self) -> Arc<Environment> {
        self.env.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// From the next call on, code reads `env` (a deploy changed the environment file); the one it
    /// replaces is returned, to put back when the deploy fails.
    pub(crate) fn swap_environment(&self, env: Arc<Environment>) -> Arc<Environment> {
        self.consoles.set_environment(env.console());
        std::mem::replace(&mut *self.env.write().unwrap_or_else(std::sync::PoisonError::into_inner), env)
    }

    /// Each resource's call counts and timings (for the API and `/metrics`).
    pub(crate) fn calls(&self) -> Arc<ResourceCalls> {
        self.calls.clone()
    }

    /// Each worker thread's isolate, as of its last collection (for the API and `/metrics`).
    pub(crate) fn isolates(&self) -> Arc<crate::stats::Isolates> {
        self.isolates.clone()
    }

    /// Run a call, timed under `stats` when it's a known resource.
    async fn timed<T>(stats: Option<&crate::stats::CallStats>, call: impl Future<Output = Result<T>>) -> Result<T> {
        match stats {
            Some(stats) => stats.time(call).await,
            None => call.await,
        }
    }

    /// An interface's own pools (`dedicated_pools`), created once and shared by its worker
    /// threads. Names were checked against resources.yaml at startup.
    pub(crate) fn dedicated_pools(&self, config: &InterfaceConfig) -> Pools {
        Arc::new(
            config
                .dedicated_pools
                .iter()
                .filter_map(|(name, size)| {
                    let pool = make_pool(name, self.definitions.get(name)?, Some(*size), self.db_tls.get(name), false);
                    Some((name.clone(), pool))
                })
                .collect(),
        )
    }

    /// The interface's own pool for `name` if it has one, else the shared one.
    fn pool<'a>(&'a self, own: &'a HashMap<String, Pool>, name: &str) -> Result<&'a Pool> {
        own.get(name).or_else(|| self.databases.get(name)).ok_or_else(|| {
            let known: Vec<_> = self.databases.keys().map(String::as_str).collect();
            anyhow!("no database named `{name}` in resources.yaml (defined: {})", known.join(", "))
        })
    }

    fn spawn<T: Send + 'static>(&self, call: impl Future<Output = Result<T>> + Send + 'static) -> BoxFuture<T> {
        let task = self.io.spawn(call);
        Box::pin(async move { task.await.map_err(|e| anyhow!("engine service call failed: {e}"))? })
    }
}

fn http_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(concat!("ductus/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
}

/// `fetch()`'s client, reaching what `guard` allows.
fn fetch_client(guard: &Arc<crate::fetch_guard::Guard>) -> reqwest::Client {
    crate::fetch_guard::guarded(http_builder(), guard, false).build().expect("building the HTTP client")
}

/// The client for calls to `api` (one of its own when it names a CA or client certificate):
/// link-local addresses refused, redirects only on the API's own origin.
pub(crate) fn api_client(api: &Api, certificates: &crate::tls::Certificates) -> Result<reqwest::Client> {
    let builder = crate::fetch_guard::guarded(http_builder(), &crate::fetch_guard::Guard::api(), true);
    certificates.http(&api.tls(), builder)
}

/// The URL for messages: without query string, fragment or password (they may carry secrets).
fn shown(url: &reqwest::Url) -> String {
    let mut url = url.clone();
    url.set_query(None);
    url.set_fragment(None);
    let _ = url.set_password(None);
    url.to_string()
}

/// An `api(name)` request made concrete: its URL under the API's, the API's headers (code's own
/// win), and its timeout unless the code set one. Requests without `api` pass through.
fn resolve_api(apis: &BTreeMap<String, Api>, mut r: FetchRequest) -> Result<FetchRequest> {
    let Some(name) = r.api.take() else { return Ok(r) };
    let api = apis.get(&name).ok_or_else(|| {
        let known: Vec<_> = apis.keys().map(String::as_str).collect();
        let known = if known.is_empty() { "none".to_string() } else { known.join(", ") };
        anyhow!("no api named `{name}` in resources.yaml (defined: {known})")
    })?;
    let mut headers: BTreeMap<String, String> =
        api.headers.iter().map(|(k, v)| (k.to_ascii_lowercase(), v.clone())).collect();
    headers.extend(r.headers);
    Ok(FetchRequest {
        api: None,
        url: api.url_for(&r.url),
        headers,
        timeout_ms: r.timeout_ms.or(api.timeout.map(|t| t.as_millis() as u64)),
        ..r
    })
}

/// A request to an API with `oauth2:`: its token in `Authorization` (unless the code set that
/// header itself), and once more with a new token if the API answers 401 (it expired early, or
/// the server forgot it). A token that can't be had fails the call as temporary.
pub(crate) async fn with_token<F, Fut>(
    token: Option<&Arc<crate::oauth::TokenSource>>,
    request: FetchRequest,
    send: F,
) -> Result<FetchResponse>
where
    F: Fn(FetchRequest) -> Fut,
    Fut: std::future::Future<Output = Result<FetchResponse>>,
{
    let Some(token) = token.filter(|_| !request.headers.contains_key("authorization")) else {
        return send(request).await;
    };
    let bearer = |r: &FetchRequest, t: &str| {
        let mut r = r.clone();
        r.headers.insert("authorization".into(), format!("Bearer {t}"));
        r
    };
    let first = token.bearer().await?;
    let answer = send(bearer(&request, &first)).await?;
    if answer.status != 401 {
        return Ok(answer);
    }
    token.refused(&first).await;
    let second = token.bearer().await?;
    send(bearer(&request, &second)).await
}

/// One HTTP request for interface code. Network errors and timeouts are temporary (the message
/// retries); every status is returned as a response, and the SDK decides what to retry. A
/// request `guard` refuses (here, or at a name's addresses or a redirect: `fetch_guard`) is a
/// permanent error.
async fn http_fetch(
    client: &reqwest::Client,
    guard: &crate::fetch_guard::Guard,
    r: FetchRequest,
) -> Result<FetchResponse> {
    let timeout_ms = r.timeout_ms.unwrap_or(30_000).max(1);
    let url = reqwest::Url::parse(&r.url).map_err(|e| anyhow!("fetch: invalid URL: {e}"))?;
    if !matches!(url.scheme(), "http" | "https") {
        bail!("fetch: only http and https URLs are supported, not `{}:`", url.scheme());
    }
    let method = reqwest::Method::from_bytes(r.method.as_bytes())
        .map_err(|_| anyhow!("fetch: invalid method `{}`", r.method))?;
    let label = format!("{method} {}", shown(&url));
    if let Err(why) = guard.url(&url) {
        bail!("{label}: {why}");
    }
    let mut request = client.request(method, url).timeout(Duration::from_millis(timeout_ms));
    for (name, value) in &r.headers {
        request = request.header(name, value);
    }
    if let Some(body) = r.body {
        request = request.body(body);
    }
    let failed = |e: reqwest::Error| {
        if e.is_builder() {
            return anyhow!("{label}: {}", e.without_url());
        }
        if let Some(refused) = crate::fetch_guard::Refused::in_chain(&e) {
            return anyhow!("{label}: {refused}");
        }
        let why = if e.is_timeout() {
            format!("timed out after {timeout_ms} ms")
        } else {
            // The chain has the useful part ("connection refused", "certificate expired").
            let e = e.without_url();
            let mut why = e.to_string();
            let mut source = std::error::Error::source(&e);
            while let Some(s) = source {
                why = format!("{why}: {s}");
                source = s.source();
            }
            why
        };
        anyhow!("{TRANSIENT} {label} failed: {why}")
    };
    let mut response = request.send().await.map_err(failed)?;
    let mut headers = BTreeMap::<String, String>::new();
    for (name, value) in response.headers() {
        let value = String::from_utf8_lossy(value.as_bytes());
        headers
            .entry(name.as_str().to_string())
            .and_modify(|v| {
                v.push_str(", ");
                v.push_str(&value);
            })
            .or_insert_with(|| value.into_owned());
    }
    let status = response.status().as_u16();
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(failed)? {
        if body.len() + chunk.len() > MAX_RESPONSE {
            bail!("{label}: the response is larger than {} MB", MAX_RESPONSE / 1024 / 1024);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(FetchResponse { status, headers, body: String::from_utf8_lossy(&body).into_owned() })
}

/// A database resource's `ca` and `certificate`, loaded: what its connections trust besides the
/// system's certificates, and present (Postgres; SQL Server has only the CA).
#[derive(Clone, Default)]
pub(crate) struct DbTls {
    pub(crate) ca: Option<Vec<u8>>,
    certificate: Option<Arc<crate::tls::Pair>>,
}

impl DbTls {
    /// The names were checked by `ductus_core::tls::check_outbound`; one that didn't load fails
    /// with why.
    pub(crate) fn load(c: &DbConnection, certificates: &crate::tls::Certificates) -> Result<Self> {
        let certificate = c.certificate.as_deref().map(|name| certificates.pair_or_why(name).cloned()).transpose()?;
        Ok(Self { certificate, ..Self::load_ca(c.ca.as_deref(), certificates)? })
    }

    /// Only a CA (SQL Server).
    pub(crate) fn load_ca(ca: Option<&str>, certificates: &crate::tls::Certificates) -> Result<Self> {
        let ca = ca.map(|name| certificates.ca_pem(name).map(<[u8]>::to_vec)).transpose()?;
        Ok(Self { ca, certificate: None })
    }
}

/// How the engine connects to a Postgres resource (also what `ductus doctor` checks): its
/// `tls:` mode, trusting the system's certificates plus its `ca`, presenting its `certificate`.
pub(crate) fn postgres_options(c: &DbConnection, tls: &DbTls) -> PgConnectOptions {
    let mode = match c.mode() {
        SslMode::Disable | SslMode::Allow => PgSslMode::Disable,
        SslMode::Prefer => PgSslMode::Prefer,
        SslMode::Require => PgSslMode::Require,
        SslMode::VerifyCa => PgSslMode::VerifyCa,
        SslMode::VerifyFull => PgSslMode::VerifyFull,
    };
    let mut options = PgConnectOptions::new()
        .host(&c.host)
        .port(c.port.unwrap_or(5432))
        .database(&c.database)
        .username(&c.user)
        .password(&c.password)
        .ssl_mode(mode);
    if let Some(ca) = &tls.ca {
        options = options.ssl_root_cert_from_pem(ca.clone());
    }
    match &tls.certificate {
        Some(pair) => with_client_certificate(options, &pair.pem().1),
        None => options,
    }
}

fn with_client_certificate(options: PgConnectOptions, pem: &crate::tls::PairPem) -> PgConnectOptions {
    options.ssl_client_cert_from_pem(&pem.0).ssl_client_key_from_pem(&pem.1)
}

/// The pool copies the client certificate into its options: a renewal from the pair's files is
/// put there too, so the next connection presents it (open ones keep theirs until they close).
fn postgres_pool(c: &DbConnection, tls: DbTls, read_only: bool) -> PgPool {
    let mut options = postgres_options(c, &tls);
    if read_only {
        options = options.options([("default_transaction_read_only", "on")]);
    }
    // A ping only after a second idle, as the engine's own pool (a round trip saved per lookup);
    // a connection that broke within that second fails as temporary, and the message is retried.
    let pool = ductus_store::tls::pool_options()
        .max_connections(c.max_connections)
        .acquire_timeout(std::time::Duration::from_secs(10))
        .connect_lazy_with(options);
    if let Some(pair) = &tls.certificate {
        let renewing = pool.clone();
        pair.on_renewal(move |pem| {
            let options = (*renewing.connect_options()).clone();
            renewing.set_connect_options(with_client_certificate(options, pem));
        });
    }
    pool
}

/// Temporary failures (can't connect, pool exhausted, server restarting) are marked so the
/// worker retries the message instead of quarantining it. So are login failures (28...) and a
/// missing database (3D000): fixing the configuration fixes them, and the messages should wait
/// for that rather than all be quarantined. A TLS refusal is said in words (the server's
/// certificate isn't from a CA we trust, or isn't for its host), and waits too.
fn classify(e: sqlx::Error, host: &str) -> anyhow::Error {
    if let Some((words, fix)) = ductus_store::tls::refusal(&e, host) {
        use ductus_store::tls::Fix;
        let advice = match fix {
            Fix::Ca => ": name its CA in `ca:` (resources.yaml), or install it on this server",
            Fix::Name => ": connect with a name it lists (`ductus doctor` shows them), or `tls: verify-ca`",
            Fix::ClientCertificate => ": is `certificate:` one the server's CA for clients issued?",
            _ => "",
        };
        return anyhow!("{TRANSIENT} database unavailable: TLS: {words}{advice}");
    }
    let transient = match &e {
        sqlx::Error::Io(_) | sqlx::Error::PoolTimedOut | sqlx::Error::PoolClosed | sqlx::Error::Tls(_) => true,
        sqlx::Error::Database(db) => db.code().is_some_and(|c| {
            ["08", "28", "53", "57P"].iter().any(|class| c.starts_with(class))
                || ["40001", "40P01", "3D000"].contains(&&*c)
        }),
        _ => false,
    };
    if transient { anyhow!("{TRANSIENT} database unavailable: {e}") } else { anyhow!("database error: {e}") }
}

macro_rules! bind_json {
    ($query:expr, $params:expr) => {{
        let mut q = $query;
        for p in $params {
            q = match p {
                Value::Null => q.bind(None::<String>),
                Value::Bool(b) => q.bind(b),
                Value::Number(n) => match n.as_i64() {
                    Some(i) => q.bind(i),
                    None => q.bind(n.as_f64()),
                },
                Value::String(s) => q.bind(s),
                other => q.bind(sqlx::types::Json(other)),
            };
        }
        q
    }};
}

// Interface code supplies SQL text with $1, $2... placeholders and passes values separately as
// bound parameters, which is the safe pattern: values never become SQL. sqlx asks for dynamic
// SQL to be marked as reviewed (`AssertSqlSafe`); the SQL here is the interface author's own.

async fn postgres_query(pool: &PgPool, sql: &str, params: Vec<Value>) -> Result<Vec<Value>> {
    // Postgres builds the JSON itself, so every column type converts the same way.
    let wrapped = format!(
        "WITH ductus_q AS ({}) SELECT coalesce(json_agg(ductus_q), '[]'::json) FROM ductus_q",
        sql.trim().trim_end_matches(';')
    );
    let rows: Value = bind_json!(sqlx::query_scalar::<_, Value>(sqlx::AssertSqlSafe(wrapped)), params)
        .fetch_one(pool)
        .await
        .map_err(|e| classify(e, pool.connect_options().get_host()))?;
    match rows {
        Value::Array(rows) => Ok(rows),
        other => Err(anyhow!("unexpected query result: {other}")),
    }
}

async fn postgres_execute(pool: &PgPool, sql: String, params: Vec<Value>) -> Result<u64> {
    let done = bind_json!(sqlx::query(sqlx::AssertSqlSafe(sql)), params)
        .execute(pool)
        .await
        .map_err(|e| classify(e, pool.connect_options().get_host()))?;
    Ok(done.rows_affected())
}

/// Per-thread handle (an `Rc<dyn Services>` lives in each isolate): the shared services plus,
/// on a dedicated interface's threads, that interface's own pools.
#[derive(Clone)]
pub struct EngineServices {
    shared: Arc<SharedServices>,
    own: Pools,
}

impl EngineServices {
    pub(crate) fn new(shared: Arc<SharedServices>, own: Pools) -> Self {
        Self { shared, own }
    }

    /// Which `console` lines from interface code reach the log.
    pub(crate) fn consoles(&self) -> Arc<Consoles> {
        self.shared.consoles.clone()
    }

    /// Where a worker thread registers its isolate's heap watch.
    pub(crate) fn isolates(&self) -> Arc<crate::stats::Isolates> {
        self.shared.isolates()
    }

    /// The answer under `key`, kept or from `ask`; counted for the resource. `ask` is boxed: a query's
    /// future is large, and a debug build copies it at each layer until a thread's 2 MB are gone.
    fn kept(
        &self,
        kind: &'static str,
        name: String,
        key: String,
        keep: Keep,
        ask: futures_util::future::BoxFuture<'static, Result<Answer>>,
    ) -> BoxFuture<String> {
        let keep =
            lookup_cache::Keep { fresh: Duration::from_millis(keep.fresh), stale: Duration::from_millis(keep.stale) };
        let shared = self.shared.clone();
        // Kept already: answered here, without a trip to the engine's runtime.
        if let Some(text) = shared.lookups.fresh(&key, keep) {
            if let Some(stats) = shared.calls.of(kind, &name) {
                crate::stats::add(&stats.kept);
            }
            return Box::pin(std::future::ready(Ok(text.to_string())));
        }
        self.shared.spawn(async move {
            let down = |error: &str| error.contains(ductus_script::TRANSIENT);
            let (text, from) = shared.lookups.get(key.into(), keep, down, || ask).await?;
            if let Some(stats) = shared.calls.of(kind, &name) {
                match from {
                    lookup_cache::From::Source => {}
                    lookup_cache::From::Cache => crate::stats::add(&stats.kept),
                    lookup_cache::From::Stale => stats.used_stale(kind, &name),
                }
            }
            Ok(text.to_string())
        })
    }

    /// The name of the environment the code reads now (an `isolation: process` child loads it).
    pub(crate) fn environment_name(&self) -> String {
        self.shared.environment().name.clone()
    }
}

async fn query(
    shared: Arc<SharedServices>,
    own: Pools,
    resource: String,
    sql: String,
    params: Vec<Value>,
) -> Result<Vec<Value>> {
    let call = async {
        match shared.pool(&own, &resource)? {
            Pool::Postgres(p) => postgres_query(p, &sql, params).await,
            Pool::Sqlserver(p) => p.query(&sql, params).await,
        }
    };
    SharedServices::timed(shared.calls.db(&resource), call).await
}

async fn send(shared: Arc<SharedServices>, request: FetchRequest) -> Result<FetchResponse> {
    let api = request.api.clone();
    let stats = shared.calls.http(api.as_deref());
    // `api()` on its API's client (its own when it names TLS settings); `fetch()` on the
    // guarded one.
    let (client, guard) = match &api {
        Some(a) => (shared.api_http.get(a).unwrap_or(&shared.api_plain), &crate::fetch_guard::Guard::LINK_LOCAL),
        None => (&shared.http, &*shared.fetch_guard),
    };
    let token = api.as_ref().and_then(|a| shared.tokens.get(a));
    SharedServices::timed(stats, async {
        with_token(token, resolve_api(&shared.apis, request)?, |r| http_fetch(client, guard, r)).await
    })
    .await
}

impl Services for EngineServices {
    fn db_query(&self, resource: &str, sql: &str, params: Vec<Value>) -> BoxFuture<Vec<Value>> {
        let (shared, own) = (self.shared.clone(), self.own.clone());
        self.shared.spawn(query(shared, own, resource.to_string(), sql.to_string(), params))
    }

    fn db_kept(&self, resource: &str, sql: &str, params: Vec<Value>, keep: Keep) -> BoxFuture<String> {
        let key = match serde_json::to_string(&("db", resource, sql, &params)) {
            Ok(key) => key,
            Err(e) => return Box::pin(std::future::ready(Err(e.into()))),
        };
        let (shared, own) = (self.shared.clone(), self.own.clone());
        let asked = Box::pin(query(shared, own, resource.to_string(), sql.to_string(), params));
        self.kept(
            "db",
            resource.to_string(),
            key,
            keep,
            Box::pin(async move {
                let rows = asked.await?;
                let says = if rows.is_empty() { Says::Nothing } else { Says::This };
                Ok(Answer { text: serde_json::to_string(&rows)?.into(), says })
            }),
        )
    }

    fn db_execute(&self, resource: &str, sql: &str, params: Vec<Value>) -> BoxFuture<u64> {
        let (shared, own) = (self.shared.clone(), self.own.clone());
        let (resource, sql) = (resource.to_string(), sql.to_string());
        self.shared.spawn(async move {
            let call = async {
                match shared.pool(&own, &resource)? {
                    Pool::Postgres(p) => postgres_execute(p, sql, params).await,
                    Pool::Sqlserver(p) => p.execute(&sql, params).await,
                }
            };
            SharedServices::timed(shared.calls.db(&resource), call).await
        })
    }

    fn fetch(&self, request: FetchRequest) -> BoxFuture<FetchResponse> {
        let Some(keep) = request.keep.filter(|_| request.method.eq_ignore_ascii_case("GET")) else {
            return self.shared.spawn(send(self.shared.clone(), request));
        };
        let key = match serde_json::to_string(&("http", &request.api, &request.url, &request.headers)) {
            Ok(key) => key,
            Err(e) => return Box::pin(std::future::ready(Err(e.into()))),
        };
        let (kind, name) = request.api.clone().map_or(("fetch", "fetch".to_string()), |a| ("api", a));
        let asked = Box::pin(send(self.shared.clone(), request));
        let text = self.kept(
            kind,
            name,
            key,
            keep,
            Box::pin(async move {
                let answer = asked.await?;
                let says = match answer.status {
                    200..300 => Says::This,
                    408 | 429 | 500.. => Says::Trouble,
                    _ => Says::Nothing,
                };
                Ok(Answer { text: serde_json::to_string(&answer)?.into(), says })
            }),
        );
        Box::pin(async move { Ok(serde_json::from_str(&text.await?)?) })
    }

    fn variable(&self, name: &str) -> Option<String> {
        self.shared.environment().variable(name)
    }

    fn secret(&self, name: &str) -> Result<Option<String>> {
        self.shared.environment().secret(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Postgres test database as a resource with a one-connection shared pool.
    fn test_resources() -> Option<Resources> {
        let url = url::Url::parse(&std::env::var("DUCTUS_TEST_DATABASE_URL").ok()?).unwrap();
        let db = DbConnection {
            host: url.host_str()?.into(),
            port: url.port(),
            database: url.path().trim_start_matches('/').into(),
            user: url.username().into(),
            password: url.password().unwrap_or("").into(),
            max_connections: 1,
            tls: None,
            ca: None,
            certificate: None,
            application: None,
            vendor: None,
            owner: None,
            custom: Default::default(),
        };
        Some(Resources { databases: BTreeMap::from([("db".into(), Database::Postgres(db))]), ..Default::default() })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_dedicated_pool_is_not_held_up_by_the_shared_one() {
        let Some(resources) = test_resources() else { return };
        let shared = Arc::new(
            SharedServices::new(Environment::with_variables("dev", &[]), &resources, &Default::default()).unwrap(),
        );
        let config: InterfaceConfig = serde_yaml_ng::from_str(
            "name: x\nsource: { mllp: { port: 1 } }\ndestinations: { files: { file: { dir: o } } }\nisolation: dedicated\ndedicated_pools: { db: 1 }\n",
        )
        .unwrap();
        let busy = EngineServices::new(shared.clone(), Default::default());
        let own = EngineServices::new(shared.clone(), shared.dedicated_pools(&config));
        let one = || vec![serde_json::json!({"one": 1})];
        // Judged by order, not by time: under a parallel test run a query (and above all a pool's
        // first connection) can take longer than any margin chosen here. Both pools connect first.
        assert_eq!(own.db_query("db", "SELECT 1 AS one", vec![]).await.unwrap(), one());
        assert_eq!(busy.db_query("db", "SELECT 1 AS one", vec![]).await.unwrap(), one());

        // Another interface holds the shared pool's only connection for two seconds; the
        // dedicated pool answers meanwhile.
        let mut slow = busy.db_query("db", "SELECT 1 AS slept FROM pg_sleep(2)", vec![]);
        tokio::time::sleep(Duration::from_millis(300)).await;
        tokio::select! {
            biased;
            got = own.db_query("db", "SELECT 1 AS one", vec![]) => assert_eq!(got.unwrap(), one()),
            got = &mut slow => panic!("the dedicated pool waited for the shared one to be free: {got:?}"),
        }

        // The same query through the shared pool waits its turn: it ends after the slow one.
        let ended = async |call: BoxFuture<Vec<Value>>| (call.await.unwrap(), std::time::Instant::now());
        let ((slept, slept_at), (queued, queued_at)) =
            tokio::join!(ended(slow), ended(busy.db_query("db", "SELECT 1 AS one", vec![])));
        assert_eq!((slept, queued), (vec![serde_json::json!({"slept": 1})], one()));
        assert!(queued_at >= slept_at, "the shared pool's next query didn't wait for its only connection");
    }

    /// `db()` over TLS from resources.yaml (a throwaway Postgres with its own CA): verify-full with
    /// the server's CA (`ca:`), refused in words with another CA, a client-certificate login, and a
    /// renewed client certificate presented by the pool's next connection.
    #[tokio::test(flavor = "multi_thread")]
    async fn postgres_resources_connect_over_verified_tls_with_a_renewable_client_certificate() {
        use ductus_core::resources::CertificateEntry;
        use sqlx::Connection;
        let Some(pg) = ductus_store::testing::PgTls::start() else { return };
        let dir = tempfile::tempdir().unwrap();
        let (cert, key) = (dir.path().join("client.pem"), dir.path().join("client.key"));
        std::fs::copy(pg.file("client.pem"), &cert).unwrap();
        std::fs::copy(pg.file("client.key"), &key).unwrap();
        let ca = |file: &str| CertificateEntry { ca_file: Some(pg.dir.join(file)), ..Default::default() };
        let entries = BTreeMap::from([
            ("pg-ca".to_string(), ca("ca.pem")),
            ("other-ca".to_string(), ca("other-ca.pem")),
            (
                "pg-client".to_string(),
                CertificateEntry {
                    certificate_file: Some(cert.clone()),
                    key_file: Some(key.clone()),
                    ..Default::default()
                },
            ),
        ]);
        let certificates = crate::tls::Certificates::load(&entries).unwrap();
        let p = pg.port;
        let resources: Resources = serde_yaml_ng::from_str(&format!(
            "databases:
  ok: {{ postgres: {{ host: 127.0.0.1, port: {p}, database: ductus, user: ductus, password: ductus, ca: pg-ca }} }}
  wrong: {{ postgres: {{ host: 127.0.0.1, port: {p}, database: ductus, user: ductus, password: ductus, ca: other-ca }} }}
  cert: {{ postgres: {{ host: 127.0.0.1, port: {p}, database: ductus, user: ductus_cert, ca: pg-ca, certificate: pg-client }} }}
"
        ))
        .unwrap();
        let shared =
            Arc::new(SharedServices::new(Environment::with_variables("dev", &[]), &resources, &certificates).unwrap());
        let services = EngineServices::new(shared.clone(), Default::default());
        const TLS: &str = "SELECT version, client_serial::text AS serial FROM pg_stat_ssl WHERE pid = pg_backend_pid()";

        let rows = services.db_query("ok", TLS, vec![]).await.unwrap();
        assert_eq!(rows[0]["version"], "TLSv1.3");
        let err = services.db_query("wrong", "SELECT 1", vec![]).await.unwrap_err().to_string();
        assert!(err.starts_with(TRANSIENT), "a refused handshake retries: {err}");
        assert!(err.contains("isn't from a CA this server trusts: name its CA in `ca:`"), "{err}");

        // The client certificate is the login (pg_hba `cert`): no password.
        let before = services.db_query("cert", TLS, vec![]).await.unwrap()[0]["serial"].clone();
        assert!(before.is_string(), "a client certificate was presented: {before}");
        // Renewed from the same CA, written over the files: the next connection presents it.
        let run = |args: &[&str]| {
            assert!(std::process::Command::new("openssl").args(args).output().unwrap().status.success())
        };
        let (new_key, csr, new_cert) =
            (dir.path().join("new.key"), dir.path().join("new.csr"), dir.path().join("new.pem"));
        let path = |p: &std::path::Path| p.to_str().unwrap().to_string();
        run(&[
            "req",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-subj",
            "/CN=ductus_cert",
            "-keyout",
            &path(&new_key),
            "-out",
            &path(&csr),
        ]);
        run(&[
            "x509",
            "-req",
            "-in",
            &path(&csr),
            "-CA",
            &pg.file("ca.pem"),
            "-CAkey",
            &pg.file("ca.key"),
            "-CAcreateserial",
            "-days",
            "30",
            // As pgtls.sh makes it (OpenSSL 3.0 makes a v1 certificate without extensions).
            "-extfile",
            &pg.file("client.ext"),
            "-out",
            &path(&new_cert),
        ]);
        std::fs::rename(&new_cert, &cert).unwrap();
        std::fs::rename(&new_key, &key).unwrap();
        assert_eq!(certificates.reload().await, ["pg-client"]);
        let renewal = certificates.pair("pg-client").unwrap().renewal_error();
        assert_eq!(renewal, None, "the renewed pair loads");
        let Pool::Postgres(pool) = &shared.databases["cert"] else { unreachable!() };
        let mut next = sqlx::PgConnection::connect_with(&pool.connect_options()).await.unwrap();
        let after: Option<String> =
            sqlx::query_scalar("SELECT client_serial::text FROM pg_stat_ssl WHERE pid = pg_backend_pid()")
                .fetch_one(&mut next)
                .await
                .unwrap();
        assert_ne!(Some(before.as_str().unwrap().to_string()), after, "the renewed certificate is presented");
    }

    use crate::fetch_guard::Guard;

    /// `fetch()`'s client with no list.
    fn http_client() -> reqwest::Client {
        fetch_client(&Guard::fetch(None))
    }

    fn request(url: &str, timeout_ms: u64) -> FetchRequest {
        FetchRequest {
            api: None,
            url: url.into(),
            method: "POST".into(),
            headers: BTreeMap::from([("x-token".to_string(), "abc".to_string())]),
            body: Some("hello".into()),
            timeout_ms: Some(timeout_ms),
            keep: None,
        }
    }

    #[tokio::test]
    async fn api_requests_get_the_api_url_headers_and_timeout() {
        let base = server().await;
        let resources: Resources = serde_yaml_ng::from_str(&format!(
            "apis:\n  echo: {{ url: '{base}/', headers: {{ X-Token: from-api, X-Other: kept }}, timeout: 300ms }}\n"
        ))
        .unwrap();
        let client = http_client();
        let mut r = request("/echo", 0);
        r.api = Some("echo".into());
        r.timeout_ms = None;
        let resolved = resolve_api(&resources.apis, r.clone()).unwrap();
        assert_eq!(resolved.url, format!("{base}/echo"));
        assert_eq!(resolved.timeout_ms, Some(300));
        assert_eq!(
            (resolved.headers["x-token"].as_str(), resolved.headers["x-other"].as_str()),
            ("abc", "kept"),
            "the code's header wins"
        );

        r.headers.clear();
        let response =
            http_fetch(&client, &Guard::LINK_LOCAL, resolve_api(&resources.apis, r.clone()).unwrap()).await.unwrap();
        assert_eq!(response.body, "from-api:hello", "the API's header was sent");

        r.url = "/slow".into();
        let err = http_fetch(&client, &Guard::LINK_LOCAL, resolve_api(&resources.apis, r.clone()).unwrap())
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("timed out after 300 ms"), "{err}");

        r.api = Some("nope".into());
        let err = resolve_api(&resources.apis, r).unwrap_err().to_string();
        assert_eq!(err, "no api named `nope` in resources.yaml (defined: echo)");
    }

    /// Calls are counted and timed per resource: a named API's under its name, plain URLs under
    /// `fetch`; failures count as errors, a name resources.yaml doesn't have counts nowhere.
    #[tokio::test(flavor = "multi_thread")]
    async fn calls_are_counted_per_resource() {
        let base = server().await;
        let resources: Resources =
            serde_yaml_ng::from_str(&format!("apis:\n  echo: {{ url: '{base}/', timeout: 300ms }}\n")).unwrap();
        let shared = Arc::new(
            SharedServices::new(Environment::with_variables("dev", &[]), &resources, &Default::default()).unwrap(),
        );
        let services = EngineServices::new(shared.clone(), Default::default());
        let via = |api: Option<&str>, url: &str| FetchRequest {
            api: api.map(Into::into),
            timeout_ms: None,
            ..request(url, 0)
        };

        services.fetch(via(Some("echo"), "/echo")).await.unwrap();
        services.fetch(via(Some("echo"), "/slow")).await.unwrap_err(); // times out
        services.fetch(via(Some("nope"), "/echo")).await.unwrap_err();
        services.fetch(request(&format!("{base}/echo"), 5000)).await.unwrap();

        let calls = shared.calls();
        let echo = calls.http(Some("echo")).unwrap();
        assert_eq!((echo.calls.count(), crate::stats::get(&echo.errors)), (2, 1));
        assert!(echo.calls.quantile(1.0).unwrap() >= Duration::from_millis(300), "the timeout was timed");
        let fetch = calls.http(None).unwrap();
        assert_eq!((fetch.calls.count(), crate::stats::get(&fetch.errors)), (1, 0));
        assert!(calls.http(Some("nope")).is_none());
    }

    /// `cache`: asked once for every interface, counted as kept; nothing found and another question
    /// are asked; emptied by hand, asked again; past its time and the API down, `stale` decides.
    #[tokio::test(flavor = "multi_thread")]
    async fn kept_answers_are_shared_and_an_old_one_needs_saying_so() {
        use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
        let (asked, status) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicU16::new(200)));
        let (a, st) = (asked.clone(), status.clone());
        let app = axum::Router::new().fallback(move || {
            let n = a.fetch_add(1, Ordering::SeqCst) + 1;
            let code = axum::http::StatusCode::from_u16(st.load(Ordering::SeqCst)).unwrap();
            async move { (code, n.to_string()) }
        });
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(tcp, app).await.unwrap() });
        let resources: Resources =
            serde_yaml_ng::from_str(&format!("apis:\n  codes: {{ url: 'http://127.0.0.1:{port}/' }}\n")).unwrap();
        let shared = Arc::new(
            SharedServices::new(Environment::with_variables("dev", &[]), &resources, &Default::default()).unwrap(),
        );
        let (one, two) = (
            EngineServices::new(shared.clone(), Default::default()),
            EngineServices::new(shared.clone(), Default::default()),
        );
        let get = |url: &str, fresh: u64, stale: u64| FetchRequest {
            api: Some("codes".into()),
            method: "GET".into(),
            keep: Some(Keep { fresh, stale }),
            ..request(url, 5000)
        };
        let hour = 3_600_000;
        assert_eq!(one.fetch(get("/a", hour, 0)).await.unwrap().body, "1");
        assert_eq!(two.fetch(get("/a", hour, 0)).await.unwrap().body, "1", "another interface's answer");
        assert_eq!(two.fetch(get("/b", hour, 0)).await.unwrap().body, "2", "another question");
        let calls = shared.calls();
        let codes = calls.http(Some("codes")).unwrap();
        assert_eq!((codes.calls.count(), crate::stats::get(&codes.kept)), (2, 1));

        // The API is down. Past its time (0 ms), only `stale` lets the old answer be used.
        status.store(503, Ordering::SeqCst);
        assert_eq!(one.fetch(get("/a", 0, 0)).await.unwrap().status, 503);
        let old = one.fetch(get("/a", 0, hour)).await.unwrap();
        assert_eq!((old.status, old.body.as_str()), (200, "1"));
        assert_eq!(crate::stats::get(&codes.stale), 1);

        // A 404 says it's gone: not kept, and neither is what was there.
        status.store(404, Ordering::SeqCst);
        assert_eq!(one.fetch(get("/a", 0, hour)).await.unwrap().status, 404);
        status.store(200, Ordering::SeqCst);
        let before = asked.load(Ordering::SeqCst);
        one.fetch(get("/a", hour, 0)).await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), before + 1);

        assert_eq!(shared.lookups().clear().answers, 2);
        one.fetch(get("/a", hour, 0)).await.unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), before + 2);
    }

    /// Rows come back as the query gave them, no rows aren't kept, and other parameters ask again.
    #[tokio::test(flavor = "multi_thread")]
    async fn kept_rows_are_the_querys_and_no_rows_are_asked_again() {
        let Some(resources) = test_resources() else { return };
        let shared = Arc::new(
            SharedServices::new(Environment::with_variables("dev", &[]), &resources, &Default::default()).unwrap(),
        );
        let services = EngineServices::new(shared.clone(), Default::default());
        let hour = Keep { fresh: 3_600_000, stale: 0 };
        let sql = "SELECT $1::int AS n, clock_timestamp()::text AS at WHERE $1::int > 0";
        let ask = |n: i32| services.db_kept("db", sql, vec![serde_json::json!(n)], hour);
        let first = ask(1).await.unwrap();
        assert!(first.starts_with(r#"[{"#), "{first}");
        assert_eq!(ask(1).await.unwrap(), first);
        assert_ne!(ask(2).await.unwrap(), first);
        assert_eq!(ask(0).await.unwrap(), "[]");
        assert_eq!(ask(0).await.unwrap(), "[]");
        let calls = shared.calls();
        let db = calls.db("db").unwrap();
        assert_eq!((db.calls.count(), crate::stats::get(&db.kept)), (4, 1));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn api_calls_trust_the_api_s_ca_and_present_its_client_certificate() {
        use crate::tls::testing::{ca, receiver_and_client, receiving};
        let (server_ca, client_ca) = (ca("API's CA"), ca("clients' CA"));
        let certificates = receiver_and_client(&server_ca, &client_ca);
        let app = axum::Router::new().route("/patients/1", axum::routing::get(|| async { "Ada" }));
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = tcp.local_addr().unwrap().port();
        let tls = certificates.server(&receiving(true), &[b"http/1.1"]).unwrap();
        let listener = crate::tls::Listener::new(tcp, Some(tls), "test", None).unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let resources: Resources = serde_yaml_ng::from_str(&format!(
            "apis:\n  empi: {{ url: 'https://localhost:{port}/', ca: server-ca, certificate: client }}\n  empi-no-client: {{ url: 'https://localhost:{port}/', ca: server-ca }}\n  empi-platform: {{ url: 'https://localhost:{port}/' }}\n"
        ))
        .unwrap();
        let shared =
            Arc::new(SharedServices::new(Environment::with_variables("dev", &[]), &resources, &certificates).unwrap());
        let services = EngineServices::new(shared, Default::default());
        let get = |api: &str| FetchRequest {
            api: Some(api.into()),
            url: "/patients/1".into(),
            method: "GET".into(),
            headers: BTreeMap::new(),
            body: None,
            timeout_ms: Some(5000),
            keep: None,
        };
        let r = services.fetch(get("empi")).await.unwrap();
        assert_eq!((r.status, r.body.as_str()), (200, "Ada"));
        for refused in ["empi-no-client", "empi-platform"] {
            let err = services.fetch(get(refused)).await.unwrap_err().to_string();
            assert!(err.starts_with(TRANSIENT), "{refused}: a refused handshake retries: {err}");
        }
    }

    /// A local HTTP server: /echo answers with what it got, /slow takes 2 s, /big is 17 MB.
    async fn server() -> String {
        use axum::routing::{get, post};
        let app = axum::Router::new()
            .route(
                "/echo",
                post(|headers: axum::http::HeaderMap, body: String| async move {
                    let token = headers.get("x-token").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
                    let seen =
                        axum::response::AppendHeaders([("x-seen", token.clone()), ("x-seen", "twice".to_string())]);
                    (seen, format!("{token}:{body}"))
                }),
            )
            .route("/slow", post(|| async { tokio::time::sleep(Duration::from_secs(2)).await }))
            // A redirect (307: the method and body kept) to the URL in `to`.
            .route(
                "/to",
                axum::routing::any(|q: axum::extract::Query<HashMap<String, String>>| async move {
                    axum::response::Redirect::temporary(&q["to"])
                }),
            )
            .route("/big", get(|| async { "x".repeat(MAX_RESPONSE + 1) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        format!("http://{address}")
    }

    #[tokio::test]
    async fn sends_requests_and_returns_any_status() {
        let base = server().await;
        let client = http_client();
        let r = http_fetch(&client, &Guard::LINK_LOCAL, request(&format!("{base}/echo?q=1"), 5000)).await.unwrap();
        assert_eq!((r.status, r.body.as_str()), (200, "abc:hello"));
        assert_eq!(r.headers["x-seen"], "abc, twice");

        // A status is never an error here: the SDK decides what to retry.
        let r = http_fetch(&client, &Guard::LINK_LOCAL, request(&format!("{base}/missing"), 5000)).await.unwrap();
        assert_eq!(r.status, 404);
    }

    #[tokio::test]
    async fn network_failures_are_temporary_and_never_show_the_query() {
        let base = server().await;
        let client = http_client();
        let err = http_fetch(&client, &Guard::LINK_LOCAL, request(&format!("{base}/slow?api_key=SECRET"), 200))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.starts_with(TRANSIENT) && err.contains("/slow failed: timed out after 200 ms"), "{err}");
        assert!(!err.contains("SECRET"), "{err}");

        let err = http_fetch(&client, &Guard::LINK_LOCAL, request("http://127.0.0.1:1/x?api_key=SECRET", 5000))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.starts_with(TRANSIENT) && err.contains("POST http://127.0.0.1:1/x failed"), "{err}");
        assert!(!err.contains("SECRET"), "{err}");

        let mut big = request(&format!("{base}/big"), 5000);
        big.method = "GET".into();
        let err = http_fetch(&client, &Guard::LINK_LOCAL, big).await.unwrap_err().to_string();
        assert!(!err.contains(TRANSIENT) && err.contains("larger than 16 MB"), "{err}");

        let err =
            http_fetch(&client, &Guard::LINK_LOCAL, request("file:///etc/passwd", 5000)).await.unwrap_err().to_string();
        assert!(err.contains("only http and https"), "{err}");
    }

    /// F13: an `api()`'s redirect to another origin isn't followed, so its headers (a token)
    /// never reach it: the code gets the 307. A `fetch()`'s is followed, as before.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_api_s_headers_never_follow_a_redirect_to_another_origin() {
        let (base, elsewhere) = (server().await, server().await);
        let resources: Resources = serde_yaml_ng::from_str(&format!(
            "apis:\n  echo: {{ url: '{base}/', headers: {{ X-Token: api-secret }} }}\n"
        ))
        .unwrap();
        let shared = Arc::new(
            SharedServices::new(Environment::with_variables("dev", &[]), &resources, &Default::default()).unwrap(),
        );
        let services = EngineServices::new(shared, Default::default());
        let away = format!("/to?to={elsewhere}/echo");
        let mut via_api = request(&away, 5000);
        (via_api.api, via_api.headers) = (Some("echo".into()), BTreeMap::new());
        let r = services.fetch(via_api).await.unwrap();
        assert_eq!(r.status, 307, "not followed: {}", r.body);
        assert!(!r.body.contains("api-secret"));

        // On its own origin it's followed.
        let mut home = request(&format!("/to?to={base}/echo"), 5000);
        (home.api, home.headers) = (Some("echo".into()), BTreeMap::new());
        assert_eq!(services.fetch(home).await.unwrap().body, "api-secret:hello");

        let r = services.fetch(request(&format!("{base}{away}"), 5000)).await.unwrap();
        assert_eq!((r.status, r.body.as_str()), (200, "abc:hello"), "fetch() follows it");
    }

    /// Link-local addresses are refused always; with `fetch.allow`, what it doesn't list, a
    /// redirect included. Each is permanent (the message is quarantined with why), not retried.
    #[tokio::test(flavor = "multi_thread")]
    async fn fetch_reaches_only_what_it_may() {
        let base = server().await;
        let open =
            SharedServices::new(Environment::with_variables("dev", &[]), &Resources::default(), &Default::default())
                .unwrap();
        let services = EngineServices::new(Arc::new(open), Default::default());
        let err = services.fetch(request("http://169.254.169.254/latest/meta-data/", 2000)).await.unwrap_err();
        assert!(!err.to_string().starts_with(TRANSIENT) && err.to_string().contains("link-local"), "{err}");

        // Only `localhost` by name: the same server by its address isn't on the list.
        let by_name = base.replace("127.0.0.1", "localhost");
        let entries = vec!["localhost".to_string()];
        let listed =
            SharedServices::new(Environment::with_variables("dev", &[]), &Resources::default(), &Default::default())
                .unwrap()
                .fetch_allow(Some(ductus_core::allow::Destinations::parse(&entries).unwrap()));
        let services = EngineServices::new(Arc::new(listed), Default::default());
        assert_eq!(services.fetch(request(&format!("{by_name}/echo"), 5000)).await.unwrap().status, 200, "listed");
        let err = services.fetch(request(&format!("{base}/echo"), 5000)).await.unwrap_err().to_string();
        assert!(!err.starts_with(TRANSIENT) && err.contains("`127.0.0.1` isn't on `fetch.allow`"), "{err}");
        let err = services.fetch(request(&format!("{by_name}/to?to={base}/echo"), 5000)).await.unwrap_err().to_string();
        assert!(!err.starts_with(TRANSIENT) && err.contains("redirected to 127.0.0.1"), "{err}");
    }
}
