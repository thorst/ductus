//! The reports the CLI prints, as data: `impact`, `owners`, `ports` and `doctor`, for the
//! interfaces this engine runs.

use super::{ApiError, ApiResult, Caller, Eng, Shared};
use crate::doctor::{Mode, Report};
use axum::Json;
use axum::extract::Query;
use ductus_core::InterfaceConfig;
use ductus_core::about::HostQuery;
use ductus_core::impact::{self, Query as ImpactQuery};
use ductus_store::Role;
use serde::{Deserialize, Serialize};
use std::time::Duration;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new()
        .routes(routes!(impact_report))
        .routes(routes!(ports))
        .routes(routes!(outbound_ports))
        .routes(routes!(owners))
        .routes(routes!(owner_people))
        .routes(routes!(reassign_preview))
        .routes(routes!(doctor_report))
        .routes(routes!(docs_report))
}

#[derive(Serialize, ToSchema)]
pub struct ListeningPort {
    port: u16,
    host: String,
    /// `MLLP`, `MLLP over TLS`, `HTTP` or `HTTPS`.
    protocol: String,
    /// The interface, or `(engine REST API)`.
    interface: String,
    /// HTTP only: `GET /patients/{mrn} (respond)`.
    route: Option<String>,
    /// `none`, or what it presents and asks for (`presents ductus-mllp, clients need a
    /// certificate from hospital-ca`).
    tls: String,
    /// Who may connect: the `allow:` list (`10.1.20.0/24, epic-bridge01`), or `anyone`.
    allow: String,
    /// With a list: each host name's addresses now, and the connections refused since start.
    allow_detail: Option<super::status::SourceAllow>,
}

#[derive(Serialize, ToSchema)]
pub struct OutboundPort {
    host: String,
    port: u16,
    /// `MLLP`, `MLLP over TLS`, `HTTP`, `HTTPS`, `SFTP`, `LDAP`, `LDAPS`, `Postgres`, `SQL Server`, `SQL Browser (UDP)`.
    protocol: String,
    /// The interface (`adt → lab`), or `resources.yaml: <name>`.
    used_by: String,
    /// For MLLP, HTTP and directories: `none`, `TLS` (the platform's trusted certificates), or
    /// TLS with what it trusts and presents (`TLS: hie-ca trusted, client certificate
    /// ductus-client`). Empty for SFTP (SSH) and databases.
    tls: String,
}

/// One page of what the engine listens on.
#[derive(Serialize, ToSchema)]
pub struct ListeningPage {
    /// By port (the API among its interfaces).
    listening: Vec<ListeningPort>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many match `q`, on every page.
    matched: usize,
    /// Every listener.
    total: usize,
}

/// One page of what the engine connects to.
#[derive(Serialize, ToSchema)]
pub struct OutboundPage {
    /// The engine's own database first, then by host: what a firewall request lists.
    connects_to: Vec<OutboundPort>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many match `q`, on every page.
    matched: usize,
    /// Every connection.
    total: usize,
}

/// What the engine listens on (its interfaces and the API), with TLS and who may connect, by
/// port, a page at a time: the first half of `ductus ports` (`/ports/outbound` is the other).
/// `q` searches the port, host, protocol, interface and route.
#[utoipa::path(
    get, path = "/ports", operation_id = "list_ports", tag = "reports", params(super::page::Search),
    responses((status = 200, body = ListeningPage))
)]
async fn ports(engine: Eng, _caller: Caller, Query(search): Query<super::page::Search>) -> ApiResult<ListeningPage> {
    let interfaces = engine.interfaces();
    use ductus_core::ports;
    let configs = interfaces.iter().map(|i| &*i.config);
    let mut listening = ports::listeners(configs);
    if let Some(api) = &engine.api {
        listening.push(ports::api_listener(&api.host, api.port, api.tls.as_ref(), api.allow.as_ref()));
        listening.sort();
    }
    // Each listener's list as configured (the row only has its text).
    let list = |port: u16, interface: &str| match engine.interface(interface) {
        Some(i) => i.config.source.allow().cloned(),
        None => engine.api.as_ref().filter(|a| a.port == port).and_then(|a| a.allow.clone()),
    };
    let listening: Vec<ListeningPort> = listening
        .into_iter()
        .map(|l| ListeningPort {
            allow_detail: list(l.port, &l.interface).map(|a| super::status::SourceAllow::on_port(&a, Some(l.port))),
            port: l.port,
            host: l.host,
            protocol: l.protocol.into(),
            interface: l.interface,
            route: l.route,
            tls: l.tls,
            allow: l.allow,
        })
        .collect();
    let total = listening.len();
    // Numbered in the report's order (by port: the number is the key), with the port as text to
    // search (`6661`).
    let numbered: Vec<(usize, ListeningPort, String)> = listening
        .into_iter()
        .enumerate()
        .map(|(n, l)| {
            let port = l.port.to_string();
            (n, l, port)
        })
        .collect();
    let (page, next_before, matched) = search.page(
        numbered,
        |(n, _, _)| super::page::ascending(*n as u64),
        |(_, l, port)| {
            let mut fields = vec![port.as_str(), &l.host, &l.protocol, &l.interface, &l.tls, &l.allow];
            fields.extend(l.route.as_deref());
            fields
        },
    );
    let listening = page.into_iter().map(|(_, l, _)| l).collect();
    Ok(Json(ListeningPage { listening, next_before, matched, total }))
}

