-- Upgrade: storage analytics (1.3.5): a row per day, interface and message type with how many messages arrived and their bytes as received, counted by the engine as it stores them (no scans).
-- Heavy: none

-- Written by each engine's activity saver every few seconds with what it stored since (an
-- upsert that adds, so a cluster's members sum), read by the lifecycle preview and storage
-- reports. `day` is the UTC day it was counted; `message_type` MSH-9's code and event
-- (`ADT^A08`), '' for a message that isn't HL7 v2. Kept 400 days (the retention run deletes older).
CREATE TABLE message_days (
    day date NOT NULL,
    interface text NOT NULL,
    message_type text NOT NULL DEFAULT '',
    messages bigint NOT NULL DEFAULT 0,
    bytes bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (day, interface, message_type)
);
