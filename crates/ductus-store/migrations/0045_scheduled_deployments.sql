-- Upgrade: adds deployments scheduled for a time (1.1.4: `ductus deploy --at`).
-- Heavy: none
CREATE TABLE scheduled_deployments (
    id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    environment text NOT NULL,
    project text NOT NULL,
    at timestamptz NOT NULL,
    request jsonb NOT NULL,
    by_name text NOT NULL,
    user_id integer,
    token_id integer,
    reason text,
    made_at timestamptz NOT NULL DEFAULT now(),
    state text NOT NULL DEFAULT 'waiting',
    ended_at timestamptz,
    outcome text,
    deployment integer,
    ended_by text
);
CREATE INDEX scheduled_deployments_waiting ON scheduled_deployments (environment, project, at) WHERE state = 'waiting';
