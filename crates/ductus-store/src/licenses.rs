//! License files (`ductus license install`, 1.2.1): each file as it was installed, the newest in
//! force. The store keeps the bytes only: what a file grants is read from it again each time by
//! the build that runs (`ductus_runtime::extensions::Licenses`), so a file can't say more here
//! than its signature does, and every engine on the database sees the same one.

use crate::Store;
use crate::audit::{self, Audit};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

/// A license file as installed.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InstalledLicense {
    /// The license's own id, as its file says (`lic_…`).
    pub id: String,
    pub file: Vec<u8>,
    pub installed_at: DateTime<Utc>,
    pub installed_by: String,
}

impl Store {
    /// Keep `file` (license `id`, already checked by the caller) as the one in force, with its
    /// audit row (`license.install`) in the same transaction. Earlier files stay, for the record.
    pub async fn install_license(&self, id: &str, file: &[u8], audit: &Audit<'_>) -> Result<InstalledLicense> {
        let mut tx = self.pool.begin().await.context("starting transaction")?;
        let row: InstalledLicense = sqlx::query_as(
            "INSERT INTO licenses (id, file, installed_by) VALUES ($1, $2, $3)
             RETURNING id, file, installed_at, installed_by",
        )
        .bind(id)
        .bind(file)
        .bind(audit.by.name)
        .fetch_one(&mut *tx)
        .await
        .context("storing the license file")?;
        audit::insert(&mut tx, audit).await?;
        tx.commit().await.context("committing the license file")?;
        Ok(row)
    }

    /// The license file in force: the newest installed. None: none ever was.
    pub async fn license(&self) -> Result<Option<InstalledLicense>> {
        sqlx::query_as("SELECT id, file, installed_at, installed_by FROM licenses ORDER BY seq DESC LIMIT 1")
            .fetch_optional(&self.pool)
            .await
            .context("reading the license file")
    }
}
