-- Upgrade: the whole schema of 0.9 (migrations 0001-0040) in one file. A new database is made with it; a database at 0040 already has it, and the start only records it. A database older than 0040 is refused: install 0.9 first, then 1.0
-- Heavy: none
--
-- Written once, from `pg_dump --schema-only` of a database migrated by 0001-0040 (1.0.1), with
-- the day partitions left out (the engine makes them at every start), and what no engine since
-- 0.6 uses (three partition functions, `messages.attempts`; 0042 removes them from a database 0.9
-- made). Like every migration, never edited once released.
-- docs/schema.md describes every table, column and function.

-- Function bodies name tables made further down.
SET LOCAL check_function_bodies = false;

-- FUNCTION: ductus_create_held_partition(text, date)
CREATE FUNCTION ductus_create_held_partition(tab text, day date) RETURNS text
    LANGUAGE plpgsql
    AS $$
DECLARE
    first  date := date_trunc('month', day::timestamp)::date;
    parent text := tab || '_held';
    name   text := format('%s_held_%s', tab, to_char(first, 'YYYYMM'));
BEGIN
    IF tab NOT IN ('messages', 'deliveries') THEN
        RAISE EXCEPTION 'no held area for %', tab;
    END IF;
    IF to_regclass(parent) IS NULL THEN
        BEGIN
            EXECUTE format('CREATE TABLE %I PARTITION OF %I FOR VALUES IN (0) PARTITION BY RANGE (received_at)',
                parent, tab);
        EXCEPTION WHEN duplicate_table OR unique_violation THEN
            NULL; -- another session created it first
        END;
    END IF;
    IF to_regclass(name) IS NULL THEN
        BEGIN
            EXECUTE format('CREATE TABLE %I PARTITION OF %I FOR VALUES FROM (%L) TO (%L)',
                name, parent, first::timestamp AT TIME ZONE 'UTC', (first + interval '1 month') AT TIME ZONE 'UTC');
        EXCEPTION WHEN duplicate_table OR unique_violation THEN
            NULL;
        END;
    END IF;
    RETURN name;
END $$;

-- FUNCTION: ductus_create_tier_partition(text, integer, date)
CREATE FUNCTION ductus_create_tier_partition(tab text, tier integer, day date) RETURNS text
    LANGUAGE plpgsql
    AS $$
DECLARE
    unit  text := ductus_tier_unit(tier);
    first date := date_trunc(unit, day::timestamp)::date;
    name  text := format('%s_t%s_%s', tab, tier, to_char(first, 'YYYYMMDD'));
BEGIN
    IF to_regclass(name) IS NULL THEN
        BEGIN
            EXECUTE format('CREATE TABLE %I PARTITION OF %I FOR VALUES FROM (%L) TO (%L)',
                name, tab || '_t' || tier, first::timestamp AT TIME ZONE 'UTC',
                (first + ('1 ' || unit)::interval) AT TIME ZONE 'UTC');
        EXCEPTION WHEN duplicate_table OR unique_violation THEN
            NULL; -- another session created it first
        END;
    END IF;
    RETURN name;
END $$;

-- FUNCTION: ductus_ensure_delivery_partitions(integer)
CREATE FUNCTION ductus_ensure_delivery_partitions(tier integer) RETURNS void
    LANGUAGE plpgsql
    AS $_$
DECLARE
    p record;
BEGIN
    FOR p IN
        SELECT 'deliveries' || substr(c.relname, 9) AS name, pg_get_expr(c.relpartbound, c.oid) AS bounds
        FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid
        WHERE i.inhparent = to_regclass('messages_t' || tier) AND c.relname ~ '^messages_t[0-9]+_[0-9]{8}$'
          AND to_regclass('deliveries' || substr(c.relname, 9)) IS NULL
    LOOP
        CONTINUE WHEN p.bounds IS NULL;
        BEGIN
            EXECUTE format('CREATE TABLE IF NOT EXISTS %I PARTITION OF %I %s', p.name, 'deliveries_t' || tier, p.bounds);
        EXCEPTION WHEN duplicate_table OR unique_violation THEN
            NULL;
        END;
    END LOOP;
END $_$;

-- FUNCTION: ductus_ensure_tier_partitions(text, integer, integer)
CREATE FUNCTION ductus_ensure_tier_partitions(tab text, tier integer, days_ahead integer) RETURNS void
    LANGUAGE plpgsql
    AS $$
BEGIN
    FOR i IN -1..days_ahead LOOP
        PERFORM ductus_create_tier_partition(tab, tier, current_date + i);
    END LOOP;
END $$;

-- FUNCTION: ductus_tier_unit(integer)
CREATE FUNCTION ductus_tier_unit(tier integer) RETURNS text
    LANGUAGE sql IMMUTABLE
    AS $$
    SELECT CASE WHEN tier <= 7 THEN 'day' ELSE 'week' END
$$;

-- FUNCTION: ductus_tiers()
CREATE FUNCTION ductus_tiers() RETURNS integer[]
    LANGUAGE sql IMMUTABLE
    AS $$ SELECT '{7,21,49}'::integer[] $$;

-- TABLE: alert_deliveries
CREATE TABLE alert_deliveries (
    id bigint NOT NULL,
    event_id bigint NOT NULL,
    channel text NOT NULL,
    status text DEFAULT 'pending'::text NOT NULL,
    attempts integer DEFAULT 0 NOT NULL,
    last_error text,
    next_try_at timestamp with time zone DEFAULT now() NOT NULL,
    sent_at timestamp with time zone,
    CONSTRAINT alert_deliveries_status_check CHECK ((status = ANY (ARRAY['pending'::text, 'sent'::text, 'failed'::text, 'cancelled'::text])))
);

-- SEQUENCE: alert_deliveries_id_seq
ALTER TABLE alert_deliveries ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME alert_deliveries_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: alert_events
CREATE TABLE alert_events (
    id bigint NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    alert_id integer NOT NULL,
    key text NOT NULL,
    kind text NOT NULL,
    state text,
    severity text,
    since timestamp with time zone,
    summary text,
    by_name text,
    detail jsonb,
    CONSTRAINT alert_events_kind_check CHECK ((kind = ANY (ARRAY['fired'::text, 'escalated'::text, 'reminded'::text, 'recovered'::text, 'acknowledged'::text, 'silenced'::text, 'unsilenced'::text])))
);

-- SEQUENCE: alert_events_id_seq
ALTER TABLE alert_events ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME alert_events_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: alert_state
CREATE TABLE alert_state (
    id integer NOT NULL,
    key text NOT NULL,
    interface text NOT NULL,
    destination text,
    state text DEFAULT 'ok'::text NOT NULL,
    severity text,
    since timestamp with time zone,
    ok_since timestamp with time zone,
    last_notified_at timestamp with time zone,
    notify_count integer DEFAULT 0 NOT NULL,
    summary text,
    ack_by text,
    ack_at timestamp with time zone,
    silenced_until timestamp with time zone,
    silenced_by text,
    silence_reason text,
    rev bigint DEFAULT 0 NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    stage integer,
    CONSTRAINT alert_state_severity_check CHECK ((severity = ANY (ARRAY['warning'::text, 'critical'::text]))),
    CONSTRAINT alert_state_state_check CHECK ((state = ANY (ARRAY['ok'::text, 'error'::text, 'stalled'::text, 'behind'::text, 'stopped'::text, 'silent'::text, 'missed'::text, 'certificate'::text, 'keyless'::text])))
);

