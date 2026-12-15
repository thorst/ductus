//! Deployments scheduled for a time (`ductus deploy --at`, 1.1.4): the request as asked, who
//! asked and why, and what came of it. The engine holding the environment keeps the next one's
//! time in memory and claims it when it's due (`claim_scheduled`), so two engines never both run
//! it and nothing polls the table.

use crate::Store;
use crate::audit::{self, Audit};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

/// One scheduled deployment.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct Scheduled {
    pub id: i32,
    pub environment: String,
    pub project: String,
    pub at: DateTime<Utc>,
    /// The deploy request (`POST /deployments`'s body), its release resolved when it was scheduled.
    pub request: serde_json::Value,
    pub by_name: String,
    pub user_id: Option<i32>,
    pub token_id: Option<i32>,
    pub reason: Option<String>,
    pub made_at: DateTime<Utc>,
    /// `waiting`, `running`, `done`, `failed`, `missed` or `cancelled`.
    pub state: String,
    pub ended_at: Option<DateTime<Utc>>,
    /// What happened, in a sentence (the deploy's outcome, why it was missed, who cancelled it).
    pub outcome: Option<String>,
    /// The deployment it made.
    pub deployment: Option<i32>,
    /// Who cancelled it.
    pub ended_by: Option<String>,
}

/// A deployment to schedule.
#[derive(Debug, Clone, Copy)]
pub struct NewScheduled<'a> {
    pub environment: &'a str,
    pub project: &'a str,
    pub at: DateTime<Utc>,
    pub request: &'a serde_json::Value,
    pub by_name: &'a str,
    pub user_id: Option<i32>,
    pub token_id: Option<i32>,
    pub reason: Option<&'a str>,
}

const COLUMNS: &str =
    "id, environment, project, at, request, by_name, user_id, token_id, reason, made_at, state, ended_at,
     outcome, deployment, ended_by";

impl Store {
    /// Schedule a deployment, with its audit row (`release.schedule`) in the same transaction.
    pub async fn schedule_deployment(&self, s: &NewScheduled<'_>, audit: &Audit<'_>) -> Result<Scheduled> {
        let mut tx = self.pool.begin().await.context("starting transaction")?;
        let sql = format!(
            "INSERT INTO scheduled_deployments (environment, project, at, request, by_name, user_id, token_id, reason)
             VALUES ($1, $2, $3, $4::text::jsonb, $5, $6, $7, $8) RETURNING {COLUMNS}"
        );
        let row: Scheduled = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(s.environment)
            .bind(s.project)
            .bind(s.at)
            .bind(s.request.to_string())
            .bind(s.by_name)
            .bind(s.user_id)
            .bind(s.token_id)
            .bind(s.reason)
            .fetch_one(&mut *tx)
            .await
            .context("scheduling the deployment")?;
        audit::insert(&mut tx, audit).await?;
        tx.commit().await.context("committing the schedule")?;
        Ok(row)
    }

    /// `project`'s scheduled deployments in `environment`: every waiting one, then up to `ended` of the latest
    /// that ended (ran, failed, were missed or cancelled), each list by time.
    pub async fn scheduled_deployments(&self, environment: &str, project: &str, ended: i64) -> Result<Vec<Scheduled>> {
        let sql = format!(
            "(SELECT {COLUMNS} FROM scheduled_deployments WHERE environment = $1 AND project = $2 AND state IN ('waiting', 'running')
              ORDER BY at, id)
             UNION ALL
             (SELECT {COLUMNS} FROM scheduled_deployments WHERE environment = $1 AND project = $2 AND state NOT IN ('waiting', 'running')
              ORDER BY at DESC, id DESC LIMIT $3)"
        );
        sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(environment)
            .bind(project)
            .bind(ended)
            .fetch_all(&self.pool)
            .await
            .context("reading the scheduled deployments")
    }

    /// The next waiting deployment of `project` in `environment`, the soonest first.
    pub async fn next_scheduled(&self, environment: &str, project: &str) -> Result<Option<Scheduled>> {
        let sql = format!(
            "SELECT {COLUMNS} FROM scheduled_deployments WHERE environment = $1 AND project = $2 AND state = 'waiting'
             ORDER BY at, id LIMIT 1"
        );
        sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(environment)
            .bind(project)
            .fetch_optional(&self.pool)
            .await
            .context("reading the next scheduled deployment")
    }

    /// Take a waiting deployment to run it: true when this caller got it (it was still waiting),
    /// so of two engines only one runs it.
    pub async fn claim_scheduled(&self, id: i32) -> Result<bool> {
        let claimed =
            sqlx::query("UPDATE scheduled_deployments SET state = 'running' WHERE id = $1 AND state = 'waiting'")
                .bind(id)
                .execute(&self.pool)
                .await
                .context("claiming the scheduled deployment")?;
        Ok(claimed.rows_affected() == 1)
    }

    /// Say how a deployment ended: `done`, `failed` or `missed` (with its audit row, if any).
    pub async fn finish_scheduled(
        &self,
        id: i32,
        state: &str,
        outcome: &str,
        deployment: Option<i32>,
        audit: Option<&Audit<'_>>,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await.context("starting transaction")?;
        sqlx::query(
            "UPDATE scheduled_deployments SET state = $2, outcome = $3, deployment = $4, ended_at = now()
         WHERE id = $1 AND state IN ('running', 'waiting')",
        )
        .bind(id)
        .bind(state)
        .bind(outcome)
        .bind(deployment)
        .execute(&mut *tx)
        .await
        .context("recording how the scheduled deployment ended")?;
        if let Some(audit) = audit {
            audit::insert(&mut tx, audit).await?;
        }
        tx.commit().await.context("committing")?;
        Ok(())
    }

    /// Cancel a waiting deployment of `environment` (`release.unschedule` in the same
    /// transaction). None: no such deployment waits there (it ran, or was cancelled already).
    pub async fn cancel_scheduled(
        &self,
        id: i32,
        environment: &str,
        by: &str,
        audit: &Audit<'_>,
    ) -> Result<Option<Scheduled>> {
        let mut tx = self.pool.begin().await.context("starting transaction")?;
        let sql = format!(
            "UPDATE scheduled_deployments SET state = 'cancelled', ended_at = now(), ended_by = $3,
                    outcome = 'cancelled by ' || $3
             WHERE id = $1 AND environment = $2 AND state = 'waiting' RETURNING {COLUMNS}"
        );
        let row: Option<Scheduled> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
            .bind(id)
            .bind(environment)
            .bind(by)
            .fetch_optional(&mut *tx)
            .await
            .context("cancelling the scheduled deployment")?;
        if row.is_some() {
            audit::insert(&mut tx, audit).await?;
        }
        tx.commit().await.context("committing")?;
        Ok(row)
    }

    /// Deployments still marked running though they began over `older_secs` ago: the engine running
    /// one stopped before it could say how it ended. Marked failed; returns how many.
    pub async fn fail_stranded_scheduled(&self, environment: &str, project: &str, older_secs: f64) -> Result<u64> {
        let done = sqlx::query(
            "UPDATE scheduled_deployments SET state = 'failed', ended_at = now(),
                    outcome = 'the engine running it stopped before it ended: see the deployments and the audit log'
             WHERE environment = $1 AND project = $2 AND state = 'running' AND at < now() - make_interval(secs => $3)",
        )
        .bind(environment)
        .bind(project)
        .bind(older_secs)
        .execute(&self.pool)
        .await
        .context("closing scheduled deployments left running")?;
        Ok(done.rows_affected())
    }
}
