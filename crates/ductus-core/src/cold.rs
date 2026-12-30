//! The archive's cold tier (1.3.6, the official build): `cold_stores:` in ductus.yaml names the
//! object stores, and `archive: { cold: { after, store } }` (an interface's, or ductus.yaml's for
//! every archiving interface) moves segments older than `after` there.
//!
//! ```yaml
//! cold_stores:
//!   offsite:
//!     s3: { bucket: hospital-ductus-archive, region: us-east-2,
//!           access_key: "${secret:ARCHIVE_S3_KEY}", secret_key: "${secret:ARCHIVE_S3_SECRET}" }
//!   nas:
//!     folder: { path: /mnt/archive/ductus }
//! archive:
//!   cold: { after: 90d, store: offsite, lock: 7y }
//! ```
//!
//! `lock` (1.3.8, WORM) keeps each segment's object from being changed or deleted until its date,
//! by the store's own lock (S3 Object Lock, Azure's immutability policies).

use anyhow::{Result, bail};
use serde::Deserialize;
use std::collections::BTreeMap;

/// `archive.cold`: when an interface's archived segments move to the cold tier, and where.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ColdPolicy {
    /// How old a segment's newest message must be before the segment moves: a length in days,
    /// weeks, months or years, at least `1d`. Searches and reads of what's older fetch an object
    /// a segment from the store (milliseconds on a LAN, more over the internet), so pick a length
    /// past which people rarely look. Shorter than the interface's `payloads`, or nothing would
    /// ever move (payloads past that window are deleted instead). Required. Example: `after: 90d`.
    #[cfg_attr(test, schemars(with = "crate::schema::shapes::KeepFor"))]
    pub after: crate::archive::KeepFor,
    /// The store to move them to: a name in ductus.yaml's `cold_stores`. Required. Example:
    /// `store: offsite`.
    pub store: String,
    /// Lock each segment's object in the store (WORM, 1.3.8) until its newest message is this
    /// old: until then nobody can change or delete it, neither Ductus nor the account's
    /// administrator, and **the lock can't be undone or shortened**. Needs an S3 bucket with Object
    /// Lock on, or an Azure container with version-level immutability (a `folder` can't lock).
    /// Longer than `after`, and at most as long as the payloads are kept (a rule's too). Turned on
    /// or lengthened later, it locks what already moved to this store too. Default: none
    /// (objects aren't locked). Example: `lock: 7y`.
    #[serde(default)]
    #[cfg_attr(test, schemars(with = "Option<crate::schema::shapes::KeepFor>"))]
    pub lock: Option<crate::archive::KeepFor>,
}

impl ColdPolicy {
    /// `after` in days (at least 1).
    pub fn after_days(&self) -> u32 {
        self.after.days().unwrap_or(u32::MAX).max(1)
    }

    /// `lock` in days.
    pub fn lock_days(&self) -> Option<u32> {
        self.lock.and_then(|l| l.days())
    }

    /// In a line, for `ductus retention`: `after 90d to offsite, locked for 7y`.
    pub fn describe(&self) -> String {
        let lock = self.lock.map(|l| format!(", locked for {l}")).unwrap_or_default();
        format!("after {} to {}{lock}", self.after, self.store)
    }

    /// What's wrong with it beside the interface's `windows`: a sentence each.
    pub fn problems(&self, windows: &crate::archive::Windows) -> Vec<String> {
        let payloads = windows.payloads;
        let mut out = self.lock_problems(windows);
        match self.after.days() {
            None => out.push(
                "archive.cold.after is `forever`, so nothing would move: give a length (`90d`), or remove `cold`"
                    .into(),
            ),
            Some(0) => out.push("archive.cold.after must be at least `1d`".into()),
            Some(d) => {
                if payloads.days().is_some_and(|p| p <= d) {
                    out.push(format!(
                        "archive.cold.after is {} but payloads are kept only {payloads}: they're deleted before they'd \
                         move, so nothing would; make `after` shorter than `payloads`, or remove `cold`",
                        self.after
                    ));
                }
            }
        }
        if self.store.trim().is_empty() {
            out.push("archive.cold.store names no store: give one of ductus.yaml's `cold_stores`".into());
        }
        out
    }