-- SEQUENCE: alert_state_id_seq
ALTER TABLE alert_state ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME alert_state_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: api_sessions
CREATE TABLE api_sessions (
    id integer NOT NULL,
    hash bytea NOT NULL,
    token_id integer,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_seen_at timestamp with time zone DEFAULT now() NOT NULL,
    expires_at timestamp with time zone NOT NULL,
    user_id integer,
    CONSTRAINT api_sessions_one_owner CHECK (((token_id IS NULL) <> (user_id IS NULL)))
);

-- SEQUENCE: api_sessions_id_seq
ALTER TABLE api_sessions ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME api_sessions_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: api_tokens
CREATE TABLE api_tokens (
    id integer NOT NULL,
    name text NOT NULL,
    role smallint NOT NULL,
    hash bytea NOT NULL,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_used_at timestamp with time zone,
    revoked_at timestamp with time zone,
    user_id integer,
    permissions text[] DEFAULT '{}'::text[] NOT NULL
);

-- SEQUENCE: api_tokens_id_seq
ALTER TABLE api_tokens ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME api_tokens_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: audit_log
CREATE TABLE audit_log (
    id bigint NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    actor_kind text NOT NULL,
    actor_id integer,
    user_id integer,
    actor_name text NOT NULL,
    via text,
    ip inet,
    action text NOT NULL,
    subject text,
    interface text,
    message_id bigint,
    outcome text DEFAULT 'ok'::text NOT NULL,
    detail jsonb,
    CONSTRAINT audit_log_actor_kind_check CHECK ((actor_kind = ANY (ARRAY['user'::text, 'token'::text, 'system'::text, 'anonymous'::text]))),
    CONSTRAINT audit_log_outcome_check CHECK ((outcome = ANY (ARRAY['ok'::text, 'denied'::text, 'failed'::text])))
);

-- SEQUENCE: audit_log_id_seq
ALTER TABLE audit_log ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME audit_log_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: certificate_status
CREATE TABLE certificate_status (
    resource text NOT NULL,
    host text NOT NULL,
    port integer NOT NULL,
    subject text,
    issuer text,
    fingerprint text,
    not_before timestamp with time zone,
    not_after timestamp with time zone,
    chain_min_not_after timestamp with time zone,
    chain_min_subject text,
    trusted boolean,
    error text,
    checked_at timestamp with time zone NOT NULL,
    read_at timestamp with time zone,
    side text DEFAULT 'remote'::text NOT NULL,
    CONSTRAINT certificate_status_side_check CHECK ((side = ANY (ARRAY['remote'::text, 'ours'::text])))
);

-- TABLE: code_files
CREATE TABLE code_files (
    hash bytea NOT NULL,
    content text NOT NULL
);

-- TABLE: code_versions
CREATE TABLE code_versions (
    id integer NOT NULL,
    hash bytea NOT NULL,
    interface text NOT NULL,
    files jsonb NOT NULL,
    first_seen timestamp with time zone DEFAULT now() NOT NULL,
    parts jsonb
);

-- SEQUENCE: code_versions_id_seq
ALTER TABLE code_versions ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME code_versions_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: dedupe_keys
CREATE TABLE dedupe_keys (
    interface text NOT NULL,
    key text NOT NULL,
    seen_at timestamp with time zone DEFAULT now() NOT NULL
);

-- TABLE: deliveries
CREATE TABLE deliveries (
    message_id bigint CONSTRAINT deliveries_message_id_not_null1 NOT NULL,
    received_at timestamp with time zone CONSTRAINT deliveries_received_at_not_null1 NOT NULL,
    destination_id integer CONSTRAINT deliveries_destination_id_not_null1 NOT NULL,
    partition_key integer CONSTRAINT deliveries_partition_key_not_null1 NOT NULL,
    status smallint DEFAULT 0 CONSTRAINT deliveries_status_not_null1 NOT NULL,
    attempts integer DEFAULT 0 CONSTRAINT deliveries_attempts_not_null1 NOT NULL,
    last_error text,
    output bytea,
    updated_at timestamp with time zone DEFAULT now() CONSTRAINT deliveries_updated_at_not_null1 NOT NULL,
    tier smallint DEFAULT 49 NOT NULL,
    code_version integer,
    resends integer DEFAULT 0 NOT NULL
)
PARTITION BY LIST (tier);

-- TABLE: deliveries_t21
CREATE TABLE deliveries_t21 (
    message_id bigint CONSTRAINT deliveries_message_id_not_null1 NOT NULL,
    received_at timestamp with time zone CONSTRAINT deliveries_received_at_not_null1 NOT NULL,
    destination_id integer CONSTRAINT deliveries_destination_id_not_null1 NOT NULL,
    partition_key integer CONSTRAINT deliveries_partition_key_not_null1 NOT NULL,
    status smallint DEFAULT 0 CONSTRAINT deliveries_status_not_null1 NOT NULL,
    attempts integer DEFAULT 0 CONSTRAINT deliveries_attempts_not_null1 NOT NULL,
    last_error text,
    output bytea,
    updated_at timestamp with time zone DEFAULT now() CONSTRAINT deliveries_updated_at_not_null1 NOT NULL,
    tier smallint DEFAULT 49 CONSTRAINT deliveries_tier_not_null NOT NULL,
    code_version integer,
    resends integer DEFAULT 0 CONSTRAINT deliveries_resends_not_null NOT NULL
)
PARTITION BY RANGE (received_at);

-- TABLE: deliveries_t49
CREATE TABLE deliveries_t49 (
    message_id bigint CONSTRAINT deliveries_message_id_not_null1 NOT NULL,
    received_at timestamp with time zone CONSTRAINT deliveries_received_at_not_null1 NOT NULL,
    destination_id integer CONSTRAINT deliveries_destination_id_not_null1 NOT NULL,
    partition_key integer CONSTRAINT deliveries_partition_key_not_null1 NOT NULL,
    status smallint DEFAULT 0 CONSTRAINT deliveries_status_not_null1 NOT NULL,
    attempts integer DEFAULT 0 CONSTRAINT deliveries_attempts_not_null1 NOT NULL,
    last_error text,
    output bytea,
    updated_at timestamp with time zone DEFAULT now() CONSTRAINT deliveries_updated_at_not_null1 NOT NULL,
    tier smallint DEFAULT 49 CONSTRAINT deliveries_tier_not_null NOT NULL,
    code_version integer,
    resends integer DEFAULT 0 CONSTRAINT deliveries_resends_not_null NOT NULL
)
PARTITION BY RANGE (received_at);

-- TABLE: deliveries_t7
CREATE TABLE deliveries_t7 (
    message_id bigint CONSTRAINT deliveries_message_id_not_null1 NOT NULL,
    received_at timestamp with time zone CONSTRAINT deliveries_received_at_not_null1 NOT NULL,
    destination_id integer CONSTRAINT deliveries_destination_id_not_null1 NOT NULL,
    partition_key integer CONSTRAINT deliveries_partition_key_not_null1 NOT NULL,
    status smallint DEFAULT 0 CONSTRAINT deliveries_status_not_null1 NOT NULL,
    attempts integer DEFAULT 0 CONSTRAINT deliveries_attempts_not_null1 NOT NULL,
    last_error text,
    output bytea,
    updated_at timestamp with time zone DEFAULT now() CONSTRAINT deliveries_updated_at_not_null1 NOT NULL,
    tier smallint DEFAULT 49 CONSTRAINT deliveries_tier_not_null NOT NULL,
    code_version integer,
    resends integer DEFAULT 0 CONSTRAINT deliveries_resends_not_null NOT NULL
)
PARTITION BY RANGE (received_at);

