//! The Assets page (1.4.1): every shared thing (resources.yaml's entries and shared code) with
//! what uses it, what those feed, the messages a day behind it and when its certificate ends.
//! Worked out when asked, from the running configuration, what the code names (kept until the
//! next deploy) and the counts the engine keeps as it stores: no table and no background work.

use super::storage::average;
use super::{ApiError, ApiResult, Caller, Eng, Shared};
use crate::certificates::Side;
use axum::Json;
use axum::extract::Query;
use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use ductus_core::InterfaceConfig;
use ductus_core::assets::{self, Asset, AssetKind};
use ductus_core::resources::Kind;
use ductus_store::{MessageDay, Role};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new().routes(routes!(list)).routes(routes!(detail))
}

/// The whole days a rate is averaged over.
const RATE_DAYS: i64 = 7;

#[derive(Serialize, ToSchema)]
pub struct AssetInfo {
    /// `database`, `api`, `sftp`, `ldap`, `certificate`, `pgp`, or `code` (a shared file).
    kind: String,
    /// Its name in resources.yaml, or the shared file's path in the project (`lib/codes.ts`).
    name: String,
    application: Option<String>,
    vendor: Option<String>,
    /// Its own `owner:` (shared code has none).
    owner: Option<String>,
    /// The hosts and ports it connects to.
    endpoints: Vec<String>,
    /// How many interfaces use it.
    interfaces: usize,
    /// How many more those feed through routes.
    feeds: usize,
    /// What in ductus.yaml uses it: `people sign in with it (auth.ldap)`.
    engine: Vec<String>,
    /// Nothing found uses it: no interface, and nothing in ductus.yaml. A name worked out in code
    /// (`db(name)`) can't be seen.
    unused: bool,
    /// Shared code something uses: how many of its exports nothing does.
    unused_exports: usize,
    /// Messages a day its interfaces receive: the average of the last 7 whole days, each interface
    /// counted once. An HTTP interface that answers directly (`respond`) stores none and counts none.
    messages_per_day: f64,
    /// The earliest expiry the engine knows of: of the certificate or key itself, or of the
    /// certificate its server presents, as last checked.
    expires: Option<DateTime<Utc>>,
}

/// One page of the project's shared things.
#[derive(Serialize, ToSchema)]
pub struct AssetPage {
    /// By kind, then name.
    assets: Vec<AssetInfo>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many match the filters, on every page.
    matched: usize,
    /// Every asset.
    total: usize,
    /// How many of all of them nothing uses.
    unused: usize,
    /// How many there are of each kind, those with any.
    kinds: BTreeMap<String, usize>,
}

/// Which assets `GET /assets` lists, besides `q`.
#[derive(Deserialize, IntoParams, Default)]
#[into_params(parameter_in = Query)]
pub struct AssetsParams {
    /// Only one kind: `database`, `api`, `sftp`, `ldap`, `certificate`, `pgp` or `code`.
    kind: Option<String>,
    /// Only those nothing uses.
    unused: Option<bool>,
}

/// The asset `GET /assets/detail` shows.
#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct AssetParams {
    /// `database`, `api`, `sftp`, `ldap`, `certificate`, `pgp` or `code`.
    kind: String,
    /// Its name in resources.yaml, or a shared file's path (`lib/codes.ts`).
    name: String,
}

#[derive(Serialize, ToSchema)]
pub struct AssetInterface {
    interface: String,
    /// Who to ask about it here: the interface's owner, and a destination's own where that is what
    /// uses the asset.
    owners: Vec<String>,
    /// How it uses it (`source`, `destination lab`, `code (lib/patients.ts:12)`); for one that is
    /// only fed by those that do, the route to it (`adt → billing`).
    how: Vec<String>,
    /// It doesn't use the asset itself: interfaces that do feed it through routes.
    fed: bool,
    messages_per_day: f64,
    /// The code version it runs (12 hex digits), once the start's deployment is recorded.
    version: Option<String>,
}