    /// What's wrong with `lock` beside the interface's `windows`.
    fn lock_problems(&self, windows: &crate::archive::Windows) -> Vec<String> {
        let Some(lock) = self.lock else { return Vec::new() };
        let Some(days) = lock.days() else {
            return vec![
                "archive.cold.lock is `forever`, but a store's lock needs a date: give a length (`7y`)".into(),
            ];
        };
        let mut out = Vec::new();
        if self.after.days().is_some_and(|after| days <= after) {
            out.push(format!(
                "archive.cold.lock is {lock} but segments move only after {}: the lock would be over before it's \
                 set; make `lock` longer than `after`",
                self.after
            ));
        }
        let shorter = |what: &str, kept: crate::archive::KeepFor| {
            format!(
                "archive.cold.lock is {lock} but {what} keeps payloads only {kept}: a locked segment can't be deleted \
                 before its date; make `payloads` at least `lock`, or `lock` shorter"
            )
        };
        if !windows.payloads.at_least(lock) {
            out.push(shorter("the archive", windows.payloads));
        }
        for (n, rule) in windows.rules.iter().enumerate() {
            // `payloads: 0` is never in a segment, so nothing of it is locked.
            if rule.payloads.days() != Some(0) && !rule.payloads.at_least(lock) {
                out.push(shorter(&format!("archive rule {}", n + 1), rule.payloads));
            }
        }
        out
    }
}

/// `cold_stores:` in ductus.yaml: object stores by name, for `archive.cold.store`.
pub type ColdStores = BTreeMap<String, ColdStoreConfig>;

/// One store of the cold tier: S3 (or S3-compatible: MinIO, Wasabi, Ceph), Azure Blob Storage, or
/// a folder (a mounted NAS share). Exactly one of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct ColdStoreConfig {
    /// Amazon S3, or a store that speaks its protocol (give its `endpoint`). Example: `s3: {
    /// bucket: hospital-ductus-archive, region: us-east-2 }`.
    #[serde(default)]
    pub s3: Option<S3Store>,
    /// Azure Blob Storage. Example: `azure: { account: hospitalarchive, container: ductus, key:
    /// "${secret:ARCHIVE_AZURE_KEY}" }`.
    #[serde(default)]
    pub azure: Option<AzureStore>,
    /// A folder on the engine's server, such as a mounted NAS share: every engine on the database
    /// must see the same folder at the same path. Example: `folder: { path: /mnt/archive/ductus }`.
    #[serde(default)]
    pub folder: Option<FolderStore>,
}