-- TABLE: deployment_changes
CREATE TABLE deployment_changes (
    deployment_id integer NOT NULL,
    interface text NOT NULL,
    from_version integer,
    to_version integer NOT NULL,
    warning text
);

-- TABLE: deployment_variables
CREATE TABLE deployment_variables (
    deployment_id integer NOT NULL,
    interface text NOT NULL,
    variables jsonb NOT NULL,
    what text[] NOT NULL,
    touches jsonb NOT NULL
);

-- TABLE: deployments
CREATE TABLE deployments (
    id integer NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    environment text NOT NULL,
    instance text NOT NULL,
    host text NOT NULL,
    version text NOT NULL,
    how text NOT NULL,
    by_name text NOT NULL,
    reason text,
    git_commit text,
    uncommitted text[],
    interfaces integer NOT NULL,
    changed integer NOT NULL,
    interface_set integer,
    release_id bytea,
    project_version bytea,
    rollback boolean
);

-- SEQUENCE: deployments_id_seq
ALTER TABLE deployments ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME deployments_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: destination_activity
CREATE TABLE destination_activity (
    destination_id integer NOT NULL,
    last_sent timestamp with time zone,
    last_error text,
    last_error_at timestamp with time zone,
    paused_at timestamp with time zone,
    paused_by text,
    pause_reason text,
    reason_by text,
    reason_at timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    baseline_inflow real[],
    baseline_send_ms real[],
    last_error_plain text
);

-- TABLE: destinations
CREATE TABLE destinations (
    id integer NOT NULL,
    interface text NOT NULL,
    name text NOT NULL
);

-- SEQUENCE: destinations_id_seq
ALTER TABLE destinations ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME destinations_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: docs_history
CREATE TABLE docs_history (
    id bigint NOT NULL,
    deployment_id integer,
    at timestamp with time zone DEFAULT now() NOT NULL,
    kind text NOT NULL,
    name text NOT NULL,
    docs jsonb,
    CONSTRAINT docs_history_kind_check CHECK ((kind = ANY (ARRAY['interface'::text, 'resource'::text])))
);

-- SEQUENCE: docs_history_id_seq
ALTER TABLE docs_history ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME docs_history_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: docs_snapshot
CREATE TABLE docs_snapshot (
    kind text NOT NULL,
    name text NOT NULL,
    docs jsonb NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT docs_snapshot_kind_check CHECK ((kind = ANY (ARRAY['interface'::text, 'resource'::text])))
);

-- TABLE: doctor_runs
CREATE TABLE doctor_runs (
    id bigint NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    mode text NOT NULL,
    started_by text NOT NULL,
    seconds double precision NOT NULL,
    checks integer NOT NULL,
    failed integer NOT NULL,
    report jsonb NOT NULL
);

-- SEQUENCE: doctor_runs_id_seq
ALTER TABLE doctor_runs ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME doctor_runs_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: engines
CREATE TABLE engines (
    instance text NOT NULL,
    lock_key bigint NOT NULL,
    host text NOT NULL,
    pid integer NOT NULL,
    version text NOT NULL,
    environment text NOT NULL,
    started_at timestamp with time zone DEFAULT now() NOT NULL,
    stopped_at timestamp with time zone
);

-- TABLE: interface_activity
CREATE TABLE interface_activity (
    interface text NOT NULL,
    watched_since timestamp with time zone DEFAULT now() NOT NULL,
    last_received timestamp with time zone,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    link_paused_at timestamp with time zone,
    link_paused_by text,
    link_pause_reason text,
    link_paused_until timestamp with time zone
);

-- TABLE: interface_applied
CREATE TABLE interface_applied (
    interface text NOT NULL,
    lanes integer NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT interface_applied_lanes_check CHECK ((lanes >= 1))
);

-- TABLE: interface_owners
CREATE TABLE interface_owners (
    interface text NOT NULL,
    instance text NOT NULL,
    since timestamp with time zone DEFAULT now() NOT NULL
);

-- TABLE: interface_sets
CREATE TABLE interface_sets (
    id integer NOT NULL,
    hash bytea NOT NULL,
    interfaces text[] NOT NULL
);

-- SEQUENCE: interface_sets_id_seq
ALTER TABLE interface_sets ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME interface_sets_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: interface_versions
CREATE TABLE interface_versions (
    interface text NOT NULL,
    version_id integer NOT NULL,
    deployment_id integer NOT NULL
);

-- TABLE: lane_generations
CREATE TABLE lane_generations (
    interface text NOT NULL,
    first_lane integer NOT NULL,
    lanes integer NOT NULL,
    key text,
    mixed boolean DEFAULT false NOT NULL,
    since timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT lane_generations_first_lane_check CHECK ((first_lane >= 0)),
    CONSTRAINT lane_generations_lanes_check CHECK ((lanes >= 1))
);

-- TABLE: link_received
CREATE TABLE link_received (
    stream integer NOT NULL,
    lane integer NOT NULL,
    id bigint NOT NULL,
    resend integer NOT NULL,
    message_id bigint NOT NULL,
    received_at timestamp with time zone NOT NULL,
    sent_received_at timestamp with time zone NOT NULL
);

-- TABLE: link_streams
CREATE TABLE link_streams (
    key integer NOT NULL,
    engine text NOT NULL,
    stream text NOT NULL,
    interface text NOT NULL,
    sender_interface text,
    first_seen timestamp with time zone DEFAULT now() NOT NULL,
    last_seen timestamp with time zone DEFAULT now() NOT NULL
);

-- SEQUENCE: link_streams_key_seq
CREATE SEQUENCE link_streams_key_seq
    AS integer
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1;

-- SEQUENCE OWNED BY: link_streams_key_seq
ALTER SEQUENCE link_streams_key_seq OWNED BY link_streams.key;

-- TABLE: message_actions
CREATE TABLE message_actions (
    id bigint NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    action text NOT NULL,
    token_id integer,
    actor text NOT NULL,
    reason text,
    message_id bigint NOT NULL,
    received_at timestamp with time zone NOT NULL,
    interface text NOT NULL,
    destination_id integer NOT NULL,
    previous_status smallint,
    previous_attempts integer,
    previous_error text,
    previous_output bytea,
    copy_id bigint,
    user_id integer,
    audit_id bigint,
    previous_code_version integer,
    CONSTRAINT message_actions_action_check CHECK ((action = ANY (ARRAY['resend'::text, 'edit'::text, 'dismiss'::text])))
);

-- SEQUENCE: message_actions_id_seq
ALTER TABLE message_actions ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME message_actions_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: messages
CREATE TABLE messages (
    id bigint CONSTRAINT messages_id_not_null1 NOT NULL,
    received_at timestamp with time zone DEFAULT now() CONSTRAINT messages_received_at_not_null1 NOT NULL,
    interface text CONSTRAINT messages_interface_not_null1 NOT NULL,
    status smallint DEFAULT 0 CONSTRAINT messages_status_not_null1 NOT NULL,
    partition_key integer CONSTRAINT messages_partition_key_not_null1 NOT NULL,
    ordering_key text,
    control_id text,
    payload bytea CONSTRAINT messages_payload_not_null1 NOT NULL,
    last_error text,
    updated_at timestamp with time zone DEFAULT now() CONSTRAINT messages_updated_at_not_null1 NOT NULL,
    origin_id bigint,
    tier smallint DEFAULT 49 NOT NULL
)
PARTITION BY LIST (tier);

