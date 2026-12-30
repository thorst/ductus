-- Upgrade: the audit log says what the engine deletes and moves (1.3.9): each batch adds to a tally in its own transaction, and the log's row is written from it. The cold tier's settings as last applied are kept, so a change can be recorded.
-- Heavy: none: a small new table and a column without a default.

-- What was deleted, moved or locked since the audit log last said so, per interface: a batch adds
-- to it in the transaction that did the work, so an engine killed halfway loses no count. Writing
-- the audit row clears it in the same transaction.
CREATE TABLE lifecycle_tallies (
    interface text NOT NULL,
    -- retention (messages a shorter retention deleted), windows (the archive's daily purge), move,
    -- lock and objects (the cold tier's).
    kind text NOT NULL,
    -- The cold store; '' where there is none.
    store text NOT NULL DEFAULT '',
    messages bigint NOT NULL DEFAULT 0,
    segments bigint NOT NULL DEFAULT 0,
    bytes bigint NOT NULL DEFAULT 0,
    objects bigint NOT NULL DEFAULT 0,
    locked bigint NOT NULL DEFAULT 0,
    lock_until timestamptz,
    oldest timestamptz,
    newest timestamptz,
    -- When the first of it was counted. NULL: nothing to say.
    since timestamptz,
    -- When the audit log last said it.
    logged_at timestamptz,
    PRIMARY KEY (interface, kind, store)
);

-- `archive.cold` as last applied (`{"store", "after", "lock"}`). NULL: none.
ALTER TABLE archive_progress ADD COLUMN cold_policy jsonb;
