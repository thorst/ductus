-- Upgrade: adds the archive (1.3.1): interfaces with `archive: true` keep their messages compressed past their retention, in new tables partitioned by month.
-- Heavy: none
-- Nothing is archived until an interface says `archive: true`; until then these tables stay empty
-- and nothing reads them. The format is written down in docs/reference/archive.md: a site can
-- read its archive with the plain `zstd` tool and these tables, without Ductus.

-- Where each archiving interface stands. Everything at or before `after_id` (and received before
-- `through`) is archived, or noted in `archive_skipped` (pending when it was reached). The counts
-- are kept as segments are written, so nothing has to count the archive to say how big it is.
CREATE TABLE archive_progress (
    interface text PRIMARY KEY,
    enabled boolean NOT NULL,
    after_id bigint NOT NULL DEFAULT 0,
    through timestamptz,
    messages bigint NOT NULL DEFAULT 0,
    raw_bytes bigint NOT NULL DEFAULT 0,
    stored_bytes bigint NOT NULL DEFAULT 0,
    segments bigint NOT NULL DEFAULT 0,
    enabled_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- Messages the archive passed while they were pending: archived once they're finished, wherever
-- they are then (their partition, or the held area). Small: what's waiting for a destination.
CREATE TABLE archive_skipped (
    interface text NOT NULL,
    received_at timestamptz NOT NULL,
    message_id bigint NOT NULL,
    PRIMARY KEY (interface, received_at, message_id)
);

-- The segments: one interface's messages of one month, about 1 MB as received, compressed.
-- `data` is one zstd frame (with its content checksum) of each message as `u32` little-endian
-- length then the bytes, in `id` order (`format` 1). Partitioned by the month of its first
-- message. `data` is stored as it is (EXTERNAL: compressing it again would only cost CPU).
CREATE SEQUENCE archive_segments_id_seq;
CREATE TABLE archive_segments (
    id bigint NOT NULL DEFAULT nextval('archive_segments_id_seq'),
    interface text NOT NULL,
    received_from timestamptz NOT NULL,
    received_to timestamptz NOT NULL,
    messages integer NOT NULL,
    raw_bytes integer NOT NULL,
    format smallint NOT NULL,
    data bytea NOT NULL,
    written_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (id, received_from)
) PARTITION BY RANGE (received_from);
ALTER TABLE archive_segments ALTER COLUMN data SET STORAGE EXTERNAL;
ALTER SEQUENCE archive_segments_id_seq OWNED BY archive_segments.id;

-- A row per archived message: what to find it by, and where it is in its segment (`seg_offset`
-- bytes into the uncompressed segment, past its length prefix). Partitioned by month of
-- `received_at`; 164 bytes a row with its two indexes, measured (planning, v1.3-design.md).
CREATE TABLE archive_index (
    received_at timestamptz NOT NULL,
    interface text NOT NULL,
    message_id bigint NOT NULL,
    ordering_key text,
    control_id text,
    status smallint NOT NULL,
    message_type text,
    segment_id bigint NOT NULL,
    seg_offset integer NOT NULL,
    length integer NOT NULL
) PARTITION BY RANGE (received_at);
CREATE INDEX archive_index_by_key ON archive_index (ordering_key, received_at);
CREATE INDEX archive_index_by_control_id ON archive_index (control_id);

-- A month of `archive_segments` or `archive_index` (`archive_segments_202612`), made when the
-- archive first writes into it (one table per transaction, as the held area's).
CREATE FUNCTION ductus_create_archive_partition(tab text, day date) RETURNS text
    LANGUAGE plpgsql
    AS $$
DECLARE
    first date := date_trunc('month', day::timestamp)::date;
    name  text := format('%s_%s', tab, to_char(first, 'YYYYMM'));
BEGIN
    IF tab NOT IN ('archive_segments', 'archive_index') THEN
        RAISE EXCEPTION 'no archive table %', tab;
    END IF;
    IF to_regclass(name) IS NULL THEN
        BEGIN
            EXECUTE format('CREATE TABLE %I PARTITION OF %I FOR VALUES FROM (%L) TO (%L)',
                name, tab, first::timestamp AT TIME ZONE 'UTC', (first + interval '1 month') AT TIME ZONE 'UTC');
            IF tab = 'archive_segments' THEN
                EXECUTE format('ALTER TABLE %I ALTER COLUMN data SET STORAGE EXTERNAL', name);
            END IF;
        EXCEPTION WHEN duplicate_table OR unique_violation THEN
            NULL; -- another session created it first
        END;
    END IF;
    RETURN name;
END;
$$;