-- SEQUENCE: messages_id_seq
ALTER TABLE messages ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME messages_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: messages_t21
CREATE TABLE messages_t21 (
    id bigint CONSTRAINT messages_id_not_null1 NOT NULL,
    received_at timestamp with time zone DEFAULT now() CONSTRAINT messages_received_at_not_null1 NOT NULL,
    interface text CONSTRAINT messages_interface_not_null1 NOT NULL,
    status smallint DEFAULT 0 CONSTRAINT messages_status_not_null1 NOT NULL,
    partition_key integer CONSTRAINT messages_partition_key_not_null1 NOT NULL,
    ordering_key text,
    control_id text,
    payload bytea CONSTRAINT messages_payload_not_null1 NOT NULL,
    last_error text,
    updated_at timestamp with time zone DEFAULT now() CONSTRAINT messages_updated_at_not_null1 NOT NULL,
    origin_id bigint,
    tier smallint DEFAULT 49 CONSTRAINT messages_tier_not_null NOT NULL
)
PARTITION BY RANGE (received_at);

-- TABLE: messages_t49
CREATE TABLE messages_t49 (
    id bigint CONSTRAINT messages_id_not_null1 NOT NULL,
    received_at timestamp with time zone DEFAULT now() CONSTRAINT messages_received_at_not_null1 NOT NULL,
    interface text CONSTRAINT messages_interface_not_null1 NOT NULL,
    status smallint DEFAULT 0 CONSTRAINT messages_status_not_null1 NOT NULL,
    partition_key integer CONSTRAINT messages_partition_key_not_null1 NOT NULL,
    ordering_key text,
    control_id text,
    payload bytea CONSTRAINT messages_payload_not_null1 NOT NULL,
    last_error text,
    updated_at timestamp with time zone DEFAULT now() CONSTRAINT messages_updated_at_not_null1 NOT NULL,
    origin_id bigint,
    tier smallint DEFAULT 49 CONSTRAINT messages_tier_not_null NOT NULL
)
PARTITION BY RANGE (received_at);

-- TABLE: messages_t7
CREATE TABLE messages_t7 (
    id bigint CONSTRAINT messages_id_not_null1 NOT NULL,
    received_at timestamp with time zone DEFAULT now() CONSTRAINT messages_received_at_not_null1 NOT NULL,
    interface text CONSTRAINT messages_interface_not_null1 NOT NULL,
    status smallint DEFAULT 0 CONSTRAINT messages_status_not_null1 NOT NULL,
    partition_key integer CONSTRAINT messages_partition_key_not_null1 NOT NULL,
    ordering_key text,
    control_id text,
    payload bytea CONSTRAINT messages_payload_not_null1 NOT NULL,
    last_error text,
    updated_at timestamp with time zone DEFAULT now() CONSTRAINT messages_updated_at_not_null1 NOT NULL,
    origin_id bigint,
    tier smallint DEFAULT 49 CONSTRAINT messages_tier_not_null NOT NULL
)
PARTITION BY RANGE (received_at);

-- TABLE: release_blobs
CREATE TABLE release_blobs (
    hash bytea NOT NULL,
    content bytea NOT NULL
);

-- TABLE: release_checks
CREATE TABLE release_checks (
    id integer NOT NULL,
    release_id bytea NOT NULL,
    at timestamp with time zone DEFAULT now() NOT NULL,
    environment text NOT NULL,
    instance text NOT NULL,
    host text NOT NULL,
    by_name text NOT NULL,
    ok boolean NOT NULL,
    problems integer NOT NULL,
    seconds real NOT NULL,
    report jsonb NOT NULL,
    ductus_version text
);

-- SEQUENCE: release_checks_id_seq
ALTER TABLE release_checks ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME release_checks_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: release_folders
CREATE TABLE release_folders (
    hash bytea NOT NULL,
    files jsonb NOT NULL
);

-- TABLE: release_places
CREATE TABLE release_places (
    release_id bytea NOT NULL,
    environment text NOT NULL,
    host text NOT NULL,
    deployment integer NOT NULL,
    at timestamp with time zone NOT NULL,
    by_name text NOT NULL,
    ductus_version text NOT NULL,
    received_at timestamp with time zone DEFAULT now() NOT NULL,
    received_by text NOT NULL,
    interfaces text[]
);

-- TABLE: releases
CREATE TABLE releases (
    id bytea NOT NULL,
    project text NOT NULL,
    manifest jsonb NOT NULL,
    made_at timestamp with time zone,
    made_by text NOT NULL,
    reason text,
    git_commit text,
    interfaces integer NOT NULL,
    files integer NOT NULL,
    bytes bigint NOT NULL,
    ancestry bytea NOT NULL,
    folders bytea[] NOT NULL,
    stored_at timestamp with time zone DEFAULT now() NOT NULL,
    stored_by text NOT NULL,
    branches text[],
    composed_from bytea,
    composed_interfaces text[]
);

-- TABLE: retention
CREATE TABLE retention (
    interface text NOT NULL,
    days smallint NOT NULL,
    changing_from smallint,
    rows_left bigint,
    waiting smallint,
    confirmed smallint,
    changed_at timestamp with time zone DEFAULT now() NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL,
    purge_quarantined boolean DEFAULT false NOT NULL
);