/// What the engine connects to (destinations and resources.yaml, its own database first), with
/// TLS, by host, a page at a time: the second half of `ductus ports`. `q` searches the host,
/// port, protocol and what uses it.
#[utoipa::path(
    get, path = "/ports/outbound", tag = "reports", operation_id = "list_outbound_ports", params(super::page::Search),
    responses((status = 200, body = OutboundPage))
)]
async fn outbound_ports(
    engine: Eng,
    _caller: Caller,
    Query(search): Query<super::page::Search>,
) -> ApiResult<OutboundPage> {
    let interfaces = engine.interfaces();
    use ductus_core::ports;
    let configs = interfaces.iter().map(|i| &*i.config);
    // The engine's own database first: the one connection every engine makes.
    // Numbered in the report's order (the number is the key), with the port as text to search.
    let all: Vec<(usize, OutboundPort, String)> = ports::engine_database(&engine.database_url)
        .into_iter()
        .chain(ports::outbound(configs, &engine.resources))
        .enumerate()
        .map(|(n, o)| {
            let port = o.port.to_string();
            let o = OutboundPort {
                host: o.host,
                port: o.port,
                protocol: o.protocol.into(),
                used_by: o.used_by,
                tls: o.tls,
            };
            (n, o, port)
        })
        .collect();
    let total = all.len();
    let (page, next_before, matched) = search.page(
        all,
        |(n, _, _)| super::page::ascending(*n as u64),
        |(_, o, port)| vec![o.host.as_str(), port, &o.protocol, &o.used_by, &o.tls],
    );
    let connects_to = page.into_iter().map(|(_, o, _)| o).collect();
    Ok(Json(OutboundPage { connects_to, next_before, matched, total }))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ImpactParams {
    /// e.g. `Epic Systems` (ignores case).
    vendor: Option<String>,
    /// e.g. `Sunquest Lab` (ignores case).
    application: Option<String>,
    /// An address, subnet (`10.20.30.0/24`) or host name.
    host: Option<String>,
    /// Look host names up in DNS (from the engine's server), so names and addresses match.
    #[serde(default)]
    resolve: bool,
}

#[derive(Serialize, ToSchema)]
pub struct ImpactHit {
    interface: String,
    owner: Option<String>,
    /// `source`, `destination lab`, `database patient_db`, `api empi`.
    role: String,
    /// Why it matched.
    reason: String,
    /// Hosts and ports, listening ports, folders to look at.
    endpoints: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ImpactReport {
    /// What was looked for, e.g. `vendor "Epic Systems"`.
    query: String,
    /// Interfaces affected, of `interfaces`.
    affected: usize,
    interfaces: usize,
    /// A page of the hits, by interface (each interface's together, in the report's order).
    hits: Vec<ImpactHit>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many hits match `q`, on every page.
    matched: usize,
    /// Every hit.
    total: usize,
    /// With no hits for a vendor or application: the names that are known.
    known: Vec<String>,
    /// Interfaces that don't name every system they connect (they may be missing here): the
    /// first 100, by name.
    incomplete: Vec<String>,
    /// How many there are in all.
    incomplete_count: usize,
}

/// The most interfaces `incomplete` names (its count says how many there are).
const INCOMPLETE_LISTED: usize = 100;

/// Which interfaces a vendor, application or host touches, how, and who owns them (for a
/// vendor breach or a VPN/IP change), a page of hits at a time with counts over all of them.
/// Exactly one of `vendor`, `application`, `host`; `q` then searches the hits (interface, owner,
/// role, reason).
#[utoipa::path(
    get, path = "/impact", operation_id = "get_impact_report", tag = "reports", params(ImpactParams, super::page::Search),
    responses((status = 200, body = ImpactReport), (status = 400, body = super::ErrorBody))
)]
async fn impact_report(
    engine: Eng,
    _caller: Caller,
    Query(p): Query<ImpactParams>,
    Query(search): Query<super::page::Search>,
) -> ApiResult<ImpactReport> {
    let interfaces = engine.interfaces();
    let query = match (p.vendor, p.application, p.host) {
        (Some(v), None, None) => ImpactQuery::Vendor(v),
        (None, Some(a), None) => ImpactQuery::Application(a),
        (None, None, Some(h)) => {
            ImpactQuery::Host(HostQuery::parse(&h).map_err(|e| ApiError::bad_request(format!("{e:#}")))?)
        }
        _ => return Err(ApiError::bad_request("give exactly one of `vendor`, `application` or `host`")),
    };
    let configs: Vec<&InterfaceConfig> = interfaces.iter().map(|i| &*i.config).collect();
    let code = engine.code_uses().await?;
    let resolve = p.resolve;
    let lookup = move |name: &str| -> Vec<std::net::IpAddr> {
        use std::net::ToSocketAddrs;
        if !resolve {
            return Vec::new();
        }
        let mut ips: Vec<_> = (name, 0).to_socket_addrs().map(|a| a.map(|s| s.ip()).collect()).unwrap_or_default();
        ips.sort();
        ips.dedup();
        ips
    };
    // DNS lookups block: off the async threads.
    let hits = tokio::task::block_in_place(|| {
        impact::impact(configs.iter().copied(), &engine.resources, &code, &query, &lookup)
    });
    let affected: std::collections::BTreeSet<&str> = hits.iter().map(|h| h.interface.as_str()).collect();
    let known = match &query {
        ImpactQuery::Vendor(_) | ImpactQuery::Application(_) if hits.is_empty() => {
            impact::known_values(configs.iter().copied(), &engine.resources, &query)
        }
        _ => Vec::new(),
    };
    let affected = affected.len();
    let mut incomplete: Vec<String> = configs
        .iter()
        .filter(|c| !impact::about_gaps(c, &engine.resources).is_empty())
        .map(|c| c.name.clone())
        .collect();
    incomplete.sort();
    let incomplete_count = incomplete.len();
    incomplete.truncate(INCOMPLETE_LISTED);
    // Numbered in the report's order (each interface's hits together): the number is the key.
    let all: Vec<(usize, ImpactHit)> = hits
        .into_iter()
        .map(|h| ImpactHit {
            interface: h.interface,
            owner: (!h.owner.is_empty()).then_some(h.owner),
            role: h.role,
            reason: h.reason,
            endpoints: h.endpoints,
        })
        .enumerate()
        .collect();
    let total = all.len();
    let (page, next_before, matched) = search.page(
        all,
        |(n, _)| super::page::ascending(*n as u64),
        |(_, h)| {
            let mut fields = vec![h.interface.as_str(), &h.role, &h.reason];
            fields.extend(h.owner.as_deref());
            fields
        },
    );
    Ok(Json(ImpactReport {
        query: query.to_string(),
        affected,
        interfaces: configs.len(),
        known,
        incomplete,
        incomplete_count,
        hits: page.into_iter().map(|(_, h)| h).collect(),
        next_before,
        matched,
        total,
    }))
}

