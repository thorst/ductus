//! A local account's second factor (1.0.2): the authenticator app's key, sealed by the caller
//! (`ductus_core::totp`), the last time step whose code was taken, and the recovery codes'
//! hashes. The store never sees a key in the clear, nor a recovery code.

use crate::Store;
use crate::audit::{self, Audit};
use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};

/// Where a person's second factor stands, for them to see.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SecondFactorState {
    /// When it was set up; None: they have none.
    pub at: Option<DateTime<Utc>>,
    /// Recovery codes not used yet.
    pub recovery_left: i32,
    /// A key shown and not yet confirmed, sealed.
    pub pending: Option<Vec<u8>>,
}

impl Store {
    /// Where account `id`'s second factor stands.
    pub async fn second_factor(&self, id: i32) -> Result<SecondFactorState> {
        sqlx::query_as::<_, SecondFactorState>(
            "SELECT CASE WHEN second_factor_key IS NULL THEN NULL ELSE second_factor_at END AS at,
                    cardinality(recovery_codes) AS recovery_left, second_factor_pending AS pending
             FROM users WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .context("reading the second factor")?
        .with_context(|| format!("no user with id {id}"))
    }

    /// Keep a new key (sealed) shown for scanning, until a code from the app confirms it. A key
    /// shown before and not confirmed is replaced. Local accounts only.
    pub async fn start_second_factor(&self, id: i32, sealed: &[u8]) -> Result<()> {
        let done = sqlx::query("UPDATE users SET second_factor_pending = $2 WHERE id = $1 AND source = 'local'")
            .bind(id)
            .bind(sealed)
            .execute(&self.pool)
            .await
            .context("keeping the new key")?;
        if done.rows_affected() == 0 {
            bail!("a second factor is for local accounts: a directory account uses its directory's");
        }
        Ok(())
    }

    /// The key shown (`pending`, as read) was confirmed with the code of time step `step`: it
    /// becomes the account's second factor, with these recovery codes (their hashes), logged as
    /// `audit` in the same transaction. False if the key shown was replaced meanwhile (another
    /// browser started again): nothing changes.
    pub async fn confirm_second_factor(
        &self,
        id: i32,
        pending: &[u8],
        step: i64,
        recovery: &[Vec<u8>],
        audit: &Audit<'_>,
    ) -> Result<bool> {
        let mut tx = self.pool.begin().await.context("setting up the second factor")?;
        let name: Option<String> = sqlx::query_scalar(
            "UPDATE users SET second_factor_key = second_factor_pending, second_factor_pending = NULL,
                    second_factor_at = now(), second_factor_step = $3, recovery_codes = $4
             WHERE id = $1 AND second_factor_pending = $2 RETURNING username",
        )
        .bind(id)
        .bind(pending)
        .bind(step)
        .bind(recovery)
        .fetch_optional(&mut *tx)
        .await
        .context("setting up the second factor")?;
        let Some(name) = name else { return Ok(false) };
        audit::insert(&mut tx, &Audit { subject: Some(&name), ..audit.clone() }).await?;
        tx.commit().await.context("setting up the second factor")?;
        Ok(true)
    }

    /// Take time step `step`'s code for account `id`: false if that step's code, or a later one,
    /// was taken already (a code works once; one seen on someone's screen is spent).
    pub async fn take_second_factor_step(&self, id: i32, step: i64) -> Result<bool> {
        let done = sqlx::query(
            "UPDATE users SET second_factor_step = $2
             WHERE id = $1 AND second_factor_key IS NOT NULL AND (second_factor_step IS NULL OR second_factor_step < $2)",
        )
        .bind(id)
        .bind(step)
        .execute(&self.pool)
        .await
        .context("taking the code")?;
        Ok(done.rows_affected() == 1)
    }

    /// Use the recovery code whose hash is `hash`: how many are left, or None if it isn't one of
    /// theirs (or was used already).
    pub async fn take_recovery_code(&self, id: i32, hash: &[u8]) -> Result<Option<i32>> {
        sqlx::query_scalar(
            "UPDATE users SET recovery_codes = array_remove(recovery_codes, $2)
             WHERE id = $1 AND second_factor_key IS NOT NULL AND $2 = ANY(recovery_codes)
             RETURNING cardinality(recovery_codes)",
        )
        .bind(id)
        .bind(hash)
        .fetch_optional(&self.pool)
        .await
        .context("taking the recovery code")
    }

    /// New recovery codes (their hashes) in place of the ones left, logged as `audit`. False if
    /// the account has no second factor.
    pub async fn new_recovery_codes(&self, id: i32, recovery: &[Vec<u8>], audit: &Audit<'_>) -> Result<bool> {
        let mut tx = self.pool.begin().await.context("making recovery codes")?;
        let name: Option<String> = sqlx::query_scalar(
            "UPDATE users SET recovery_codes = $2 WHERE id = $1 AND second_factor_key IS NOT NULL RETURNING username",
        )
        .bind(id)
        .bind(recovery)
        .fetch_optional(&mut *tx)
        .await
        .context("making recovery codes")?;
        let Some(name) = name else { return Ok(false) };
        audit::insert(&mut tx, &Audit { subject: Some(&name), ..audit.clone() }).await?;
        tx.commit().await.context("making recovery codes")?;
        Ok(true)
    }

    /// Remove account `id`'s second factor (and a key shown and not confirmed), logged as
    /// `audit` with their name: their own choice, an admin's reset, or the server's command
    /// line. Their sessions stay. False if they had none (nothing logged).
    pub async fn remove_second_factor(&self, id: i32, audit: &Audit<'_>) -> Result<bool> {
        let mut tx = self.pool.begin().await.context("removing the second factor")?;
        let name: Option<String> = sqlx::query_scalar(
            "UPDATE users SET second_factor_key = NULL, second_factor_pending = NULL, second_factor_at = NULL,
                    second_factor_step = NULL, recovery_codes = '{}'
             WHERE id = $1 AND (second_factor_key IS NOT NULL OR second_factor_pending IS NOT NULL)
             RETURNING username",
        )
        .bind(id)
        .fetch_optional(&mut *tx)
        .await
        .context("removing the second factor")?;
        let Some(name) = name else { return Ok(false) };
        audit::insert(&mut tx, &Audit { subject: Some(&name), ..audit.clone() }).await?;
        tx.commit().await.context("removing the second factor")?;
        Ok(true)
    }
}