-- TABLE: source_state
CREATE TABLE source_state (
    interface text NOT NULL,
    key text NOT NULL,
    value jsonb NOT NULL,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

-- TABLE: user_names
CREATE TABLE user_names (
    id bigint NOT NULL,
    user_id integer NOT NULL,
    kind text NOT NULL,
    value text NOT NULL,
    until timestamp with time zone DEFAULT now() NOT NULL,
    CONSTRAINT user_names_kind_check CHECK ((kind = ANY (ARRAY['username'::text, 'email'::text, 'display_name'::text])))
);

-- SEQUENCE: user_names_id_seq
ALTER TABLE user_names ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME user_names_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE: user_settings
CREATE TABLE user_settings (
    user_id integer NOT NULL,
    theme text DEFAULT 'system'::text NOT NULL,
    colors jsonb,
    updated_at timestamp with time zone DEFAULT now() NOT NULL
);

-- TABLE: users
CREATE TABLE users (
    id integer NOT NULL,
    username text NOT NULL,
    display_name text DEFAULT ''::text NOT NULL,
    email text DEFAULT ''::text NOT NULL,
    role smallint NOT NULL,
    permissions text[] DEFAULT '{}'::text[] NOT NULL,
    source text DEFAULT 'local'::text NOT NULL,
    password_hash text,
    must_change_password boolean DEFAULT false NOT NULL,
    disabled_at timestamp with time zone,
    failed_logins integer DEFAULT 0 NOT NULL,
    last_failed_at timestamp with time zone,
    locked_until timestamp with time zone,
    created_at timestamp with time zone DEFAULT now() NOT NULL,
    last_sign_in_at timestamp with time zone,
    directory_checked_at timestamp with time zone,
    directory_refused_at timestamp with time zone,
    directory_id text,
    CONSTRAINT users_role_check CHECK (((role >= 0) AND (role <= 2))),
    CONSTRAINT users_source_check CHECK ((source = ANY (ARRAY['local'::text, 'ldap'::text])))
);

-- SEQUENCE: users_id_seq
ALTER TABLE users ALTER COLUMN id ADD GENERATED ALWAYS AS IDENTITY (
    SEQUENCE NAME users_id_seq
    START WITH 1
    INCREMENT BY 1
    NO MINVALUE
    NO MAXVALUE
    CACHE 1
);

-- TABLE ATTACH: deliveries_t21
ALTER TABLE ONLY deliveries ATTACH PARTITION deliveries_t21 FOR VALUES IN ('21');

-- TABLE ATTACH: deliveries_t49
ALTER TABLE ONLY deliveries ATTACH PARTITION deliveries_t49 FOR VALUES IN ('49');

-- TABLE ATTACH: deliveries_t7
ALTER TABLE ONLY deliveries ATTACH PARTITION deliveries_t7 FOR VALUES IN ('7');

-- TABLE ATTACH: messages_t21
ALTER TABLE ONLY messages ATTACH PARTITION messages_t21 FOR VALUES IN ('21');

-- TABLE ATTACH: messages_t49
ALTER TABLE ONLY messages ATTACH PARTITION messages_t49 FOR VALUES IN ('49');

-- TABLE ATTACH: messages_t7
ALTER TABLE ONLY messages ATTACH PARTITION messages_t7 FOR VALUES IN ('7');

-- DEFAULT: link_streams key
ALTER TABLE ONLY link_streams ALTER COLUMN key SET DEFAULT nextval('link_streams_key_seq'::regclass);

-- CONSTRAINT: alert_deliveries alert_deliveries_pkey
ALTER TABLE ONLY alert_deliveries
    ADD CONSTRAINT alert_deliveries_pkey PRIMARY KEY (id);

-- CONSTRAINT: alert_events alert_events_pkey
ALTER TABLE ONLY alert_events
    ADD CONSTRAINT alert_events_pkey PRIMARY KEY (id);

-- CONSTRAINT: alert_state alert_state_key_key
ALTER TABLE ONLY alert_state
    ADD CONSTRAINT alert_state_key_key UNIQUE (key);

-- CONSTRAINT: alert_state alert_state_pkey
ALTER TABLE ONLY alert_state
    ADD CONSTRAINT alert_state_pkey PRIMARY KEY (id);

-- CONSTRAINT: api_sessions api_sessions_hash_key
ALTER TABLE ONLY api_sessions
    ADD CONSTRAINT api_sessions_hash_key UNIQUE (hash);

-- CONSTRAINT: api_sessions api_sessions_pkey
ALTER TABLE ONLY api_sessions
    ADD CONSTRAINT api_sessions_pkey PRIMARY KEY (id);

-- CONSTRAINT: api_tokens api_tokens_hash_key
ALTER TABLE ONLY api_tokens
    ADD CONSTRAINT api_tokens_hash_key UNIQUE (hash);

-- CONSTRAINT: api_tokens api_tokens_pkey
ALTER TABLE ONLY api_tokens
    ADD CONSTRAINT api_tokens_pkey PRIMARY KEY (id);

-- CONSTRAINT: audit_log audit_log_pkey
ALTER TABLE ONLY audit_log
    ADD CONSTRAINT audit_log_pkey PRIMARY KEY (id);

-- CONSTRAINT: certificate_status certificate_status_pkey
ALTER TABLE ONLY certificate_status
    ADD CONSTRAINT certificate_status_pkey PRIMARY KEY (resource, host, port);

-- CONSTRAINT: code_files code_files_pkey
ALTER TABLE ONLY code_files
    ADD CONSTRAINT code_files_pkey PRIMARY KEY (hash);

-- CONSTRAINT: code_versions code_versions_hash_key
ALTER TABLE ONLY code_versions
    ADD CONSTRAINT code_versions_hash_key UNIQUE (hash);

-- CONSTRAINT: code_versions code_versions_pkey
ALTER TABLE ONLY code_versions
    ADD CONSTRAINT code_versions_pkey PRIMARY KEY (id);

-- CONSTRAINT: dedupe_keys dedupe_keys_pkey
ALTER TABLE ONLY dedupe_keys
    ADD CONSTRAINT dedupe_keys_pkey PRIMARY KEY (interface, key);

-- CONSTRAINT: deliveries deliveries_pkey
ALTER TABLE ONLY deliveries
    ADD CONSTRAINT deliveries_pkey PRIMARY KEY (message_id, received_at, destination_id, tier);

-- CONSTRAINT: deliveries_t21 deliveries_t21_pkey
ALTER TABLE ONLY deliveries_t21
    ADD CONSTRAINT deliveries_t21_pkey PRIMARY KEY (message_id, received_at, destination_id, tier);

-- CONSTRAINT: deliveries_t49 deliveries_t49_pkey
ALTER TABLE ONLY deliveries_t49
    ADD CONSTRAINT deliveries_t49_pkey PRIMARY KEY (message_id, received_at, destination_id, tier);

-- CONSTRAINT: deliveries_t7 deliveries_t7_pkey
ALTER TABLE ONLY deliveries_t7
    ADD CONSTRAINT deliveries_t7_pkey PRIMARY KEY (message_id, received_at, destination_id, tier);

-- CONSTRAINT: deployment_changes deployment_changes_pkey
ALTER TABLE ONLY deployment_changes
    ADD CONSTRAINT deployment_changes_pkey PRIMARY KEY (deployment_id, interface);

-- CONSTRAINT: deployment_variables deployment_variables_pkey
ALTER TABLE ONLY deployment_variables
    ADD CONSTRAINT deployment_variables_pkey PRIMARY KEY (deployment_id, interface);

-- CONSTRAINT: deployments deployments_pkey
ALTER TABLE ONLY deployments
    ADD CONSTRAINT deployments_pkey PRIMARY KEY (id);

-- CONSTRAINT: destination_activity destination_activity_pkey
ALTER TABLE ONLY destination_activity
    ADD CONSTRAINT destination_activity_pkey PRIMARY KEY (destination_id);

-- CONSTRAINT: destinations destinations_interface_name_key
ALTER TABLE ONLY destinations
    ADD CONSTRAINT destinations_interface_name_key UNIQUE (interface, name);

-- CONSTRAINT: destinations destinations_pkey
ALTER TABLE ONLY destinations
    ADD CONSTRAINT destinations_pkey PRIMARY KEY (id);

-- CONSTRAINT: docs_history docs_history_pkey
ALTER TABLE ONLY docs_history
    ADD CONSTRAINT docs_history_pkey PRIMARY KEY (id);

-- CONSTRAINT: docs_snapshot docs_snapshot_pkey
ALTER TABLE ONLY docs_snapshot
    ADD CONSTRAINT docs_snapshot_pkey PRIMARY KEY (kind, name);

-- CONSTRAINT: doctor_runs doctor_runs_pkey
ALTER TABLE ONLY doctor_runs
    ADD CONSTRAINT doctor_runs_pkey PRIMARY KEY (id);

-- CONSTRAINT: engines engines_lock_key_key
ALTER TABLE ONLY engines
    ADD CONSTRAINT engines_lock_key_key UNIQUE (lock_key);

-- CONSTRAINT: engines engines_pkey
ALTER TABLE ONLY engines
    ADD CONSTRAINT engines_pkey PRIMARY KEY (instance);

-- CONSTRAINT: interface_activity interface_activity_pkey
ALTER TABLE ONLY interface_activity
    ADD CONSTRAINT interface_activity_pkey PRIMARY KEY (interface);

-- CONSTRAINT: interface_applied interface_applied_pkey
ALTER TABLE ONLY interface_applied
    ADD CONSTRAINT interface_applied_pkey PRIMARY KEY (interface);

-- CONSTRAINT: interface_owners interface_owners_pkey
ALTER TABLE ONLY interface_owners
    ADD CONSTRAINT interface_owners_pkey PRIMARY KEY (interface);

-- CONSTRAINT: interface_sets interface_sets_hash_key
ALTER TABLE ONLY interface_sets
    ADD CONSTRAINT interface_sets_hash_key UNIQUE (hash);

-- CONSTRAINT: interface_sets interface_sets_pkey
ALTER TABLE ONLY interface_sets
    ADD CONSTRAINT interface_sets_pkey PRIMARY KEY (id);

-- CONSTRAINT: interface_versions interface_versions_pkey
ALTER TABLE ONLY interface_versions
    ADD CONSTRAINT interface_versions_pkey PRIMARY KEY (interface);

-- CONSTRAINT: lane_generations lane_generations_pkey
ALTER TABLE ONLY lane_generations
    ADD CONSTRAINT lane_generations_pkey PRIMARY KEY (interface, first_lane);

-- CONSTRAINT: link_received link_received_pkey
ALTER TABLE ONLY link_received
    ADD CONSTRAINT link_received_pkey PRIMARY KEY (stream, lane, id, resend);

-- CONSTRAINT: link_streams link_streams_engine_stream_interface_key
ALTER TABLE ONLY link_streams
    ADD CONSTRAINT link_streams_engine_stream_interface_key UNIQUE (engine, stream, interface);

-- CONSTRAINT: link_streams link_streams_pkey
ALTER TABLE ONLY link_streams
    ADD CONSTRAINT link_streams_pkey PRIMARY KEY (key);

-- CONSTRAINT: message_actions message_actions_pkey
ALTER TABLE ONLY message_actions
    ADD CONSTRAINT message_actions_pkey PRIMARY KEY (id);

-- CONSTRAINT: messages messages_pkey
ALTER TABLE ONLY messages
    ADD CONSTRAINT messages_pkey PRIMARY KEY (id, received_at, tier);

-- CONSTRAINT: messages_t21 messages_t21_pkey
ALTER TABLE ONLY messages_t21
    ADD CONSTRAINT messages_t21_pkey PRIMARY KEY (id, received_at, tier);

-- CONSTRAINT: messages_t49 messages_t49_pkey
ALTER TABLE ONLY messages_t49
    ADD CONSTRAINT messages_t49_pkey PRIMARY KEY (id, received_at, tier);

-- CONSTRAINT: messages_t7 messages_t7_pkey
ALTER TABLE ONLY messages_t7
    ADD CONSTRAINT messages_t7_pkey PRIMARY KEY (id, received_at, tier);

-- CONSTRAINT: release_blobs release_blobs_pkey
ALTER TABLE ONLY release_blobs
    ADD CONSTRAINT release_blobs_pkey PRIMARY KEY (hash);

-- CONSTRAINT: release_checks release_checks_pkey
ALTER TABLE ONLY release_checks
    ADD CONSTRAINT release_checks_pkey PRIMARY KEY (id);

-- CONSTRAINT: release_folders release_folders_pkey
ALTER TABLE ONLY release_folders
    ADD CONSTRAINT release_folders_pkey PRIMARY KEY (hash);

-- CONSTRAINT: release_places release_places_pkey
ALTER TABLE ONLY release_places
    ADD CONSTRAINT release_places_pkey PRIMARY KEY (release_id, environment, host, deployment);

-- CONSTRAINT: releases releases_pkey
ALTER TABLE ONLY releases
    ADD CONSTRAINT releases_pkey PRIMARY KEY (id);

-- CONSTRAINT: retention retention_pkey
ALTER TABLE ONLY retention
    ADD CONSTRAINT retention_pkey PRIMARY KEY (interface);

-- CONSTRAINT: source_state source_state_pkey
ALTER TABLE ONLY source_state
    ADD CONSTRAINT source_state_pkey PRIMARY KEY (interface, key);

-- CONSTRAINT: user_names user_names_pkey
ALTER TABLE ONLY user_names
    ADD CONSTRAINT user_names_pkey PRIMARY KEY (id);

-- CONSTRAINT: user_settings user_settings_pkey
ALTER TABLE ONLY user_settings
    ADD CONSTRAINT user_settings_pkey PRIMARY KEY (user_id);

-- CONSTRAINT: users users_pkey
ALTER TABLE ONLY users
    ADD CONSTRAINT users_pkey PRIMARY KEY (id);

-- INDEX: alert_deliveries_due
CREATE INDEX alert_deliveries_due ON alert_deliveries USING btree (next_try_at) WHERE (status = 'pending'::text);

-- INDEX: alert_deliveries_event
CREATE INDEX alert_deliveries_event ON alert_deliveries USING btree (event_id);

-- INDEX: alert_events_alert
CREATE INDEX alert_events_alert ON alert_events USING btree (alert_id, id);

-- INDEX: alert_events_at
CREATE INDEX alert_events_at ON alert_events USING btree (at);

-- INDEX: api_sessions_expires
CREATE INDEX api_sessions_expires ON api_sessions USING btree (expires_at);

-- INDEX: api_sessions_user
CREATE INDEX api_sessions_user ON api_sessions USING btree (user_id) WHERE (user_id IS NOT NULL);

-- INDEX: api_tokens_live_name
CREATE UNIQUE INDEX api_tokens_live_name ON api_tokens USING btree (name) WHERE (revoked_at IS NULL);

-- INDEX: api_tokens_user
CREATE INDEX api_tokens_user ON api_tokens USING btree (user_id) WHERE (user_id IS NOT NULL);

-- INDEX: audit_log_action
CREATE INDEX audit_log_action ON audit_log USING btree (action, at);

-- INDEX: audit_log_actor
CREATE INDEX audit_log_actor ON audit_log USING btree (actor_kind, actor_id, at);

-- INDEX: audit_log_at
CREATE INDEX audit_log_at ON audit_log USING btree (at);

-- INDEX: audit_log_interface
CREATE INDEX audit_log_interface ON audit_log USING btree (interface, at) WHERE (interface IS NOT NULL);

-- INDEX: audit_log_interface_changes
CREATE INDEX audit_log_interface_changes ON audit_log USING btree (interface, at) WHERE ((interface IS NOT NULL) AND (action <> 'message.payload.read'::text) AND (outcome = 'ok'::text));

-- INDEX: audit_log_message
CREATE INDEX audit_log_message ON audit_log USING btree (message_id) WHERE (message_id IS NOT NULL);

-- INDEX: audit_log_user
CREATE INDEX audit_log_user ON audit_log USING btree (user_id, at) WHERE (user_id IS NOT NULL);

-- INDEX: code_versions_interface
CREATE INDEX code_versions_interface ON code_versions USING btree (interface);

-- INDEX: dedupe_keys_seen_at
CREATE INDEX dedupe_keys_seen_at ON dedupe_keys USING btree (seen_at);

-- INDEX: deliveries_quarantined
CREATE INDEX deliveries_quarantined ON ONLY deliveries USING btree (destination_id, message_id) WHERE (status = 3);

-- INDEX: deliveries_queue
CREATE INDEX deliveries_queue ON ONLY deliveries USING btree (destination_id, message_id, partition_key) WHERE (status = 0);

-- INDEX: deliveries_t21_destination_id_message_id_idx
CREATE INDEX deliveries_t21_destination_id_message_id_idx ON ONLY deliveries_t21 USING btree (destination_id, message_id) WHERE (status = 3);

-- INDEX: deliveries_t21_destination_id_message_id_partition_key_idx
CREATE INDEX deliveries_t21_destination_id_message_id_partition_key_idx ON ONLY deliveries_t21 USING btree (destination_id, message_id, partition_key) WHERE (status = 0);

-- INDEX: deliveries_t49_destination_id_message_id_idx
CREATE INDEX deliveries_t49_destination_id_message_id_idx ON ONLY deliveries_t49 USING btree (destination_id, message_id) WHERE (status = 3);

-- INDEX: deliveries_t49_destination_id_message_id_partition_key_idx
CREATE INDEX deliveries_t49_destination_id_message_id_partition_key_idx ON ONLY deliveries_t49 USING btree (destination_id, message_id, partition_key) WHERE (status = 0);

-- INDEX: deliveries_t7_destination_id_message_id_idx
CREATE INDEX deliveries_t7_destination_id_message_id_idx ON ONLY deliveries_t7 USING btree (destination_id, message_id) WHERE (status = 3);

-- INDEX: deliveries_t7_destination_id_message_id_partition_key_idx
CREATE INDEX deliveries_t7_destination_id_message_id_partition_key_idx ON ONLY deliveries_t7 USING btree (destination_id, message_id, partition_key) WHERE (status = 0);

-- INDEX: deployment_changes_interface
CREATE INDEX deployment_changes_interface ON deployment_changes USING btree (interface, deployment_id);

-- INDEX: deployment_variables_interface
CREATE INDEX deployment_variables_interface ON deployment_variables USING btree (interface, deployment_id);

-- INDEX: deployments_at
CREATE INDEX deployments_at ON deployments USING btree (at);

-- INDEX: deployments_interface_set
CREATE INDEX deployments_interface_set ON deployments USING btree (interface_set, id);

-- INDEX: deployments_releases
CREATE INDEX deployments_releases ON deployments USING btree (environment, id) WHERE (release_id IS NOT NULL);

-- INDEX: docs_history_entry
CREATE INDEX docs_history_entry ON docs_history USING btree (kind, name, id);

-- INDEX: docs_snapshot_docs
CREATE INDEX docs_snapshot_docs ON docs_snapshot USING gin (docs);

-- INDEX: interface_owners_instance
CREATE INDEX interface_owners_instance ON interface_owners USING btree (instance);

-- INDEX: interface_sets_interfaces
CREATE INDEX interface_sets_interfaces ON interface_sets USING gin (interfaces);

-- INDEX: link_received_message
CREATE INDEX link_received_message ON link_received USING btree (message_id);

-- INDEX: link_received_received_at
CREATE INDEX link_received_received_at ON link_received USING btree (received_at);

-- INDEX: message_actions_audit
CREATE INDEX message_actions_audit ON message_actions USING btree (audit_id) WHERE (audit_id IS NOT NULL);

-- INDEX: message_actions_copy
CREATE INDEX message_actions_copy ON message_actions USING btree (copy_id) WHERE (copy_id IS NOT NULL);

-- INDEX: message_actions_message
CREATE INDEX message_actions_message ON message_actions USING btree (message_id);

-- INDEX: message_actions_outputs
CREATE INDEX message_actions_outputs ON message_actions USING btree (at) WHERE (previous_output IS NOT NULL);

-- INDEX: messages_by_interface
CREATE INDEX messages_by_interface ON ONLY messages USING btree (interface, id);

-- INDEX: messages_pending
CREATE INDEX messages_pending ON ONLY messages USING btree (interface, partition_key, id) WHERE (status = 0);

-- INDEX: messages_quarantined
CREATE INDEX messages_quarantined ON ONLY messages USING btree (interface, id) WHERE (status = 3);

-- INDEX: messages_t21_interface_id_idx
CREATE INDEX messages_t21_interface_id_idx ON ONLY messages_t21 USING btree (interface, id);

-- INDEX: messages_t21_interface_id_idx1
CREATE INDEX messages_t21_interface_id_idx1 ON ONLY messages_t21 USING btree (interface, id) WHERE (status = 3);

-- INDEX: messages_t21_interface_partition_key_id_idx
CREATE INDEX messages_t21_interface_partition_key_id_idx ON ONLY messages_t21 USING btree (interface, partition_key, id) WHERE (status = 0);

-- INDEX: messages_t49_interface_id_idx
CREATE INDEX messages_t49_interface_id_idx ON ONLY messages_t49 USING btree (interface, id);

-- INDEX: messages_t49_interface_id_idx1
CREATE INDEX messages_t49_interface_id_idx1 ON ONLY messages_t49 USING btree (interface, id) WHERE (status = 3);

-- INDEX: messages_t49_interface_partition_key_id_idx
CREATE INDEX messages_t49_interface_partition_key_id_idx ON ONLY messages_t49 USING btree (interface, partition_key, id) WHERE (status = 0);

-- INDEX: messages_t7_interface_id_idx
CREATE INDEX messages_t7_interface_id_idx ON ONLY messages_t7 USING btree (interface, id);

-- INDEX: messages_t7_interface_id_idx1
CREATE INDEX messages_t7_interface_id_idx1 ON ONLY messages_t7 USING btree (interface, id) WHERE (status = 3);

-- INDEX: messages_t7_interface_partition_key_id_idx
CREATE INDEX messages_t7_interface_partition_key_id_idx ON ONLY messages_t7 USING btree (interface, partition_key, id) WHERE (status = 0);

-- INDEX: release_checks_release
CREATE INDEX release_checks_release ON release_checks USING btree (release_id, at);

-- INDEX: releases_stored_at
CREATE INDEX releases_stored_at ON releases USING btree (stored_at);

-- INDEX: user_names_user
CREATE INDEX user_names_user ON user_names USING btree (user_id);

-- INDEX: user_names_value
CREATE INDEX user_names_value ON user_names USING btree (lower(value));

-- INDEX: users_directory_id
CREATE UNIQUE INDEX users_directory_id ON users USING btree (directory_id) WHERE (directory_id IS NOT NULL);

-- INDEX: users_username
CREATE UNIQUE INDEX users_username ON users USING btree (lower(username));

-- INDEX ATTACH: deliveries_t21_destination_id_message_id_idx
ALTER INDEX deliveries_quarantined ATTACH PARTITION deliveries_t21_destination_id_message_id_idx;

-- INDEX ATTACH: deliveries_t21_destination_id_message_id_partition_key_idx
ALTER INDEX deliveries_queue ATTACH PARTITION deliveries_t21_destination_id_message_id_partition_key_idx;

-- INDEX ATTACH: deliveries_t21_pkey
ALTER INDEX deliveries_pkey ATTACH PARTITION deliveries_t21_pkey;

-- INDEX ATTACH: deliveries_t49_destination_id_message_id_idx
ALTER INDEX deliveries_quarantined ATTACH PARTITION deliveries_t49_destination_id_message_id_idx;

-- INDEX ATTACH: deliveries_t49_destination_id_message_id_partition_key_idx
ALTER INDEX deliveries_queue ATTACH PARTITION deliveries_t49_destination_id_message_id_partition_key_idx;

-- INDEX ATTACH: deliveries_t49_pkey
ALTER INDEX deliveries_pkey ATTACH PARTITION deliveries_t49_pkey;

-- INDEX ATTACH: deliveries_t7_destination_id_message_id_idx
ALTER INDEX deliveries_quarantined ATTACH PARTITION deliveries_t7_destination_id_message_id_idx;

-- INDEX ATTACH: deliveries_t7_destination_id_message_id_partition_key_idx
ALTER INDEX deliveries_queue ATTACH PARTITION deliveries_t7_destination_id_message_id_partition_key_idx;

-- INDEX ATTACH: deliveries_t7_pkey
ALTER INDEX deliveries_pkey ATTACH PARTITION deliveries_t7_pkey;

-- INDEX ATTACH: messages_t21_interface_id_idx
ALTER INDEX messages_by_interface ATTACH PARTITION messages_t21_interface_id_idx;

-- INDEX ATTACH: messages_t21_interface_id_idx1
ALTER INDEX messages_quarantined ATTACH PARTITION messages_t21_interface_id_idx1;

-- INDEX ATTACH: messages_t21_interface_partition_key_id_idx
ALTER INDEX messages_pending ATTACH PARTITION messages_t21_interface_partition_key_id_idx;

-- INDEX ATTACH: messages_t21_pkey
ALTER INDEX messages_pkey ATTACH PARTITION messages_t21_pkey;

-- INDEX ATTACH: messages_t49_interface_id_idx
ALTER INDEX messages_by_interface ATTACH PARTITION messages_t49_interface_id_idx;

-- INDEX ATTACH: messages_t49_interface_id_idx1
ALTER INDEX messages_quarantined ATTACH PARTITION messages_t49_interface_id_idx1;

-- INDEX ATTACH: messages_t49_interface_partition_key_id_idx
ALTER INDEX messages_pending ATTACH PARTITION messages_t49_interface_partition_key_id_idx;

-- INDEX ATTACH: messages_t49_pkey
ALTER INDEX messages_pkey ATTACH PARTITION messages_t49_pkey;

-- INDEX ATTACH: messages_t7_interface_id_idx
ALTER INDEX messages_by_interface ATTACH PARTITION messages_t7_interface_id_idx;

-- INDEX ATTACH: messages_t7_interface_id_idx1
ALTER INDEX messages_quarantined ATTACH PARTITION messages_t7_interface_id_idx1;

-- INDEX ATTACH: messages_t7_interface_partition_key_id_idx
ALTER INDEX messages_pending ATTACH PARTITION messages_t7_interface_partition_key_id_idx;

-- INDEX ATTACH: messages_t7_pkey
ALTER INDEX messages_pkey ATTACH PARTITION messages_t7_pkey;

-- FK CONSTRAINT: alert_deliveries alert_deliveries_event_id_fkey
ALTER TABLE ONLY alert_deliveries
    ADD CONSTRAINT alert_deliveries_event_id_fkey FOREIGN KEY (event_id) REFERENCES alert_events(id) ON DELETE CASCADE;

-- FK CONSTRAINT: api_sessions api_sessions_token_id_fkey
ALTER TABLE ONLY api_sessions
    ADD CONSTRAINT api_sessions_token_id_fkey FOREIGN KEY (token_id) REFERENCES api_tokens(id);

-- FK CONSTRAINT: api_sessions api_sessions_user_id_fkey
ALTER TABLE ONLY api_sessions
    ADD CONSTRAINT api_sessions_user_id_fkey FOREIGN KEY (user_id) REFERENCES users(id);

-- FK CONSTRAINT: api_tokens api_tokens_user_id_fkey
ALTER TABLE ONLY api_tokens
    ADD CONSTRAINT api_tokens_user_id_fkey FOREIGN KEY (user_id) REFERENCES users(id);

-- FK CONSTRAINT: deployment_changes deployment_changes_deployment_id_fkey
ALTER TABLE ONLY deployment_changes
    ADD CONSTRAINT deployment_changes_deployment_id_fkey FOREIGN KEY (deployment_id) REFERENCES deployments(id) ON DELETE CASCADE;

-- FK CONSTRAINT: deployment_changes deployment_changes_from_version_fkey
ALTER TABLE ONLY deployment_changes
    ADD CONSTRAINT deployment_changes_from_version_fkey FOREIGN KEY (from_version) REFERENCES code_versions(id);

-- FK CONSTRAINT: deployment_changes deployment_changes_to_version_fkey
ALTER TABLE ONLY deployment_changes
    ADD CONSTRAINT deployment_changes_to_version_fkey FOREIGN KEY (to_version) REFERENCES code_versions(id);

-- FK CONSTRAINT: deployment_variables deployment_variables_deployment_id_fkey
ALTER TABLE ONLY deployment_variables
    ADD CONSTRAINT deployment_variables_deployment_id_fkey FOREIGN KEY (deployment_id) REFERENCES deployments(id) ON DELETE CASCADE;

-- FK CONSTRAINT: deployments deployments_interface_set_fkey
ALTER TABLE ONLY deployments
    ADD CONSTRAINT deployments_interface_set_fkey FOREIGN KEY (interface_set) REFERENCES interface_sets(id);

-- FK CONSTRAINT: destination_activity destination_activity_destination_id_fkey
ALTER TABLE ONLY destination_activity
    ADD CONSTRAINT destination_activity_destination_id_fkey FOREIGN KEY (destination_id) REFERENCES destinations(id);

-- FK CONSTRAINT: docs_history docs_history_deployment_id_fkey
ALTER TABLE ONLY docs_history
    ADD CONSTRAINT docs_history_deployment_id_fkey FOREIGN KEY (deployment_id) REFERENCES deployments(id) ON DELETE SET NULL;

-- FK CONSTRAINT: interface_owners interface_owners_instance_fkey
ALTER TABLE ONLY interface_owners
    ADD CONSTRAINT interface_owners_instance_fkey FOREIGN KEY (instance) REFERENCES engines(instance) ON DELETE CASCADE;

-- FK CONSTRAINT: interface_versions interface_versions_deployment_id_fkey
ALTER TABLE ONLY interface_versions
    ADD CONSTRAINT interface_versions_deployment_id_fkey FOREIGN KEY (deployment_id) REFERENCES deployments(id);

-- FK CONSTRAINT: interface_versions interface_versions_version_id_fkey
ALTER TABLE ONLY interface_versions
    ADD CONSTRAINT interface_versions_version_id_fkey FOREIGN KEY (version_id) REFERENCES code_versions(id);

-- FK CONSTRAINT: link_received link_received_stream_fkey
ALTER TABLE ONLY link_received
    ADD CONSTRAINT link_received_stream_fkey FOREIGN KEY (stream) REFERENCES link_streams(key);

-- FK CONSTRAINT: message_actions message_actions_destination_id_fkey
ALTER TABLE ONLY message_actions
    ADD CONSTRAINT message_actions_destination_id_fkey FOREIGN KEY (destination_id) REFERENCES destinations(id);

-- FK CONSTRAINT: message_actions message_actions_token_id_fkey
ALTER TABLE ONLY message_actions
    ADD CONSTRAINT message_actions_token_id_fkey FOREIGN KEY (token_id) REFERENCES api_tokens(id);

-- FK CONSTRAINT: message_actions message_actions_user_id_fkey
ALTER TABLE ONLY message_actions
    ADD CONSTRAINT message_actions_user_id_fkey FOREIGN KEY (user_id) REFERENCES users(id);

-- FK CONSTRAINT: release_checks release_checks_release_id_fkey
ALTER TABLE ONLY release_checks
    ADD CONSTRAINT release_checks_release_id_fkey FOREIGN KEY (release_id) REFERENCES releases(id);

-- FK CONSTRAINT: user_names user_names_user_id_fkey
ALTER TABLE ONLY user_names
    ADD CONSTRAINT user_names_user_id_fkey FOREIGN KEY (user_id) REFERENCES users(id) ON DELETE CASCADE;

-- FK CONSTRAINT: user_settings user_settings_user_id_fkey
ALTER TABLE ONLY user_settings
    ADD CONSTRAINT user_settings_user_id_fkey FOREIGN KEY (user_id) REFERENCES users(id);


--
-- PostgreSQL database dump complete
--