/// The kind of store a `ColdStoreConfig` gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColdStoreKind<'a> {
    S3(&'a S3Store),
    Azure(&'a AzureStore),
    Folder(&'a FolderStore),
}

impl ColdStoreConfig {
    /// The one kind it gives (`None`: none, or more than one: `problems` says so).
    pub fn kind(&self) -> Option<ColdStoreKind<'_>> {
        let given = [
            self.s3.as_ref().map(ColdStoreKind::S3),
            self.azure.as_ref().map(ColdStoreKind::Azure),
            self.folder.as_ref().map(ColdStoreKind::Folder),
        ];
        let mut given = given.into_iter().flatten();
        match (given.next(), given.next()) {
            (Some(k), None) => Some(k),
            _ => None,
        }
    }

    /// Where it is, without credentials: `s3://bucket/prefix`, `azure://account/container`,
    /// `/mnt/archive`.
    pub fn describe(&self) -> String {
        let prefix = |p: &Option<String>| p.as_deref().map(|p| format!("/{}", p.trim_matches('/'))).unwrap_or_default();
        match self.kind() {
            Some(ColdStoreKind::S3(s)) => format!("s3://{}{}", s.bucket, prefix(&s.prefix)),
            Some(ColdStoreKind::Azure(a)) => format!("azure://{}/{}{}", a.account, a.container, prefix(&a.prefix)),
            Some(ColdStoreKind::Folder(f)) => f.path.clone(),
            None => "?".into(),
        }
    }
}

/// `cold_stores.<name>.s3`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct S3Store {
    /// The bucket, made beforehand (the engine doesn't make it). Required. Example: `bucket:
    /// hospital-ductus-archive`.
    pub bucket: String,
    /// The bucket's region. Default: `AWS_REGION` from the engine's environment, else `us-east-1`.
    /// Example: `region: us-east-2`.
    #[serde(default)]
    pub region: Option<String>,
    /// The address of an S3-compatible store (MinIO, Wasabi, Ceph): `https://minio.hospital.org:9000`.
    /// An `http://` address is allowed (inside a hospital network), and sends the archive
    /// unencrypted: use it only where that network is trusted. Default: Amazon's. Example:
    /// `endpoint: https://s3.wasabisys.com`.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// The access key's id, from a secret. Give both keys or neither: without them the engine uses
    /// what its environment provides (`AWS_ACCESS_KEY_ID`, an instance's or a pod's role).
    /// Default: none. Example: `access_key: "${secret:ARCHIVE_S3_KEY}"`.
    #[serde(default)]
    pub access_key: Option<String>,
    /// The secret access key, from a secret. Default: none. Example: `secret_key:
    /// "${secret:ARCHIVE_S3_SECRET}"`.
    #[serde(default)]
    pub secret_key: Option<String>,
    /// A folder inside the bucket to keep the archive under, so one bucket can serve several
    /// sites. Default: none (the bucket's top). Example: `prefix: prod`.
    #[serde(default)]
    pub prefix: Option<String>,
}

/// `cold_stores.<name>.azure`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct AzureStore {
    /// The storage account's name. Required. Example: `account: hospitalarchive`.
    pub account: String,
    /// The container, made beforehand (the engine doesn't make it). Required. Example: `container:
    /// ductus`.
    pub container: String,
    /// The account's access key, from a secret. Default: none (the engine's environment provides
    /// the sign-in: `AZURE_STORAGE_ACCOUNT_KEY`, a managed identity). Example: `key:
    /// "${secret:ARCHIVE_AZURE_KEY}"`.
    #[serde(default)]
    pub key: Option<String>,
    /// The address of the Blob service when it isn't Azure's public one (a sovereign cloud, or the
    /// Azurite emulator for a test: `http://127.0.0.1:10000/devstoreaccount1`). Default: Azure's.
    /// Example: `endpoint: https://hospitalarchive.blob.core.usgovcloudapi.net`.
    #[serde(default)]
    pub endpoint: Option<String>,
    /// A folder inside the container to keep the archive under. Default: none. Example: `prefix:
    /// prod`.
    #[serde(default)]
    pub prefix: Option<String>,
}

/// `cold_stores.<name>.folder`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[cfg_attr(test, derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct FolderStore {
    /// The folder, made beforehand, which the engine's account may write: an absolute path
    /// (`/mnt/archive/ductus`, `\\nas\archive\ductus` on Windows). Required. Example: `path:
    /// /mnt/archive/ductus`.
    pub path: String,
}

