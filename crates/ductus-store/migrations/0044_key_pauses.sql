-- Upgrade: adds pauses by key: one patient's (or order's) messages held for a destination, the rest sent
-- Heavy: none
--
-- Two new, empty tables. Deliveries a key pause holds get status 5 (paused), a value older engines
-- never write; an engine before 1.1 going back over a database with paused deliveries leaves them
-- as they are (it reads only status 0 as waiting), and they're sent once a 1.1 engine resumes
-- the key.

CREATE TABLE key_pauses (
    destination_id integer NOT NULL REFERENCES destinations (id) ON DELETE CASCADE,
    -- The ordering key's value as the engine stored it on each message (`messages.ordering_key`).
    key text NOT NULL,
    -- Quarantine the key's messages for a person instead of holding them.
    quarantine boolean NOT NULL DEFAULT false,
    reason text,
    -- Who paused it (a user's or an API token's name).
    paused_by text NOT NULL,
    paused_at timestamp with time zone NOT NULL DEFAULT now(),
    -- When it ends by itself; NULL: when someone resumes it.
    until timestamp with time zone,
    PRIMARY KEY (destination_id, key)
);

-- The deliveries a key pause holds (status 5), so resuming finds them without an index on
-- `deliveries` (which would be built over every partition). A row whose message retention
-- removed meanwhile finds nothing to resume.
CREATE TABLE paused_deliveries (
    destination_id integer NOT NULL REFERENCES destinations (id) ON DELETE CASCADE,
    key text NOT NULL,
    message_id bigint NOT NULL,
    received_at timestamp with time zone NOT NULL,
    PRIMARY KEY (destination_id, key, message_id)
);
