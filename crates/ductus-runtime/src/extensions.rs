//! What the build that runs adds to the open core (1.2.1): the seam paid code plugs into without
//! a fork. The open core is a whole engine on its own (the community edition); the official build
//! is the same `main` with other implementations registered here first (`ductus-enterprise`,
//! which depends on this crate, never the other way round).
//!
//! One build is one edition, so this is set once per process, before anything reads it
//! (`install`, from the binary's `main`), and read everywhere after (`get`). Nothing is set in the
//! community edition: `get` gives its implementations, which behave exactly as 1.1 did.
//!
//! Each seam answers one question:
//! - `Licenses`: what a license file grants, or why it's refused. The community edition has
//!   no paid features and refuses every file; storage, the API, the CLI and the console's License
//!   page are open (`crate::licensing`), so a site sees its license the same way in either build.
//! - `Coordinator`: which member of a cluster reads which lane (1.2.3, `crate::cluster`). The
//!   community edition has none: each interface runs on one engine, every lane of it, and
//!   `--cluster` is refused.
//! - `Failover`: what a standby waits for (1.2.2, `crate::standby`); none in the community
//!   edition.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};
use utoipa::ToSchema;

/// The implementations this build runs with.
pub struct Extensions {
    /// The build's name, as the console's License page and `ductus license` say it: `community`
    /// (this repository), or the official build's.
    pub edition: &'static str,
    pub licenses: Arc<dyn Licenses>,
    /// Clusters (`ductus run --cluster`, 1.2.3): who reads which lane. None (the community
    /// edition): `--cluster` is refused, saying what to do instead.
    pub coordinator: Option<Arc<dyn Coordinator>>,
    /// Automatic failover (`ductus run --standby`, 1.2.2): what a standby waits for. None (the
    /// community edition): `--standby` is refused, saying what to do instead.
    pub failover: Option<Arc<dyn Failover>>,
}

impl Extensions {
    /// The open core's: no paid features, no clusters, no standby.
    pub fn community() -> Self {
        Self { edition: "community", licenses: Arc::new(NoLicenses), coordinator: None, failover: None }
    }
}

/// What a standby (`ductus run --standby`, `crate::standby`) waits for before it tries an ordinary
/// start, which takes the interfaces if their engine ended and else sends it back here.
pub trait Failover: Send + Sync {
    /// Return when this standby should try to start: once one of `owners` ended (the engines its
    /// last start found running its interfaces, whatever their environment), or with none named,
    /// once a running engine of `environment` ended; at once when none of them runs. An error is a
    /// reason not to stand by at all (a license that doesn't include it), said to whoever started it.
    fn wait<'a>(
        &'a self,
        store: &'a ductus_store::Store,
        environment: &'a str,
        owners: &'a [String],
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + 'a>>;
}

static INSTALLED: OnceLock<Extensions> = OnceLock::new();

/// Run with `extensions` instead of the community edition's: once, from `main`, before anything
/// reads them. A second call (or one after something read them) is refused, so a process never
/// mixes two editions' answers.
pub fn install(extensions: Extensions) -> anyhow::Result<()> {
    INSTALLED.set(extensions).map_err(|_| anyhow::anyhow!("this build's extensions were set already"))
}

/// The implementations in force.
pub fn get() -> &'static Extensions {
    INSTALLED.get_or_init(Extensions::community)
}

/// What a license file grants: what its signature covers, as the build that checked it read it.
/// The file format is the official build's (served unchanged, later, by the customer site).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, ToSchema)]
pub struct License {
    /// Its id, `lic_…`: the same file installed twice is one license.
    pub id: String,
    /// Who it's for, as the site shows it.
    pub customer: String,
    pub issued: DateTime<Utc>,
    /// When it ends. None: it doesn't.
    pub expires: Option<DateTime<Utc>>,
    /// Production engines it covers (engines outside production need none).
    pub production_nodes: u32,
    /// The paid features it turns on (`failover`, `clustering`, …).
    pub features: BTreeSet<String>,
}

/// Reads license files. Called when one is installed and each time the license is read again
/// (cheap: a signature check), never on the message path.
pub trait Licenses: Send + Sync {
    /// Whether this build has paid features to license at all.
    fn takes_licenses(&self) -> bool;
    /// What `file` grants, or why it isn't a license this build accepts, in a sentence that says
    /// what to do. Expiry is judged by the caller (`crate::licensing`): a lapsed file is still
    /// read, so the page can say whose it was and when it ended.
    fn check(&self, file: &[u8]) -> Result<License, String>;
}

/// The community edition's: nothing to license.
struct NoLicenses;

impl Licenses for NoLicenses {
    fn takes_licenses(&self) -> bool {
        false
    }

    fn check(&self, _file: &[u8]) -> Result<License, String> {
        Err("this is the community edition, which has no paid features to license: license files are for the \
             official build (getductus.com), which runs the same engine and keeps this database as it is"
            .into())
    }
}

/// Which of an interface's lanes this engine runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Share {
    /// Every lane (the community edition, and any interface a coordinator doesn't share).
    All,
    /// These lanes only; the others are other engines'.
    Only(BTreeSet<i32>),
}

impl Share {
    pub fn runs(&self, lane: i32) -> bool {
        match self {
            Share::All => true,
            Share::Only(lanes) => lanes.contains(&lane),
        }
    }
}

/// A boxed future, as the traits here return them.
pub type Boxed<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Decides which member of a cluster reads which lane (1.2.3). Each member follows its leases
/// itself (`crate::cluster::Member`); the coordinator is whichever member this decides, and
/// writes the leases.
pub trait Coordinator: Send + Sync {
    /// Whether an engine of `environment` may join a cluster (the license, in production): asked
    /// once, before the start claims anything; an error is the refusal, said to whoever started it.
    fn allowed<'a>(&'a self, store: &'a ductus_store::Store, environment: &'a str) -> Boxed<'a, anyhow::Result<()>>;
    /// Coordinate `member`'s cluster (when this member is the one that decides) until its engine
    /// ends: started once the engine started.
    fn coordinate(&self, member: Arc<crate::cluster::Member>) -> Boxed<'static, ()>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_community_edition_takes_no_license_and_has_no_cluster() {
        let community = Extensions::community();
        assert_eq!(community.edition, "community");
        assert!(!community.licenses.takes_licenses());
        let refused = community.licenses.check(b"{}").unwrap_err();
        assert!(refused.contains("community edition") && refused.contains("official build"), "{refused}");
        assert!(community.coordinator.is_none(), "no clusters in the community edition");
        assert!(Share::All.runs(7) && Share::Only([1, 3].into()).runs(3) && !Share::Only([1, 3].into()).runs(2));
        assert!(community.failover.is_none(), "no standby in the community edition");
    }
}