/// What's wrong with the stores: a sentence each.
pub fn problems(stores: &ColdStores) -> Vec<String> {
    let mut out = Vec::new();
    for (name, store) in stores {
        let which = format!("cold_stores.{name}");
        if name.trim().is_empty() || name.contains(char::is_whitespace) {
            out.push(format!("{which}: a store's name is one word (`offsite`, `nas`)"));
        }
        match store.kind() {
            None => out.push(format!("{which}: give exactly one of `s3`, `azure` or `folder`")),
            Some(ColdStoreKind::S3(s)) => {
                if s.bucket.trim().is_empty() {
                    out.push(format!("{which}.s3.bucket is empty"));
                }
                if s.access_key.is_some() != s.secret_key.is_some() {
                    out.push(format!(
                        "{which}.s3: give both `access_key` and `secret_key`, or neither (the environment's sign-in)"
                    ));
                }
                if let Some(e) = &s.endpoint
                    && !(e.starts_with("https://") || e.starts_with("http://"))
                {
                    out.push(format!("{which}.s3.endpoint `{e}` should start with https:// (or http://)"));
                }
            }
            Some(ColdStoreKind::Azure(a)) => {
                if a.account.trim().is_empty() || a.container.trim().is_empty() {
                    out.push(format!("{which}.azure: `account` and `container` are both required"));
                }
            }
            Some(ColdStoreKind::Folder(f)) => {
                if !(std::path::Path::new(&f.path).is_absolute()
                    || f.path.starts_with('/')
                    || f.path.starts_with("\\\\"))
                {
                    out.push(format!(
                        "{which}.folder.path `{}` must be absolute: every engine reads it from where it runs",
                        f.path
                    ));
                }
            }
        }
    }
    out
}

/// `cold` as an interface uses it, with ductus.yaml's defaults filled in (`windows` too): its store
/// is one of `stores`, and can lock when `lock` asks; or what to do.
pub fn check_used(cold: &ColdPolicy, windows: &crate::archive::Windows, stores: &ColdStores) -> Result<()> {
    check_named(&cold.store, stores)?;
    if cold.lock.is_some() && matches!(stores[&cold.store].kind(), Some(ColdStoreKind::Folder(_))) {
        bail!(
            "archive.cold.lock: store `{}` is a folder, and a folder can't lock its files; use an S3 bucket with Object \
             Lock or an Azure container with version-level immutability, or remove `lock`",
            cold.store
        );
    }
    if let Some(problem) = cold.lock_problems(windows).into_iter().next() {
        bail!("{problem}");
    }
    Ok(())
}

