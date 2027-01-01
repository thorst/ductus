-- Upgrade: keeps what each engine on a linked message's way signed (1.4.12: `sign` on a `ductus` destination), and the certificates they signed with.
-- Heavy: none: a column without a default and a small new table.
ALTER TABLE link_received
    ADD COLUMN provenance text;

-- A certificate is kept once, however many messages it signed: it's needed after its renewal too, to
-- check an old message again.
CREATE TABLE link_certificates (
    fingerprint text PRIMARY KEY,
    -- DER, the signer's own first, then its intermediates.
    chain bytea[] NOT NULL,
    first_seen timestamptz NOT NULL DEFAULT now()
);
