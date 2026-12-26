-- Upgrade: the archive's windows (1.3.3): how long its payloads and index rows are kept, per interface and by message type and status; what passed them is deleted daily and a month past them dropped whole.
-- Heavy: none: the archive's tables are new in 1.3 (empty on any database a released engine has used), and the columns added carry no rewrite.

-- The windows applied to each interface's archive, as JSON: `{"payloads": days|null, "index":
-- days|null, "rules": [{"type": "ADT^A08"|null, "status": 1|null, "payloads": …, "index": …}]}`,
-- null meaning forever; the first rule a message matches decides. NULL: everything kept forever
-- (`archive: true`, and every archive 1.3.1 wrote). `policy_waiting`: windows configured since
-- that would delete sooner than the applied ones, waiting for `ductus retention confirm`
-- (nothing is deleted from the interface's archive meanwhile). `purged_at`: the last daily
-- purge; NULL (new windows) makes the next one look at the whole archive once.
ALTER TABLE archive_progress
    ADD COLUMN policy jsonb,
    ADD COLUMN policy_waiting jsonb,
    ADD COLUMN policy_changed_at timestamptz,
    ADD COLUMN purged_at timestamptz;

-- A message whose payload window is 0 is archived without it: its index row names no segment.
ALTER TABLE archive_index ALTER COLUMN segment_id DROP NOT NULL;

-- What's in a segment, so its payload window can be read without its index rows: each message
-- type and status in it once, as `ADT^A08|1` (`|1` alone: no type). Written by 1.3.3; empty for
-- 1.3.1's, which are kept as long as the longest window of their interface.
ALTER TABLE archive_segments ADD COLUMN kinds text[] NOT NULL DEFAULT '{}';

-- Each interface's part of each archive month, counted as written and as purged (the archive is
-- never counted by scanning it). A month goes whole once every interface in it is past its index
-- windows there.
CREATE TABLE archive_months (
    month date NOT NULL,
    interface text NOT NULL,
    messages bigint NOT NULL DEFAULT 0,
    segments bigint NOT NULL DEFAULT 0,
    raw_bytes bigint NOT NULL DEFAULT 0,
    stored_bytes bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (month, interface)
);
INSERT INTO archive_months (month, interface, messages, segments, raw_bytes, stored_bytes)
SELECT date_trunc('month', received_from AT TIME ZONE 'UTC')::date, interface, sum(messages), count(*), sum(raw_bytes),
       sum(octet_length(data))
FROM archive_segments GROUP BY 1, 2;

-- The daily purge finds a day's rows by time: a BRIN index, a few pages per month, since the
-- archive writes in time order.
CREATE INDEX archive_index_by_time ON archive_index USING brin (received_at);
CREATE INDEX archive_segments_by_time ON archive_segments USING brin (received_to);
