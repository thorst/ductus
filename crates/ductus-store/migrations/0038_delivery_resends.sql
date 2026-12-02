-- Upgrade: adds a count of how many times each delivery was resent by a person (instant: a column with a constant default rewrites nothing)
-- Heavy: none
--
-- 0.8.10.2: a Ductus link names each message by (stream, lane, id, resend), so that a person's
-- resend of a message the receiver already has is a new message there, while a retry after a
-- lost ack isn't. The resend count is kept on the delivery: `Store::resend` adds one, the queue
-- read returns it.
ALTER TABLE deliveries ADD COLUMN resends integer NOT NULL DEFAULT 0;
