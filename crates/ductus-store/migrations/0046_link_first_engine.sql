-- Upgrade: remembers where a relayed message's journey began (1.1.7: the link's `meta.origin`).
-- Heavy: none
ALTER TABLE link_received
    ADD COLUMN first_engine text,
    ADD COLUMN first_id bigint,
    ADD COLUMN first_received_at timestamptz;
