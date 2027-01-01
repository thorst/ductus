//! Search everything (1.4.2): `GET /find`, the console's search box. Names come from the running
//! configuration; the files' text is read when asked. No index, no table, no background work.
//!
//! Anyone signed in finds names. What files say (variables' and secrets' names, settings, code) is
//! for operators and admins: a setting names internal hosts and paths, and code can hold anything.

use super::{ApiError, ApiResult, Caller, Eng, Shared, page};
use crate::project::{SearchedInterface, find_in_files};
use axum::Json;
use axum::extract::Query;
use ductus_core::InterfaceConfig;
use ductus_core::find::{self, Group, Hit, Words};
use ductus_store::Role;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub fn routes() -> OpenApiRouter<Shared> {
    OpenApiRouter::new().routes(routes!(search))
}

/// How many of each group are given when no group is asked for.
const OF_EACH: usize = 5;

#[derive(Deserialize, IntoParams, Default)]
#[into_params(parameter_in = Query)]
pub struct FindParams {
    /// Only one group, a page at a time: `interface`, `destination`, `asset`, `owner`,
    /// `application`, `vendor`, `variable`, `secret`, `setting` or `code`. Without it, the first
    /// 5 of each (or `limit`), and no further pages.
    group: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct FoundGroup {
    /// As `group` takes it.
    group: String,
    /// How many were found in it.
    matched: usize,
}

#[derive(Serialize, ToSchema)]
pub struct Found {
    group: String,
    /// Its name; a setting's key (`destinations.lab.mllp.host`); empty for a line of code or a
    /// comment.
    name: String,
    /// An interface's description, what an asset is and where, how often an owner is named; for a
    /// setting or code, the line. A value that may be a secret is shown as `…` and never searched.
    detail: String,
    /// The interface it belongs to.
    interface: Option<String>,
    /// An asset's kind, as `GET /assets/detail` takes it.
    asset: Option<String>,
    /// The file it's in, from the project's folder.
    file: Option<String>,
    /// The line in `file`, from 1.
    line: Option<u32>,
}

/// What a search found.
#[derive(Serialize, ToSchema)]
pub struct FindPage {
    /// In the groups' order, the best fit first in each.
    found: Vec<Found>,
    /// Pass as `before` for the next page of the `group`; absent on the last page, and without `group`.
    next_before: Option<String>,
    /// How many were found: in the `group`, or in all.
    matched: usize,
    /// Every group something was found in, with how many, whichever `group` was asked for.
    groups: Vec<FoundGroup>,
    /// The files' text was searched too. False for a viewer: it takes an operator or an admin.
    files: bool,
    /// Files that couldn't be read, so weren't searched.
    skipped: Vec<String>,
}

impl From<Hit> for Found {
    fn from(h: Hit) -> Self {
        let (file, line) = h.place.unzip();
        Self {
            group: h.group.slug().into(),
            name: h.name,
            detail: h.detail,
            interface: h.interface,
            asset: h.asset.map(|k| k.slug().into()),
            file,
            line,
        }
    }
}

/// Search everything the project says, except messages (`GET /search` finds those): interfaces,
/// destinations, assets, owners, applications and vendors by name; and, for operators and admins,
/// variables and secrets by name (never a value), settings and code by line. Every word of `q` must
/// be there, ignoring case; with none, nothing is found.
#[utoipa::path(
    get, path = "/find", tag = "reports", operation_id = "find", params(page::Search, FindParams),
    responses((status = 200, body = FindPage), (status = 400, body = super::ErrorBody), (status = 403, body = super::ErrorBody))
)]
async fn search(
    engine: Eng,
    caller: Caller,
    Query(search): Query<page::Search>,
    Query(asked): Query<FindParams>,
) -> ApiResult<FindPage> {
    let group = match asked.group.as_deref().filter(|g| !g.is_empty()) {
        None => None,
        Some(g) => Some(Group::parse(g).ok_or_else(|| {
            let known = Group::ALL.map(Group::slug).join(", ");
            ApiError::bad_request(format!("`group` is one of {known} (got `{g}`)"))
        })?),
    };
    if group.is_some_and(Group::is_from_files) {
        caller.require(Role::Operator)?;
    }
    let files = caller.who.role >= Role::Operator;
    let (mut hits, mut skipped) = (Vec::new(), Vec::new());
    if let Some(words) = Words::new(search.words()) {
        let interfaces = engine.interfaces();
        let code = engine.code().await?;
        let configs: Vec<&InterfaceConfig> = interfaces.iter().map(|i| &*i.config).collect();
        let assets =
            ductus_core::assets::assets(configs.iter().copied(), &engine.resources, &code.assets, &engine.uses);
        hits = find::names(&words, configs, &assets);
        if files {
            let (root, own) = (engine.root.clone(), engine.project_files());
            // Reading every file: off the runtime's worker threads, so it never holds up intake.
            let (more, unread) = tokio::task::spawn_blocking(move || {
                let dirs: Vec<SearchedInterface> =
                    interfaces.iter().map(|i| SearchedInterface { name: &i.config.name, dir: &i.config.dir }).collect();
                let shared: Vec<String> = code.assets.shared.keys().cloned().collect();
                find_in_files(&words, &root, &own, &dirs, &shared)
            })
            .await
            .map_err(anyhow::Error::from)?;
            hits.extend(more);
            skipped = unread;
        }
    }
    let count = |g: Group| hits.iter().filter(|h| h.group == g).count();
    let groups: Vec<FoundGroup> = Group::ALL
        .into_iter()
        .map(|g| FoundGroup { group: g.slug().into(), matched: count(g) })
        .filter(|g| g.matched > 0)
        .collect();
    let (found, next_before, matched) = match group {
        Some(g) => {
            let of_it: Vec<(usize, Hit)> = hits.into_iter().filter(|h| h.group == g).enumerate().collect();
            let matched = of_it.len();
            let key = |(n, _): &(usize, Hit)| page::ascending(*n as u64);
            let (page, next) = page::of(of_it, key, search.before.as_ref(), page::limit(search.limit));
            (page.into_iter().map(|(_, h)| h.into()).collect(), next, matched)
        }
        None => {
            let (matched, each) = (hits.len(), search.limit.unwrap_or(OF_EACH).min(page::DEFAULT));
            let mut given = std::collections::HashMap::<Group, usize>::new();
            hits.retain(|h| {
                let n = given.entry(h.group).or_default();
                *n += 1;
                *n <= each
            });
            (hits.into_iter().map(Found::from).collect(), None, matched)
        }
    };
    Ok(Json(FindPage { found, next_before, matched, groups, files, skipped }))
}
