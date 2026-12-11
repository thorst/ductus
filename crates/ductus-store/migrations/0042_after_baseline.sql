-- Upgrade: removes what no engine since 0.6 uses (three partition functions, `messages.attempts`), and renames the audit action `message.release` to `message.resend` in rows already written
-- Heavy: none
--
-- On a database made by 0041 there's nothing to do: it never had them. On one that 0.9 brought
-- to 0040, this makes it the same as a new one (tests/squash.rs compares the two). 0.9 uses none
-- of it, so going back to 0.9 still works; its web UI shows the renamed rows' action as written.
--
-- Dropping a column rewrites nothing (the catalog only: milliseconds), but needs `messages` and
-- its partitions to itself for that moment, so like 0027 it waits at most 2 s for queries already
-- reading it and then gives up, changing nothing (`migrations::refusal` says what holds it). The
-- audit rows are found by `audit_log_action`: a resend is rare, so few rows.

SET LOCAL lock_timeout = '2s';

DROP FUNCTION IF EXISTS ductus_ensure_partitions(integer);
DROP FUNCTION IF EXISTS ductus_ensure_message_partitions(integer);
DROP FUNCTION IF EXISTS ductus_ensure_delivery_partitions();

ALTER TABLE messages DROP COLUMN IF EXISTS attempts;

UPDATE audit_log SET action = 'message.resend' WHERE action = 'message.release';
