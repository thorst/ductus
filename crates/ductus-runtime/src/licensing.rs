//! The license in force, as everyone sees it (1.2.1): the console's License page, `GET /license`,
//! `ductus license`. Open in both builds: the file is kept in the database (`licenses`), and what
//! it grants is read from it again each time by the build's `extensions::Licenses`, so the
//! community edition shows "nothing to license" and the official build what the file says.
//!
//! **Nothing here stops messages** (decisions.md): a lapsed license only locks changes to paid
//! features' settings (`allows`), with a banner; what's configured keeps running. Read on request,
//! never at the start or on the message path.

use crate::extensions::{self, License, Licenses};
use anyhow::Result;
use chrono::{DateTime, Duration, Utc};
use ductus_store::{Audit, By, InstalledLicense, Store};
use serde::Serialize;
use utoipa::ToSchema;

/// From how far ahead an ending license is said, on the page and in a banner.
pub const SAID_WITHIN: Duration = Duration::days(30);

/// Where the license stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LicenseState {
    /// None installed (the official build runs as the community edition until one is), or this
    /// build takes none.
    None,
    Valid,
    /// Valid, ending within 30 days.
    Ending,
    /// Ended: paid features' settings can't be changed until a renewed file is installed.
    Lapsed,
    /// The installed file isn't one this build accepts (`refused` says why).
    Refused,
}

/// The license, as the page shows it.
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LicenseStatus {
    /// This build: `community`, or the official build's name.
    pub edition: String,
    /// Whether this build has paid features to license (false: the community edition).
    pub takes_licenses: bool,
    pub state: LicenseState,
    /// What the installed file grants, as this build read it (also when it ended).
    pub license: Option<License>,
    /// Whole days until it ends (negative once it has). None: no end, or no license.
    pub days_left: Option<i64>,
    /// Why the installed file isn't accepted (`refused`).
    pub refused: Option<String>,
    pub installed_at: Option<DateTime<Utc>>,
    pub installed_by: Option<String>,
    /// A sentence for every page's banner, when someone should act. None: nothing to do.
    pub banner: Option<String>,
}

/// The license in force now.
pub async fn status(store: &Store) -> Result<LicenseStatus> {
    let ext = extensions::get();
    Ok(judge(ext.edition, ext.licenses.as_ref(), store.license().await?, Utc::now()))
}

/// Whether paid `feature` may have its settings changed: a license in force (valid or ending)
/// that grants it. Asked when a change to a paid feature's settings is made, never to run one.
pub async fn allows(store: &Store, feature: &str) -> Result<bool> {
    let status = status(store).await?;
    Ok(matches!(status.state, LicenseState::Valid | LicenseState::Ending)
        && status.license.is_some_and(|l| l.features.contains(feature)))
}

/// Install `file` as the license in force, if this build accepts it (Err: why not, in a sentence
/// that says what to do), with its audit row. A lapsed file is refused: it would change nothing.
pub async fn install(store: &Store, file: &[u8], by: By<'_>) -> Result<std::result::Result<LicenseStatus, String>> {
    let ext = extensions::get();
    let license = match ext.licenses.check(file) {
        Ok(license) => license,
        Err(why) => return Ok(Err(why)),
    };
    if license.expires.is_some_and(|end| end <= Utc::now()) {
        return Ok(Err(format!(
            "license {} ended on {}: install the renewed file (getductus.com, or the address on your order)",
            license.id,
            day(license.expires.unwrap())
        )));
    }
    let detail = serde_json::json!({
        "customer": license.customer,
        "expires": license.expires,
        "features": license.features,
        "production_nodes": license.production_nodes,
    });
    let audit = Audit::new(by, "license.install").subject(&license.id).detail(detail);
    store.install_license(&license.id, file, &audit).await?;
    Ok(Ok(status(store).await?))
}

