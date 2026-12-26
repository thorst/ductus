//! Search (1.3.4): messages by their key (the MRN, for HL7 by default) or control id (MSH-10),
//! across the hot store and the archive, newest first. Each side is one index lookup
//! (`messages_by_key` / `messages_by_control_id`, migration 0056; `archive_index_by_key` /
//! `archive_index_by_control_id`, 0053), narrowed by interface, status and dates; the two are
//! merged, a message in both shown once. Nothing is scanned: without a key or a control id there's
//! nothing to search by (browsing an interface is `Store::browse`'s).

use anyhow::{Context, Result, bail};
use chrono::{DateTime, Utc};
use sqlx::{Postgres, QueryBuilder};

use crate::{Status, Store};

/// What to search for: a key or a control id (or both), narrowed by the rest.
#[derive(Debug, Clone, Default)]
pub struct Search {
    /// The ordering key's value (the MRN, for HL7 by default), exactly.
    pub key: Option<String>,
    /// MSH-10, exactly.
    pub control_id: Option<String>,
    pub interface: Option<String>,
    pub status: Option<Status>,
    /// Received at or after.
    pub from: Option<DateTime<Utc>>,
    /// Received before.
    pub to: Option<DateTime<Utc>>,
    /// The page after this one (the last result's `received_at` and `id`).
    pub before: Option<(DateTime<Utc>, i64)>,
    pub limit: i64,
}

/// A message a search found.
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub struct Found {
    pub id: i64,
    pub received_at: DateTime<Utc>,
    pub interface: String,
    #[sqlx(try_from = "i16")]
    pub status: Status,
    pub ordering_key: Option<String>,
    pub control_id: Option<String>,
    /// Its size as received, in bytes.
    pub size: i32,
    /// MSH-9's code and event (`ADT^A08`), when it's archived (the hot store doesn't keep it).
    #[sqlx(default)]
    pub message_type: Option<String>,
    /// In the hot store (the console, resends, its deliveries).
    #[sqlx(default)]
    pub hot: bool,
    /// In the archive.
    #[sqlx(default)]
    pub archived: bool,
    /// Its payload can still be read: from the hot store, or from the archive while its payload
    /// window keeps it (`false` past it: only that it came is kept).
    #[sqlx(default)]
    pub payload_kept: bool,
}

/// At most this many results a page.
pub const SEARCH_LIMIT: i64 = 500;

impl Store {
    /// Messages with `s`'s key or control id, newest first, from the hot store and the archive.
    pub async fn search(&self, s: &Search) -> Result<Vec<Found>> {
        if s.key.as_deref().is_none_or(str::is_empty) && s.control_id.as_deref().is_none_or(str::is_empty) {
            bail!("say what to search for: a key (the MRN, for HL7) or a control id (MSH-10)");
        }
        let limit = s.limit.clamp(1, SEARCH_LIMIT);
        let mut hot = QueryBuilder::<Postgres>::new(
            "SELECT id, received_at, interface, status, ordering_key, control_id, octet_length(payload) AS size,
                    true AS hot, true AS payload_kept
             FROM messages WHERE true",
        );
        filters(&mut hot, s, "id");
        hot.push(" ORDER BY received_at DESC, id DESC LIMIT ").push_bind(limit);
        let mut hot: Vec<Found> =
            hot.build_query_as().fetch_all(&self.pool).await.context("searching the hot store")?;
        let mut archive = QueryBuilder::<Postgres>::new(
            "SELECT message_id AS id, received_at, interface, status, ordering_key, control_id, length AS size,
                    message_type, true AS archived,
                    (segment_id IS NOT NULL
                     AND EXISTS (SELECT 1 FROM archive_segments g WHERE g.id = a.segment_id)) AS payload_kept
             FROM archive_index a WHERE true",
        );
        filters(&mut archive, s, "message_id");
        archive.push(" ORDER BY received_at DESC, message_id DESC LIMIT ").push_bind(limit);
        let archived: Vec<Found> =
            archive.build_query_as().fetch_all(&self.pool).await.context("searching the archive")?;
        // A message in both: the hot copy, said to be archived too (its type from the archive).
        for a in archived {
            match hot.iter_mut().find(|h| h.id == a.id && h.interface == a.interface) {
                Some(h) => {
                    h.archived = true;
                    h.message_type = a.message_type;
                }
                None => hot.push(a),
            }
        }
        hot.sort_by(|a, b| b.received_at.cmp(&a.received_at).then(b.id.cmp(&a.id)));
        hot.truncate(limit as usize);
        Ok(hot)
    }
}

/// `s`'s conditions, on either side (`id`: the message id's column there).
fn filters(q: &mut QueryBuilder<Postgres>, s: &Search, id: &str) {
    if let Some(key) = s.key.as_deref().filter(|k| !k.is_empty()) {
        q.push(" AND ordering_key = ").push_bind(key.to_string());
    }
    if let Some(control_id) = s.control_id.as_deref().filter(|c| !c.is_empty()) {
        q.push(" AND control_id = ").push_bind(control_id.to_string());
    }
    if let Some(interface) = &s.interface {
        q.push(" AND interface = ").push_bind(interface.clone());
    }
    if let Some(status) = s.status {
        q.push(" AND status = ").push_bind(status as i16);
    }
    if let Some(from) = s.from {
        q.push(" AND received_at >= ").push_bind(from);
    }
    if let Some(to) = s.to {
        q.push(" AND received_at < ").push_bind(to);
    }
    if let Some((at, before_id)) = s.before {
        q.push(format!(" AND (received_at, {id}) < (")).push_bind(at).push(", ").push_bind(before_id).push(")");
    }
}