/// `store` named by an interface: one of `stores`, or what to do.
pub fn check_named(store: &str, stores: &ColdStores) -> Result<()> {
    if stores.contains_key(store) {
        return Ok(());
    }
    let known: Vec<&str> = stores.keys().map(String::as_str).collect();
    if known.is_empty() {
        bail!("archive.cold.store `{store}`: ductus.yaml names no `cold_stores`; add `cold_stores: {{ {store}: … }}`");
    }
    bail!("archive.cold.store `{store}` isn't in ductus.yaml's `cold_stores` ({})", known.join(", "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_three_kinds_of_store() {
        let stores: ColdStores = serde_yaml_ng::from_str(
            "offsite: { s3: { bucket: b, region: us-east-2, prefix: prod } }\n\
             az: { azure: { account: a, container: c } }\n\
             nas: { folder: { path: /mnt/archive } }",
        )
        .unwrap();
        assert_eq!(stores["offsite"].describe(), "s3://b/prod");
        assert_eq!(stores["az"].describe(), "azure://a/c");
        assert!(matches!(stores["nas"].kind(), Some(ColdStoreKind::Folder(_))));
        assert!(problems(&stores).is_empty(), "{:?}", problems(&stores));
        let e = serde_yaml_ng::from_str::<ColdStores>("x: { s3: { bucket: b, secret: s } }").unwrap_err().to_string();
        assert!(e.contains("unknown field `secret`"), "{e}");
        let e = serde_yaml_ng::from_str::<ColdStores>("x: { gcs: { bucket: b } }").unwrap_err().to_string();
        assert!(e.contains("unknown field `gcs`"), "{e}");
        let two: ColdStores = serde_yaml_ng::from_str("x: { s3: { bucket: b }, folder: { path: /a } }\ny: {}").unwrap();
        let p = problems(&two);
        assert!(
            p.iter().all(|p| p.ends_with("give exactly one of `s3`, `azure` or `folder`")) && p.len() == 2,
            "{p:?}"
        );
    }

    #[test]
    fn says_what_s_wrong_with_a_store() {
        let stores: ColdStores = serde_yaml_ng::from_str(
            "half: { s3: { bucket: b, access_key: k } }\n\
             rel: { folder: { path: archive } }\n\
             plain: { s3: { bucket: b, endpoint: 'minio:9000' } }",
        )
        .unwrap();
        let p = problems(&stores).join("\n");
        assert!(p.contains("cold_stores.half.s3: give both"), "{p}");
        assert!(p.contains("cold_stores.rel.folder.path `archive` must be absolute"), "{p}");
        assert!(p.contains("cold_stores.plain.s3.endpoint `minio:9000`"), "{p}");
        assert!(check_named("rel", &stores).is_ok());
        let e = check_named("offsite", &stores).unwrap_err().to_string();
        assert!(e.contains("isn't in ductus.yaml's `cold_stores` (half, plain, rel)"), "{e}");
        let e = check_named("offsite", &ColdStores::new()).unwrap_err().to_string();
        assert!(e.contains("names no `cold_stores`"), "{e}");
    }

    #[test]
    fn after_must_come_before_the_payloads_go() {
        let cold = |after: &str| policy(&format!("{{ after: {after}, store: s }}"));
        let year = &windows("{ payloads: 1y }");
        assert!(cold("90d").problems(year).is_empty());
        assert!(cold("90d").problems(&windows("{}")).is_empty());
        assert!(cold("1y").problems(year)[0].contains("deleted before they'd move"));
        assert!(cold("forever").problems(year)[0].contains("nothing would move"));
        assert!(cold("0").problems(year)[0].contains("at least `1d`"));
        assert_eq!(cold("12w").after_days(), 84);
        assert_eq!(cold("90d").describe(), "after 90d to s");
    }

    fn policy(yaml: &str) -> ColdPolicy {
        serde_yaml_ng::from_str(yaml).unwrap()
    }

    fn windows(yaml: &str) -> crate::archive::Windows {
        crate::archive::Windows::resolve(Some(&serde_yaml_ng::from_str(yaml).unwrap()), &Default::default())
    }

    /// A lock nobody could undo is refused where it contradicts something: no date, over before the
    /// move, payloads (a rule's too) to be deleted while locked, a store that can't lock.
    #[test]
    fn a_lock_must_fit_the_windows_and_the_store() {
        let lock = |l: &str| policy(&format!("{{ after: 90d, store: s, lock: {l} }}"));
        let forever = &windows("{}");
        assert!(lock("7y").problems(forever).is_empty());
        assert!(lock("7y").problems(&windows("{ payloads: 7y }")).is_empty(), "as long as the payloads is enough");
        assert_eq!(lock("7y").lock_days(), Some(2557));
        assert_eq!(lock("7y").describe(), "after 90d to s, locked for 7y");
        assert!(lock("forever").problems(forever)[0].contains("needs a date"));
        assert!(lock("90d").problems(forever)[0].contains("over before it's set"));
        assert!(lock("7y").problems(&windows("{ payloads: 1y }"))[0].contains("the archive keeps payloads only 1y"));
        let rules = "{ rules: [{ status: filtered, payloads: 0 }, { type: ADT^A08, payloads: 1y }] }";
        let p = lock("7y").problems(&windows(rules));
        assert!(p.len() == 1 && p[0].contains("archive rule 2 keeps payloads only 1y"), "{p:?}");

        let stores: ColdStores =
            serde_yaml_ng::from_str("s: { s3: { bucket: b } }\nnas: { folder: { path: /mnt/archive } }").unwrap();
        check_used(&lock("7y"), forever, &stores).unwrap();
        let e = check_used(&lock("7y"), &windows("{ payloads: 1y }"), &stores).unwrap_err().to_string();
        assert!(e.contains("can't be deleted before its date"), "{e}");
        let nas = policy("{ after: 90d, store: nas, lock: 7y }");
        let e = check_used(&nas, forever, &stores).unwrap_err().to_string();
        assert!(e.contains("store `nas` is a folder, and a folder can't lock"), "{e}");
        check_used(&policy("{ after: 90d, store: nas }"), forever, &stores).unwrap();
        assert!(check_used(&policy("{ after: 90d, store: gone }"), forever, &stores).is_err());
    }
}