#[derive(Serialize, ToSchema)]
pub struct OwnerGroup {
    /// Absent for what nobody owns (listed last).
    owner: Option<String>,
    /// Who the owner is: `user` (an account, in `person`), `renamed` (an account by a name it had
    /// before, which nobody has now: in `person`, the former name in `was`), `reused` (the
    /// account that has the name now, in `person`; another had it before, in `was`), `disabled`
    /// (an account that is disabled or refused by the directory, in `person`), `several` (names
    /// more than one account: none is chosen), `team` (in `owners:` in ductus.yaml), `address`
    /// (an email address, not an account) or `nobody`. Absent for the unowned. `renamed` and
    /// `reused` still reach `person` (alerts too); `disabled`, `several` and `nobody` reach no one.
    reach: Option<String>,
    person: Option<OwnerPerson>,
    /// For `renamed` and `reused`: the former name the owner text matched.
    was: Option<OwnerWas>,
    /// How the owner should be written instead, when it reaches someone but isn't written as
    /// their email (renamed, reused, a username or display name), in words.
    advice: Option<String>,
    /// What to write instead (the account's email), for the move's `to`.
    suggest: Option<String>,
    /// The owner is the caller (or the person whose token calls).
    you: bool,
    /// Interfaces, and destinations owned by someone other than their interface's owner.
    owns: Vec<Owned>,
    /// resources.yaml entries with this `owner`.
    resources: Vec<OwnedResource>,
}

#[derive(Serialize, ToSchema)]
pub struct Owned {
    interface: String,
    /// Set for a destination owned by someone other than its interface's owner.
    destination: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct OwnedResource {
    /// `database`, `api`, `sftp server` or `directory`.
    kind: String,
    name: String,
}

/// An account, as an owner.
#[derive(Serialize, ToSchema)]
pub struct OwnerPerson {
    username: String,
    display_name: Option<String>,
    email: Option<String>,
    /// Disabled, or refused by the directory.
    disabled: bool,
}

/// A name an account had before.
#[derive(Serialize, ToSchema)]
pub struct OwnerWas {
    /// `username`, `email` or `display_name`.
    kind: String,
    value: String,
    /// The account that had it (its username now).
    whose: String,
    /// When it stopped being theirs.
    until: chrono::DateTime<chrono::Utc>,
}

impl From<&ductus_core::owners::Was> for OwnerWas {
    fn from(w: &ductus_core::owners::Was) -> Self {
        Self { kind: w.kind.label().into(), value: w.value.clone(), whose: w.whose.clone(), until: w.until }
    }
}

impl From<&ductus_core::owners::Person<'_>> for OwnerPerson {
    fn from(p: &ductus_core::owners::Person) -> Self {
        Self {
            username: p.username.into(),
            display_name: p.display_name.map(Into::into),
            email: p.email.map(Into::into),
            disabled: p.disabled,
        }
    }
}

fn reach_label(reach: &ductus_core::owners::Reach) -> &'static str {
    use ductus_core::owners::Reach;
    match reach {
        Reach::User(_) => "user",
        Reach::Renamed { .. } => "renamed",
        Reach::Reused { .. } => "reused",
        Reach::Disabled(_) => "disabled",
        Reach::Several(_) => "several",
        Reach::Team => "team",
        Reach::Address => "address",
        Reach::Nobody => "nobody",
    }
}

