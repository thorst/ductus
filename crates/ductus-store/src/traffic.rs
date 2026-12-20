//! What an interface received lately, lane by lane and key by key (1.2.7, Hotspots' Traffic):
//! read when someone asks, never in the background.

use crate::Store;
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};

/// One message as received, for counting: its lane and ordering key.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Arrival {
    pub lane: i32,
    /// None without an ordering key; `""` when it read empty.
    pub key: Option<String>,
    pub received_at: DateTime<Utc>,
}

/// Which cluster member reads a lane (`lane_leases`), and on which host it runs.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Reader {
    pub lane: i32,
    pub instance: String,
    pub host: String,
}

impl Store {
    /// The interface's latest `last` messages, newest first: an index scan of
    /// `messages_by_interface` per partition (as the message browser's newest page), reading each
    /// row's lane and key. Measured on the soak's database (1,001 interfaces, ~11 GB a day): the
    /// busiest feed's latest 10,000 (4 minutes of it) in 17 ms (41 ms the first time), a quiet
    /// feed's latest 1,000 in 3 ms, but its latest 10,000 reached 3 days back into partitions not
    /// in memory: 5.6 s from disk.
    pub async fn recent_arrivals(&self, interface: &str, last: i64) -> Result<Vec<Arrival>> {
        sqlx::query_as(
            "SELECT partition_key AS lane, ordering_key AS key, received_at FROM messages
             WHERE interface = $1 ORDER BY id DESC LIMIT $2",
        )
        .bind(interface)
        .bind(last)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("reading what interface `{interface}` received lately"))
    }

    /// Who reads each of the interface's lanes, in a cluster (lanes nobody reads yet aren't
    /// listed; an engine on its own has none).
    pub async fn lane_readers(&self, interface: &str) -> Result<Vec<Reader>> {
        sqlx::query_as(
            "SELECT l.lane, l.instance, e.host FROM lane_leases l JOIN engines e USING (instance)
             WHERE l.interface = $1 ORDER BY l.lane",
        )
        .bind(interface)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("reading who reads interface `{interface}`'s lanes"))
    }
}