/// The status of `installed` (None: none ever was) at `now`, as `licenses` reads it.
pub fn judge(
    edition: &str,
    licenses: &dyn Licenses,
    installed: Option<InstalledLicense>,
    now: DateTime<Utc>,
) -> LicenseStatus {
    let mut status = LicenseStatus {
        edition: edition.to_string(),
        takes_licenses: licenses.takes_licenses(),
        state: LicenseState::None,
        license: None,
        days_left: None,
        refused: None,
        installed_at: installed.as_ref().map(|i| i.installed_at),
        installed_by: installed.as_ref().map(|i| i.installed_by.clone()),
        banner: None,
    };
    // A file left by the official build means nothing to the community edition: it has no paid
    // features, so nothing is locked and nobody needs telling.
    let Some(installed) = installed.filter(|_| status.takes_licenses) else { return status };
    let license = match licenses.check(&installed.file) {
        Ok(license) => license,
        Err(why) => {
            status.state = LicenseState::Refused;
            status.banner = Some(format!(
                "The installed license file isn't accepted by this build ({why}): paid features' settings can't be \
                 changed until a file it accepts is installed (License page). Messages keep flowing."
            ));
            status.refused = Some(why);
            return status;
        }
    };
    status.days_left = license.expires.map(|end| (end - now).num_days());
    status.state = match license.expires {
        Some(end) if end <= now => LicenseState::Lapsed,
        Some(end) if end - now <= SAID_WITHIN => LicenseState::Ending,
        _ => LicenseState::Valid,
    };
    let end = license.expires.map(day).unwrap_or_default();
    status.banner = match status.state {
        LicenseState::Ending => Some(format!(
            "The license for {} ends on {end}: after that paid features' settings can't be changed (what's \
             configured keeps running). Install the renewed file on the License page.",
            license.customer
        )),
        LicenseState::Lapsed => Some(format!(
            "The license for {} ended on {end}: paid features' settings can't be changed until a renewed file is \
             installed (License page). Everything configured keeps running.",
            license.customer
        )),
        _ => None,
    };
    status.license = Some(license);
    status
}

fn day(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build that takes licenses: the file's text is the customer, `refuse` refuses it, and
    /// `ends` its expiry in days from 2027-01-01.
    struct Official;

    impl Licenses for Official {
        fn takes_licenses(&self) -> bool {
            true
        }

        fn check(&self, file: &[u8]) -> std::result::Result<License, String> {
            let text = String::from_utf8_lossy(file).to_string();
            if text == "refuse" {
                return Err("not signed by our key".into());
            }
            let (customer, days) = text.split_once(' ').unwrap();
            let base = DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap().with_timezone(&Utc);
            Ok(License {
                id: "lic_1".into(),
                customer: customer.into(),
                issued: base,
                expires: days.parse::<i64>().ok().map(|d| base + Duration::days(d)),
                production_nodes: 3,
                features: ["failover".to_string()].into(),
            })
        }
    }

    fn installed(file: &str) -> Option<InstalledLicense> {
        Some(InstalledLicense {
            id: "lic_1".into(),
            file: file.as_bytes().to_vec(),
            installed_at: Utc::now(),
            installed_by: "ann".into(),
        })
    }

    #[test]
    fn a_license_is_valid_then_ending_then_lapsed_and_said_so() {
        let at = |days: i64| {
            DateTime::parse_from_rfc3339("2027-01-01T00:00:00Z").unwrap().with_timezone(&Utc) + Duration::days(days)
        };
        let valid = judge("enterprise", &Official, installed("Mercy 365"), at(0));
        assert_eq!((valid.state, valid.days_left, valid.banner.as_deref()), (LicenseState::Valid, Some(365), None));
        let ending = judge("enterprise", &Official, installed("Mercy 365"), at(340));
        assert_eq!(ending.state, LicenseState::Ending);
        assert!(ending.banner.unwrap().contains("The license for Mercy ends on 2028-01-01"));
        let lapsed = judge("enterprise", &Official, installed("Mercy 365"), at(366));
        assert_eq!((lapsed.state, lapsed.days_left), (LicenseState::Lapsed, Some(-1)));
        assert!(lapsed.banner.unwrap().contains("keeps running"), "nothing stops messages");
        let forever = judge("enterprise", &Official, installed("Mercy never"), at(9999));
        assert_eq!((forever.state, forever.days_left), (LicenseState::Valid, None));
    }

    #[test]
    fn a_file_this_build_refuses_is_said_and_none_is_quiet() {
        let now = Utc::now();
        let refused = judge("enterprise", &Official, installed("refuse"), now);
        assert_eq!((refused.state, refused.refused.as_deref()), (LicenseState::Refused, Some("not signed by our key")));
        assert!(refused.banner.is_some() && refused.license.is_none());
        let none = judge("enterprise", &Official, None, now);
        assert_eq!((none.state, none.banner, none.installed_by), (LicenseState::None, None, None));
        // The community edition reads no file, even one the official build left.
        let community = extensions::Extensions::community();
        let left = judge("community", community.licenses.as_ref(), installed("Mercy 365"), now);
        assert_eq!((left.state, left.takes_licenses, left.banner), (LicenseState::None, false, None));
        assert_eq!(left.installed_by.as_deref(), Some("ann"), "who installed it is still said");
    }
}