/// Which owners `GET /owners` lists, besides `q`.
#[derive(Deserialize, IntoParams, Default)]
#[into_params(parameter_in = Query)]
pub struct OwnersParams {
    /// Only the owner written exactly so (ignoring case): what moving ownership starts from.
    owner: Option<String>,
    /// Only the owners of this interface or one of its destinations.
    interface: Option<String>,
    /// Only owners that reach nobody or the wrong person (`disabled`, `several`, `nobody`): what
    /// `ductus owners --check` refuses.
    unreachable: Option<bool>,
}

/// One page of owners.
#[derive(Serialize, ToSchema)]
pub struct OwnersPage {
    /// By owner (ignoring case); what nobody owns last.
    groups: Vec<OwnerGroup>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many match the filters, on every page.
    matched: usize,
    /// Every owner, and the unowned group if there is one.
    total: usize,
    /// Owners that reach nobody or the wrong person, over all of them.
    unreachable: usize,
}

fn reaches_nobody(g: &OwnerGroup) -> bool {
    matches!(g.reach.as_deref(), Some("nobody" | "disabled" | "several"))
}

/// Who owns which interface (`about.owner`), destination (`owner` on one someone else owns) and
/// resources.yaml entry, and whether each owner is an account (username, email or display name,
/// ignoring case, or one it had before), a team in `owners:`, or nobody the engine knows. By
/// owner, a page at a time; `q` searches the owner, their account's name and email, and what
/// they own.
#[utoipa::path(
    get, path = "/owners", operation_id = "list_owners", tag = "reports", params(super::page::Search, OwnersParams),
    responses((status = 200, body = OwnersPage))
)]
async fn owners(
    engine: Eng,
    caller: Caller,
    Query(search): Query<super::page::Search>,
    Query(filter): Query<OwnersParams>,
) -> ApiResult<OwnersPage> {
    let all = owner_groups(&engine, &caller).await?;
    let total = all.len();
    let unreachable = all.iter().filter(|g| reaches_nobody(g)).count();
    let owner = filter.owner.map(|o| o.to_lowercase());
    let filtered: Vec<OwnerGroup> = all
        .into_iter()
        .filter(|g| owner.as_ref().is_none_or(|o| g.owner.as_ref().is_some_and(|w| w.to_lowercase() == *o)))
        .filter(|g| filter.interface.as_deref().is_none_or(|i| g.owns.iter().any(|o| o.interface == i)))
        .filter(|g| !filter.unreachable.unwrap_or(false) || reaches_nobody(g))
        .collect();
    let (groups, next_before, matched) = search.page(filtered, owner_key, |g| {
        let mut fields: Vec<&str> = g.owner.iter().map(String::as_str).collect();
        if let Some(p) = &g.person {
            fields.push(&p.username);
            fields.extend(p.display_name.as_deref());
            fields.extend(p.email.as_deref());
        }
        fields.extend(g.owns.iter().map(|o| o.interface.as_str()));
        fields.extend(g.owns.iter().filter_map(|o| o.destination.as_deref()));
        fields.extend(g.resources.iter().map(|r| r.name.as_str()));
        fields
    });
    Ok(Json(OwnersPage { groups, next_before, matched, total, unreachable }))
}

/// Every owner group, sorted by `GET /owners`' key.
async fn owner_groups(engine: &Shared, caller: &Caller) -> Result<Vec<OwnerGroup>, ApiError> {
    let interfaces = engine.interfaces();
    use ductus_core::owners::{self, Reach, What};
    let accounts = engine.store.accounts().await?;
    let people = crate::alerts::people(&accounts.users, &accounts.former);
    let me = caller.who.user_id.and_then(|id| accounts.users.iter().find(|u| u.id == id)).map(|u| u.username.as_str());
    let items = owners::owned(interfaces.iter().map(|i| &*i.config), &engine.resources);
    let mut groups: Vec<OwnerGroup> = owners::by_owner(items)
        .into_iter()
        .map(|(owner, items)| {
            let reach = (!owner.is_empty()).then(|| owners::reach(&owner, &people, &engine.teams));
            let person = match &reach {
                Some(Reach::Team) | None => None,
                Some(_) => owners::find(&owner, &people).person(),
            };
            let was = match &reach {
                Some(Reach::Renamed { was, .. } | Reach::Reused { was, .. }) => Some(was.into()),
                _ => None,
            };
            let advice = reach.as_ref().and_then(|r| owners::advice(&owner, r, &people));
            let (mut owns, mut resources) = (Vec::new(), Vec::new());
            for item in items {
                match item.what {
                    What::Interface(interface) => owns.push(Owned { interface, destination: None }),
                    What::Destination { interface, destination } => {
                        owns.push(Owned { interface, destination: Some(destination) })
                    }
                    What::Resource { kind, name } => resources.push(OwnedResource { kind: kind.label().into(), name }),
                }
            }
            OwnerGroup {
                reach: reach.as_ref().map(|r| reach_label(r).to_string()),
                you: me.is_some() && person.map(|p| p.username) == me,
                person: person.map(Into::into),
                was,
                suggest: advice.as_ref().and_then(|a| a.to.clone()),
                advice: advice.map(|a| a.text),
                owner: (!owner.is_empty()).then_some(owner),
                owns,
                resources,
            }
        })
        .collect();
    groups.sort_by_cached_key(owner_key);
    Ok(groups)
}