/// Something a shared file exports: a function, constant or class (types aren't listed).
#[derive(Serialize, ToSchema)]
pub struct AssetExport {
    name: String,
    /// Where it's declared in the file.
    line: u32,
    /// Its parameters and result, or its type, as the code writes them: `(code: string): string`.
    /// Absent where nothing is written, and for a viewer: a line of code takes an operator or an admin.
    shape: Option<String>,
    /// What its `@deprecated` comment says to use instead; empty when it says nothing more.
    deprecated: Option<String>,
    /// How many interfaces' code imports it, their own or a shared file they load.
    interfaces: usize,
    /// The first 10 of them by name; searching `interfaces` for the export's name finds them all.
    used_by: Vec<String>,
    /// The first 10 files that import it and that no interface loads: its tests, unused code.
    others: Vec<String>,
    /// The rest of its own file uses it.
    inside: bool,
    /// No interface's code imports it, and its own file doesn't use it.
    unused: bool,
}

#[derive(Serialize, ToSchema)]
pub struct AssetOwner {
    /// As written in `owner:`.
    owner: String,
    /// How many of the interfaces that use the asset are theirs, or have a destination of theirs
    /// that uses it.
    interfaces: usize,
}

/// One asset, what uses it and what those feed.
#[derive(Serialize, ToSchema)]
pub struct AssetDetail {
    asset: AssetInfo,
    /// A page of them: those that use it by name, then those only fed by them, nearest first.
    interfaces: Vec<AssetInterface>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many match `q`, on every page.
    matched: usize,
    /// Every interface that uses it or is fed by one that does.
    total: usize,
    /// Who to tell: the owners of the interfaces that use it, the most first (the first 100).
    owners: Vec<AssetOwner>,
    /// Interfaces that use it and name no owner.
    unowned: usize,
    /// Shared code: the first 12 hex digits of the SHA-256 of the file's text as the interfaces run
    /// it (more than one when they run different texts).
    versions: Vec<String>,
    /// Shared code: what it exports and who imports each, in the file's order (the first 200).
    exports: Vec<AssetExport>,
    /// How many it exports in all.
    exports_total: usize,
}

/// The most of a file's exports listed, and of the interfaces and files named for each.
const EXPORTS_LISTED: usize = 200;
const NAMED: usize = 10;

fn export(e: &assets::Export, reads_code: bool) -> AssetExport {
    AssetExport {
        name: e.name.clone(),
        line: e.line,
        shape: e.shape.clone().filter(|_| reads_code),
        deprecated: e.deprecated.clone(),
        interfaces: e.users.len(),
        used_by: e.users.iter().take(NAMED).cloned().collect(),
        others: e.others.iter().take(NAMED).cloned().collect(),
        inside: e.inside,
        unused: e.is_unused(),
    }
}

/// The most owners listed.
const OWNERS_LISTED: usize = 100;

/// What both operations read once.
struct Read {
    all: Vec<Asset>,
    rates: HashMap<String, f64>,
    expiries: Vec<Expiry>,
}

/// When a certificate or key ends, and whose it is.
struct Expiry {
    resource: String,
    /// The server that presents it (`hie.example.org:7443`); None for our own.
    server: Option<String>,
    ends: DateTime<Utc>,
}

impl Expiry {
    /// A name may repeat across kinds: a server's certificate is the entry's that connects to it.
    fn is_of(&self, a: &Asset) -> bool {
        let ours = matches!(a.kind, AssetKind::Resource(Kind::Certificate | Kind::Pgp));
        self.resource == a.name
            && match &self.server {
                None => ours,
                Some(server) => !ours && a.endpoints.iter().any(|e| e.contains(server.as_str())),
            }
    }
}

