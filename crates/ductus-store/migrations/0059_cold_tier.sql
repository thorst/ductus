-- Upgrade: the archive's cold tier (1.3.6, the official build): segments past an interface's `archive.cold.after` move to an object store (S3, Azure Blob, a folder); their rows and the index stay here.
-- Heavy: none: columns added without a rewrite, and a new table.

-- A segment in the cold tier keeps its row (the index points at it, and the purge counts it):
-- `format` 2, `data` empty, and where its bytes are: the store's name in ductus.yaml's
-- `cold_stores` and the object's key in it (`<interface>/<yyyy-mm>/<id>.dseg`), with the object's
-- size. The object holds exactly what `data` held (format 1: one zstd frame). `data` stays NOT
-- NULL: an engine older than 1.3.6 reads format 2 as "newer than this engine reads", never as a
-- NULL it can't decode.
ALTER TABLE archive_segments
    ADD COLUMN cold_store text,
    ADD COLUMN cold_key text,
    ADD COLUMN cold_bytes integer;

-- How much of each interface's archive (and each archive month) is in the cold tier, counted as
-- segments move and as they're purged. `stored_bytes` keeps counting the whole archive, both
-- tiers; what's in Postgres is `stored_bytes - cold_bytes`.
ALTER TABLE archive_progress
    ADD COLUMN cold_segments bigint NOT NULL DEFAULT 0,
    ADD COLUMN cold_bytes bigint NOT NULL DEFAULT 0;
ALTER TABLE archive_months
    ADD COLUMN cold_segments bigint NOT NULL DEFAULT 0,
    ADD COLUMN cold_bytes bigint NOT NULL DEFAULT 0;

-- Objects whose segments the purge (or a month's drop) deleted, waiting to be deleted from their
-- store: written in the purge's transaction, so none is forgotten; deleted by the cold tier's task,
-- which keeps a failure's reason here and tries again (`ductus retention` lists what waits).
CREATE TABLE archive_cold_deletes (
    cold_store text NOT NULL,
    cold_key text NOT NULL,
    queued_at timestamptz NOT NULL DEFAULT now(),
    attempts integer NOT NULL DEFAULT 0,
    tried_at timestamptz,
    last_error text,
    PRIMARY KEY (cold_store, cold_key)
);

-- An engine of 1.3.6 or later says so: its purge queues a cold segment's object for deletion.
-- Older engines' rows keep `false`, and segments move only while no running engine says `false`
-- (an older engine's purge would delete a cold segment's row and leave its object behind).
ALTER TABLE engines ADD COLUMN cold_tier boolean NOT NULL DEFAULT false;