/// By owner, ignoring case; the unowned (no owner) after everyone.
fn owner_key(g: &OwnerGroup) -> String {
    match &g.owner {
        Some(o) => format!("0{}\0{o}", o.to_lowercase()),
        None => "1".into(),
    }
}

/// The interfaces the caller owns, or owns a destination of (the groups `/owners` marks `you`);
/// none for a token, which is nobody's account.
pub(super) async fn owned_by_caller(
    engine: &Shared,
    caller: &Caller,
) -> Result<Option<std::collections::HashSet<String>>, ApiError> {
    use ductus_core::owners::{self, Reach, What};
    let Some(id) = caller.who.user_id else { return Ok(None) };
    let accounts = engine.store.accounts().await?;
    let Some(me) = accounts.users.iter().find(|u| u.id == id).map(|u| u.username.as_str()) else {
        return Ok(None);
    };
    let people = crate::alerts::people(&accounts.users, &accounts.former);
    let interfaces = engine.interfaces();
    let items = owners::owned(interfaces.iter().map(|i| &*i.config), &engine.resources);
    let mut mine = std::collections::HashSet::new();
    for (owner, items) in owners::by_owner(items) {
        let person = match (!owner.is_empty()).then(|| owners::reach(&owner, &people, &engine.teams)) {
            Some(Reach::Team) | None => None,
            Some(_) => owners::find(&owner, &people).person(),
        };
        if person.map(|p| p.username) != Some(me) {
            continue;
        }
        for item in items {
            match item.what {
                What::Interface(interface) | What::Destination { interface, .. } => {
                    mine.insert(interface);
                }
                What::Resource { .. } => {}
            }
        }
    }
    Ok(Some(mine))
}

/// One page of the people who can own things.
#[derive(Serialize, ToSchema)]
pub struct OwnerPeoplePage {
    /// By name (else username), ignoring case.
    people: Vec<OwnerPerson>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many match `q`, on every page.
    matched: usize,
    /// Every enabled account.
    total: usize,
}

/// The accounts that can own things (enabled ones), for choosing a new owner: name and email,
/// by name, a page at a time; `q` searches username, name and email (the picker asks as you type).
#[utoipa::path(
    get, path = "/owners/people", tag = "reports", operation_id = "list_owner_people", params(super::page::Search),
    responses((status = 200, body = OwnerPeoplePage))
)]
async fn owner_people(
    engine: Eng,
    _caller: Caller,
    Query(search): Query<super::page::Search>,
) -> ApiResult<OwnerPeoplePage> {
    let users = engine.store.users().await?;
    let mut all: Vec<OwnerPerson> =
        crate::alerts::people(&users, &[]).iter().filter(|p| !p.disabled).map(Into::into).collect();
    let key = |p: &OwnerPerson| {
        format!("{}\0{}", p.display_name.as_deref().unwrap_or(&p.username).to_lowercase(), p.username)
    };
    all.sort_by_cached_key(key);
    let total = all.len();
    let (people, next_before, matched) = search.page(all, key, |p| {
        let mut fields = vec![p.username.as_str()];
        fields.extend(p.display_name.as_deref());
        fields.extend(p.email.as_deref());
        fields
    });
    Ok(Json(OwnerPeoplePage { people, next_before, matched, total }))
}