async fn read(engine: &Eng) -> Result<Read, ApiError> {
    let interfaces = engine.interfaces();
    let code = engine.code().await?;
    let all = {
        let configs: Vec<&InterfaceConfig> = interfaces.iter().map(|i| &*i.config).collect();
        assets::assets(configs, &engine.resources, &code.assets, &engine.uses)
    };
    let today = Utc::now().date_naive();
    let since: Option<NaiveDate> = engine.store.first_counted_day().await?;
    let counted = engine.store.message_days(today - TimeDelta::days(RATE_DAYS), None).await?;
    let mut by_interface: HashMap<&str, Vec<&MessageDay>> = HashMap::new();
    for d in &counted {
        by_interface.entry(&d.interface).or_default().push(d);
    }
    let rates = by_interface
        .into_iter()
        .map(|(name, days)| (name.to_string(), average(&days, today, since, RATE_DAYS).messages))
        .collect();
    let mut expiries = Vec::new();
    let seen = engine.store.certificates().await?;
    let now = Utc::now();
    for t in engine.certificates().iter() {
        let ours = crate::certificates::our_row(t, &engine.tls, now);
        let row = ours.as_ref().or_else(|| {
            seen.iter().find(|c| c.resource == t.resource && c.host == t.host && c.port == i32::from(t.port))
        });
        if let Some(ends) = row.and_then(|r| r.chain_min_not_after) {
            let server = (t.side == Side::Remote).then(|| format!("{}:{}", t.host, t.port));
            expiries.push(Expiry { resource: t.resource.clone(), server, ends });
        }
    }
    Ok(Read { all, rates, expiries })
}

impl Read {
    fn rate(&self, interface: &str) -> f64 {
        self.rates.get(interface).copied().unwrap_or(0.0)
    }

    fn info(&self, a: &Asset) -> AssetInfo {
        let users = a.users();
        let expires = self.expiries.iter().filter(|e| e.is_of(a)).map(|e| e.ends).min();
        AssetInfo {
            kind: a.kind.slug().into(),
            name: a.name.clone(),
            application: a.system.application.clone(),
            vendor: a.system.vendor.clone(),
            owner: (!a.owner.is_empty()).then(|| a.owner.clone()),
            endpoints: a.endpoints.clone(),
            interfaces: users.len(),
            feeds: a.fed.len(),
            engine: a.engine.clone(),
            unused: a.is_unused(),
            unused_exports: a.unused_exports().count(),
            messages_per_day: users.iter().map(|u| self.rate(u)).sum(),
            expires,
        }
    }
}

fn kind_of(text: &str) -> Result<AssetKind, ApiError> {
    AssetKind::parse(text).ok_or_else(|| {
        let known = AssetKind::ALL.map(AssetKind::slug).join(", ");
        ApiError::bad_request(format!("`kind` is one of {known} (got `{text}`)"))
    })
}

/// Everything interfaces share, a page at a time: resources.yaml's databases, APIs, SFTP servers,
/// directories, certificates and keys, and shared code, each with how many interfaces use it, who
/// owns it, and how many messages a day pass through those that do. `q` searches the kind, name,
/// application, vendor, owner and hosts. `GET /assets/detail` says which interfaces.
#[utoipa::path(
    get, path = "/assets", tag = "reports", operation_id = "list_assets", params(super::page::Search, AssetsParams),
    responses((status = 200, body = AssetPage), (status = 400, body = super::ErrorBody))
)]
async fn list(
    engine: Eng,
    _caller: Caller,
    Query(search): Query<super::page::Search>,
    Query(filter): Query<AssetsParams>,
) -> ApiResult<AssetPage> {
    let kind = filter.kind.as_deref().filter(|k| !k.is_empty()).map(kind_of).transpose()?;
    let read = read(&engine).await?;
    let total = read.all.len();
    let unused = read.all.iter().filter(|a| a.is_unused()).count();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for a in &read.all {
        *kinds.entry(a.kind.slug().into()).or_default() += 1;
    }
    // Numbered in the report's order: the number is the key.
    let wanted: Vec<(usize, AssetInfo)> = read
        .all
        .iter()
        .filter(|a| kind.is_none_or(|k| a.kind == k) && (!filter.unused.unwrap_or(false) || a.is_unused()))
        .map(|a| read.info(a))
        .enumerate()
        .collect();
    let (page, next_before, matched) = search.page(
        wanted,
        |(n, _)| super::page::ascending(*n as u64),
        |(_, a)| {
            let mut fields = vec![a.kind.as_str(), &a.name];
            fields.extend([&a.application, &a.vendor, &a.owner].into_iter().filter_map(|f| f.as_deref()));
            fields.extend(a.endpoints.iter().map(String::as_str));
            fields
        },
    );
    let assets = page.into_iter().map(|(_, a)| a).collect();
    Ok(Json(AssetPage { assets, next_before, matched, total, unused, kinds }))
}

