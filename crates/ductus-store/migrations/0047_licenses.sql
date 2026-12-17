-- Upgrade: keeps the license files installed with `ductus license install` (1.2.1: the official build's paid features).
-- Heavy: none
CREATE TABLE licenses (
    seq bigserial PRIMARY KEY,
    id text NOT NULL,
    file bytea NOT NULL,
    installed_at timestamptz NOT NULL DEFAULT now(),
    installed_by text NOT NULL
);