#[derive(Deserialize, ToSchema)]
pub struct ReassignRequest {
    /// The current owner (ignores case).
    from: String,
    /// The new owner.
    to: String,
    /// Only these interfaces. With neither `interfaces` nor `resources`, everything moves.
    #[serde(default)]
    interfaces: Vec<String>,
    /// Only these resources.yaml entries (by name).
    #[serde(default)]
    resources: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ReassignPreview {
    /// Files that would change, each with its changed lines.
    files: Vec<ReassignFile>,
    /// Files with `owner: <from>` that can't be changed safely by a program (an unusual
    /// layout): change them by hand. While any is listed, `patch` and `command` are empty.
    refused: Vec<ReassignRefused>,
    /// Owner values that would change, over all files.
    changed: usize,
    /// The whole change as a unified diff, for `git apply` in the project's repository.
    patch: String,
    /// The same change made with the CLI in the project's folder.
    command: String,
    /// The owners there are, when nothing matched `from`.
    known: Vec<String>,
    /// The new owner, as `reach` in `/owners` says it.
    to_reach: String,
    /// The account the new owner names, if one does.
    to_person: Option<OwnerPerson>,
    /// Said when the new owner isn't an account (or names a disabled one, or several).
    warning: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct ReassignFile {
    /// The interface whose interface.yaml this is; absent for resources.yaml.
    interface: Option<String>,
    /// resources.yaml entries whose owner changes.
    resources: Vec<String>,
    /// Relative to the project, `/`-separated.
    path: String,
    lines: Vec<ReassignLine>,
}

#[derive(Serialize, ToSchema)]
pub struct ReassignLine {
    /// 1-based.
    line: usize,
    before: String,
    after: String,
}

#[derive(Serialize, ToSchema)]
pub struct ReassignRefused {
    /// Absent for resources.yaml.
    interface: Option<String>,
    path: String,
    error: String,
}

/// What moving ownership from one owner to another would change, as `ductus owners reassign
/// --dry-run` shows it, plus a patch to apply in the project's repository. Writes nothing: the
/// interfaces' files are the project's (in git), so the change is made there and deployed. Reads
/// the files as they are on the engine's server now.
#[utoipa::path(
    post, path = "/owners/reassign/preview", operation_id = "preview_reassign", tag = "reports", request_body = ReassignRequest,
    responses((status = 200, body = ReassignPreview), (status = 400, body = super::ErrorBody))
)]
async fn reassign_preview(
    engine: Eng,
    _caller: Caller,
    Json(request): Json<ReassignRequest>,
) -> ApiResult<ReassignPreview> {
    let interfaces = engine.interfaces();
    use ductus_core::owners::{self, Reach};
    let unknown: Vec<&str> =
        request.interfaces.iter().filter(|n| engine.interface(n).is_none()).map(String::as_str).collect();
    if !unknown.is_empty() {
        return Err(ApiError::bad_request(format!("no interface named {}", unknown.join(", "))));
    }
    let unknown: Vec<&str> =
        request.resources.iter().filter(|n| !resource_exists(&engine.resources, n)).map(String::as_str).collect();
    if !unknown.is_empty() {
        return Err(ApiError::bad_request(format!("no resource named {} in resources.yaml", unknown.join(", "))));
    }
    if request.from.trim().is_empty() {
        return Err(ApiError::bad_request("say whose interfaces move (`from`)"));
    }
    let accounts = engine.store.accounts().await?;
    let people = crate::alerts::people(&accounts.users, &accounts.former);
    let reach = owners::reach(&request.to, &people, &engine.teams);
    let to_person = match &reach {
        Reach::Team => None,
        _ => owners::find(&request.to, &people).person().map(Into::into),
    };
    let to = request.to.trim();
    let warning = match &reach {
        Reach::Team => None,
        Reach::User(_) | Reach::Renamed { .. } | Reach::Reused { .. } => {
            owners::advice(to, &reach, &people).map(|a| format!("`{to}`: {}", a.text))
        }
        Reach::Disabled(u) => Some(format!("`{to}` is the account {u}, which is disabled")),
        Reach::Several(n) => Some(format!("`{to}` names {n} accounts: use a username or an email address")),
        Reach::Address => Some(format!("`{to}` isn't an account (alerts still reach the address)")),
        Reach::Nobody => {
            Some(format!("`{to}` isn't an account or a team in `owners:`: alerts for these would reach nobody"))
        }
    };
    let mut preview = ReassignPreview {
        files: Vec::new(),
        refused: Vec::new(),
        changed: 0,
        patch: String::new(),
        command: String::new(),
        known: Vec::new(),
        to_reach: reach_label(&reach).into(),
        to_person,
        warning,
    };
    let everything = request.interfaces.is_empty() && request.resources.is_empty();
    let relative = |file: &std::path::Path| {
        file.strip_prefix(&engine.root).unwrap_or(file).display().to_string().replace('\\', "/")
    };
    let mut patch = String::new();
    for i in interfaces.iter().filter(|i| everything || request.interfaces.contains(&i.config.name)) {
        let file = i.config.dir.join("interface.yaml");
        let path = relative(&file);
        let text = tokio::fs::read_to_string(&file)
            .await
            .map_err(|e| ApiError::bad_request(format!("reading {path}: {e}")))?;
        match owners::reassign(&text, &request.from, &request.to) {
            Ok((_, changes)) if changes.is_empty() => {}
            Ok((out, changes)) => {
                preview.changed += changes.len();
                patch.push_str(&owners::patch(&path, &text, &out));
                preview.files.push(ReassignFile {
                    interface: Some(i.config.name.clone()),
                    resources: Vec::new(),
                    path,
                    lines: changes
                        .into_iter()
                        .map(|c| ReassignLine { line: c.line, before: c.before, after: c.after })
                        .collect(),
                });
            }
            Err(e) => preview.refused.push(ReassignRefused {
                interface: Some(i.config.name.clone()),
                path,
                error: format!("{e:#}"),
            }),
        }
    }
    let file = engine.root.join("resources.yaml");
    if (everything || !request.resources.is_empty()) && file.is_file() {
        let path = relative(&file);
        let text = tokio::fs::read_to_string(&file)
            .await
            .map_err(|e| ApiError::bad_request(format!("reading {path}: {e}")))?;
        match owners::reassign_resources(&text, &request.from, &request.to, &request.resources) {
            Ok((_, changes)) if changes.is_empty() => {}
            Ok((out, changes)) => {
                preview.changed += changes.len();
                patch.push_str(&owners::patch(&path, &text, &out));
                let mut names: Vec<String> = changes.iter().map(|c| c.name.clone()).collect();
                names.dedup();
                preview.files.push(ReassignFile {
                    interface: None,
                    resources: names,
                    path,
                    lines: changes
                        .into_iter()
                        .map(|c| ReassignLine { line: c.change.line, before: c.change.before, after: c.change.after })
                        .collect(),
                });
            }
            Err(e) => preview.refused.push(ReassignRefused { interface: None, path, error: format!("{e:#}") }),
        }
    }
    if preview.files.is_empty() && preview.refused.is_empty() {
        let groups = owners::by_owner(owners::owned(interfaces.iter().map(|i| &*i.config), &engine.resources));
        preview.known = groups.into_iter().map(|(owner, _)| owner).filter(|o| !o.is_empty()).collect();
    }
    if preview.refused.is_empty() && !preview.files.is_empty() {
        preview.patch = patch;
        let only: String = request
            .interfaces
            .iter()
            .map(|n| format!(" --interface {}", owners::shell(n)))
            .chain(request.resources.iter().map(|n| format!(" --resource {}", owners::shell(n))))
            .collect();
        preview.command = format!("{}{only}", owners::fix(&request.from, &request.to));
    }
    Ok(Json(preview))
}