/// One shared thing: every interface that uses it and how, those they feed through routes, who
/// owns them, and the messages a day behind each: what to know before changing it or taking it
/// down. A page of interfaces at a time; `q` searches their names, owners and how.
#[utoipa::path(
    get, path = "/assets/detail", tag = "reports", operation_id = "get_asset",
    params(AssetParams, super::page::Search),
    responses((status = 200, body = AssetDetail), (status = 400, body = super::ErrorBody), (status = 404, body = super::ErrorBody))
)]
async fn detail(
    engine: Eng,
    caller: Caller,
    Query(asked): Query<AssetParams>,
    Query(search): Query<super::page::Search>,
) -> ApiResult<AssetDetail> {
    let kind = kind_of(&asked.kind)?;
    let read = read(&engine).await?;
    let Some(a) = read.all.iter().find(|a| a.kind == kind && a.name == asked.name) else {
        return Err(ApiError::not_found(format!("no {} named `{}` in this project", kind.label(), asked.name)));
    };
    let running = engine.deployment();
    let version = |interface: &str| running.as_ref().and_then(|d| d.interfaces.get(interface)).map(|r| &r.version);

    let mut interfaces: Vec<AssetInterface> = Vec::new();
    let mut owned: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut unowned: BTreeSet<&str> = a.users();
    for u in &a.uses {
        if !u.owner.is_empty() {
            owned.entry(&u.owner).or_default().insert(&u.interface);
            unowned.remove(u.interface.as_str());
        }
        let row = match interfaces.iter_mut().position(|i| i.interface == u.interface) {
            Some(n) => &mut interfaces[n],
            None => {
                interfaces.push(AssetInterface {
                    interface: u.interface.clone(),
                    owners: Vec::new(),
                    how: Vec::new(),
                    fed: false,
                    messages_per_day: read.rate(&u.interface),
                    version: version(&u.interface).map(|v| crate::code::short(v)),
                });
                interfaces.last_mut().expect("just pushed")
            }
        };
        row.how.push(u.how.clone());
        if !u.owner.is_empty() && !row.owners.contains(&u.owner) {
            row.owners.push(u.owner.clone());
        }
    }
    interfaces.extend(a.fed.iter().map(|f| AssetInterface {
        interface: f.interface.clone(),
        owners: (!f.owner.is_empty()).then(|| f.owner.clone()).into_iter().collect(),
        how: vec![f.path.clone()],
        fed: true,
        messages_per_day: read.rate(&f.interface),
        version: version(&f.interface).map(|v| crate::code::short(v)),
    }));

    let versions = match kind {
        AssetKind::Code => {
            let hashes: Vec<Vec<u8>> = a.users().iter().filter_map(|u| version(u).cloned()).collect();
            let files = engine.store.versions_by_hash(&hashes).await?;
            let texts: BTreeSet<String> = files
                .values()
                .flat_map(|v| &v.files)
                .filter(|(path, _)| *path == a.name)
                .map(|(_, hash)| hash.chars().take(crate::code::SHOWN).collect())
                .collect();
            texts.into_iter().collect()
        }
        AssetKind::Resource(_) => Vec::new(),
    };
    let mut owners: Vec<AssetOwner> =
        owned.into_iter().map(|(o, i)| AssetOwner { owner: o.to_string(), interfaces: i.len() }).collect();
    owners.sort_by(|a, b| b.interfaces.cmp(&a.interfaces).then_with(|| a.owner.cmp(&b.owner)));
    owners.truncate(OWNERS_LISTED);

    let reads_code = caller.who.role >= Role::Operator;
    let total = interfaces.len();
    let (page, next_before, matched) = search.page(
        interfaces.into_iter().enumerate().collect(),
        |(n, _)| super::page::ascending(*n as u64),
        |(_, i)| {
            let mut fields = vec![i.interface.as_str()];
            fields.extend(i.owners.iter().chain(&i.how).map(String::as_str));
            fields
        },
    );
    Ok(Json(AssetDetail {
        asset: read.info(a),
        interfaces: page.into_iter().map(|(_, i)| i).collect(),
        next_before,
        matched,
        total,
        owners,
        unowned: unowned.len(),
        versions,
        exports: a.exports.iter().take(EXPORTS_LISTED).map(|e| export(e, reads_code)).collect(),
        exports_total: a.exports.len(),
    }))
}
