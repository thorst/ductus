-- Upgrade: replay from the archive (1.3.7, the official build): archived messages queued again as new messages, each recorded here with the message it came from.
-- Heavy: none: a new table.

-- One row per message a replay queued: the archived original (its interface, id and
-- `received_at`, as `archive_index` has them) and the new message (`copy_id`, `copy_received_at`
-- in `messages`), with the interface it went to (the original's, or another one named). The
-- message's page reads it by the copy; a replay's dry run counts what was replayed before by the
-- original. Kept as long as the audit log (`audit.keep`, trimmed with it), like
-- `message_actions`: the copy's own row goes with its retention, this record of where it came
-- from stays.
CREATE TABLE archive_replays (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at timestamptz NOT NULL DEFAULT now(),
    interface text NOT NULL,
    message_id bigint NOT NULL,
    received_at timestamptz NOT NULL,
    to_interface text NOT NULL,
    copy_id bigint NOT NULL,
    copy_received_at timestamptz NOT NULL,
    audit_id bigint
);

CREATE INDEX archive_replays_by_original ON archive_replays (interface, message_id, received_at);
CREATE INDEX archive_replays_by_copy ON archive_replays (copy_id);
CREATE INDEX archive_replays_by_at ON archive_replays (at);