fn resource_exists(resources: &ductus_core::Resources, name: &str) -> bool {
    use ductus_core::resources::Kind;
    Kind::ALL.into_iter().any(|k| resources.contains(k, name))
}

#[derive(Deserialize, ToSchema, Default)]
pub struct DoctorRequest {
    /// Only what these interfaces use (the engine's database is always checked).
    #[serde(default)]
    interfaces: Vec<String>,
    /// Longest wait per step, in milliseconds (default 5000, at most 60000).
    timeout_ms: Option<u64>,
    /// `full` (the default: logins included) or `certificates` (DNS, TCP and the TLS handshake of
    /// what has a certificate; nothing logs in).
    #[serde(default)]
    mode: DoctorRunMode,
}

#[derive(Deserialize, ToSchema, Default, Clone, Copy)]
#[serde(rename_all = "lowercase")]
pub enum DoctorRunMode {
    #[default]
    Full,
    Certificates,
}

/// Check every connection the engine needs, from its server: DNS, TCP (with the address a
/// firewall request needs), TLS (certificate, expiry), then each system's own login; also the
/// alerts' mail server, webhooks and heartbeat. Never sends anything to a destination. Listening
/// ports aren't checked (the engine holds them). The run is kept (`/doctor/runs`), and the
/// certificates it saw (`/certificates`). Operator.
#[utoipa::path(
    post, path = "/doctor", operation_id = "run_doctor", tag = "reports", request_body(content = DoctorRequest, content_type = "application/json"),
    responses((status = 200, body = Report), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody))
)]
async fn doctor_report(engine: Eng, caller: Caller, body: Option<Json<DoctorRequest>>) -> ApiResult<Report> {
    caller.require(Role::Operator)?;
    let request = body.map(|Json(b)| b).unwrap_or_default();
    let unknown: Vec<&str> =
        request.interfaces.iter().filter(|n| engine.interface(n).is_none()).map(String::as_str).collect();
    if !unknown.is_empty() {
        return Err(ApiError::bad_request(format!("no interface named {}", unknown.join(", "))));
    }
    let timeout = Duration::from_millis(request.timeout_ms.unwrap_or(5000).clamp(100, 60_000));
    let mode = match request.mode {
        DoctorRunMode::Full => Mode::Full,
        DoctorRunMode::Certificates => Mode::Certificates,
    };
    let detail = serde_json::json!({ "mode": mode.label(), "interfaces": request.interfaces });
    super::record_first(&engine, caller.audit("doctor.run").detail(detail)).await?;
    tracing::info!(by = caller.name(), mode = mode.label(), "connection checks requested through the API");
    let report = crate::certificates::run(&engine, mode, caller.name(), &request.interfaces, timeout).await?;
    Ok(Json(report))
}

/// A field the company declared in `docs-schema.yaml`.
#[derive(Serialize, ToSchema)]
pub struct DocsField {
    key: String,
    /// The label, else the key.
    title: String,
    /// `text`, `enum`, `date`, `url`, `person` or `list`.
    #[serde(rename = "type")]
    kind: String,
    /// What an enum (or each item of a list) may be.
    values: Vec<String>,
    required: bool,
    /// `interface`, `destination`, `resource`.
    applies_to: Vec<String>,
    help: Option<String>,
    /// What to offer when filtering on it: the declared values of an enum (or list), else the
    /// values in use where it applies, sorted (over every entry, not the page).
    offered: Vec<String>,
    /// Entries it applies to, over all of them.
    of: usize,
    /// Of those, how many lack it (only a required field can).
    missing: usize,
}

/// One documented thing and the values it has.
#[derive(Serialize, ToSchema)]
pub struct DocsEntry {
    /// `interface`, `destination` or `resource`.
    level: String,
    /// `adt-lab`, `adt-lab.default`, `api empi`.
    name: String,
    /// The interface it belongs to; none for a resource.
    interface: Option<String>,
    /// Values by field key, as written in `custom:`.
    #[schema(value_type = std::collections::BTreeMap<String, serde_json::Value>)]
    custom: ductus_core::docs::Custom,
    /// Required fields that have no value here.
    missing: Vec<String>,
}

#[derive(Serialize, ToSchema)]
pub struct DocsReport {
    /// In the order the file lists them, with counts over every entry.
    fields: Vec<DocsField>,
    /// A page of the entries that match: interfaces, then destinations, then resources, each by
    /// name.
    entries: Vec<DocsEntry>,
    /// Pass as `before` for the next page; absent on the last page.
    next_before: Option<String>,
    /// How many entries match the filters, on every page.
    matched: usize,
    /// Every entry, whatever the filters.
    total: usize,
    /// What `ductus validate` would reject (wrong or undeclared values, missing required ones):
    /// the first 100.
    problems: Vec<String>,
    /// How many there are in all.
    problem_count: usize,
}

