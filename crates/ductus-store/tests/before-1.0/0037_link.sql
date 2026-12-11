-- Upgrade: adds the tables a receiving Ductus link keeps (the streams it takes, and the ids of the messages it stored, so each is stored once); nothing existing changes
-- Heavy: none
--
-- 0.8.10.2: the Ductus link (docs/link-protocol.md). A sending destination's flow to a receiving
-- interface is a stream; each message on it is known by (stream, lane, id, resend). The receiver
-- records that id in the same transaction as the message, and acknowledges a message sent again
-- (after a lost ack, a reconnect, a crash of either side) as a duplicate instead of storing it.

-- One row per stream this engine has taken: the sending engine (its certificate's name), the
-- sender's stream id (an opaque hash), and the interface here it goes to.
CREATE TABLE link_streams (
    key              serial      PRIMARY KEY,
    engine           text        NOT NULL,
    stream           text        NOT NULL,
    interface        text        NOT NULL,
    -- The sending interface, as its messages name it (the latest seen).
    sender_interface text,
    first_seen       timestamptz NOT NULL DEFAULT now(),
    last_seen        timestamptz NOT NULL DEFAULT now(),
    UNIQUE (engine, stream, interface)
);

-- One row per message a stream brought: its link id, and the message it became here. Kept as long
-- as the messages are (purged by age, as dedupe_keys are); also where the message browser finds
-- where a message came from.
CREATE TABLE link_received (
    stream           integer     NOT NULL REFERENCES link_streams (key),
    lane             integer     NOT NULL,
    id               bigint      NOT NULL,
    resend           integer     NOT NULL,
    -- The message here, and when it was stored (with it, the partition it's in).
    message_id       bigint      NOT NULL,
    received_at      timestamptz NOT NULL,
    -- When the sending engine received it.
    sent_received_at timestamptz NOT NULL,
    PRIMARY KEY (stream, lane, id, resend)
);

CREATE INDEX link_received_message ON link_received (message_id);
CREATE INDEX link_received_received_at ON link_received (received_at);