/// Which entries `GET /docs` lists, besides `q` (which searches their names).
#[derive(Deserialize, IntoParams, Default)]
#[into_params(parameter_in = Query)]
pub struct DocsParams {
    /// Only this level: `interface`, `destination` or `resource`.
    level: Option<String>,
    /// Only this interface's own entry and its destinations'.
    interface: Option<String>,
    /// With `value`: only entries whose field of this key has `value` (`__no_value__` for none).
    field: Option<String>,
    value: Option<String>,
    /// Only entries missing a required value.
    missing: Option<bool>,
}

/// The most problems listed (the count says how many there are).
const PROBLEMS_LISTED: usize = 100;

/// The company-defined documentation fields and every interface's, destination's and resource's
/// values, a page at a time. Read-only: the project's files are the source of truth.
#[utoipa::path(
    get, path = "/docs", operation_id = "get_docs_report", tag = "reports", params(super::page::Search, DocsParams),
    responses((status = 200, body = DocsReport), (status = 400, body = super::ErrorBody))
)]
async fn docs_report(
    engine: Eng,
    _caller: Caller,
    Query(search): Query<super::page::Search>,
    Query(filter): Query<DocsParams>,
) -> ApiResult<DocsReport> {
    let interfaces = engine.interfaces();
    use ductus_core::docs;
    let schema = &engine.docs;
    let configs = || interfaces.iter().map(|i| &*i.config);
    let level = match filter.level.as_deref() {
        None | Some("") => None,
        Some(l @ ("interface" | "destination" | "resource")) => Some(l),
        Some(other) => {
            return Err(ApiError::bad_request(format!(
                "`level` is `interface`, `destination` or `resource` (got `{other}`)"
            )));
        }
    };
    let blank = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    let by_value = match (blank(filter.field), blank(filter.value)) {
        (None, None) => None,
        (Some(field), Some(value)) => {
            let Some(declared) = schema.fields.iter().find(|d| d.key == field) else {
                return Err(ApiError::bad_request(format!("no documentation field `{field}` (docs-schema.yaml)")));
            };
            // An entry of a level the field doesn't apply to never matches (not even "no value").
            let levels: Vec<&'static str> = declared.field.applies_to.iter().map(|l| l.label()).collect();
            Some((field, value, levels))
        }
        _ => return Err(ApiError::bad_request("`field` and `value` go together")),
    };
    let all: Vec<DocsEntry> = docs::entries(configs(), &engine.resources)
        .into_iter()
        .map(|e| DocsEntry {
            missing: schema.missing(e.level, &e.custom),
            level: e.level.label().into(),
            name: e.name,
            interface: e.interface,
            custom: e.custom,
        })
        .collect();
    let total = all.len();
    let fields = schema
        .fields
        .iter()
        .map(|d| {
            let applies: Vec<&DocsEntry> =
                all.iter().filter(|e| d.field.applies_to.iter().any(|l| l.label() == e.level)).collect();
            let offered = if d.field.values.is_empty() {
                let used: std::collections::BTreeSet<String> = applies
                    .iter()
                    .filter_map(|e| e.custom.get(&d.key))
                    .flat_map(docs::texts)
                    .map(String::from)
                    .collect();
                used.into_iter().collect()
            } else {
                d.field.values.clone()
            };
            (d, offered, applies.len(), applies.iter().filter(|e| e.missing.contains(&d.key)).count())
        })
        .map(|(d, offered, of, missing)| DocsField {
            offered,
            of,
            missing,
            key: d.key.clone(),
            title: d.title().into(),
            kind: serde_json::to_value(d.field.kind)
                .ok()
                .and_then(|v| v.as_str().map(String::from))
                .unwrap_or_default(),
            values: d.field.values.clone(),
            required: d.field.required,
            applies_to: d.field.applies_to.iter().map(|l| l.label().into()).collect(),
            help: d.field.help.clone(),
        })
        .collect();
    let rank = |level: &str| match level {
        "interface" => 0,
        "destination" => 1,
        _ => 2,
    };
    let mut chosen: Vec<DocsEntry> = all
        .into_iter()
        .filter(|e| level.is_none_or(|l| e.level == l))
        .filter(|e| filter.interface.as_ref().is_none_or(|i| e.interface.as_ref() == Some(i)))
        .filter(|e| !filter.missing.unwrap_or(false) || !e.missing.is_empty())
        .filter(|e| {
            by_value
                .as_ref()
                .is_none_or(|(f, v, levels)| levels.contains(&e.level.as_str()) && docs::says(&e.custom, f, v))
        })
        .collect();
    let key = move |e: &DocsEntry| format!("{}{}", rank(&e.level), e.name);
    chosen.sort_by_cached_key(key);
    let (entries, next_before, matched) = search.page(chosen, key, |e| vec![e.name.as_str()]);
    let mut problems = docs::check_project(schema, configs(), &engine.resources);
    let problem_count = problems.len();
    problems.truncate(PROBLEMS_LISTED);
    Ok(Json(DocsReport { fields, entries, next_before, matched, total, problems, problem_count }))
}
