-- Upgrade: database health (1.3.2): new message and delivery partitions get autovacuum settings of their own, and a table for the maintenance the engine finds needed.
-- Heavy: none
-- Partitions made before this keep the server's defaults until they expire; nothing existing is
-- rewritten.

-- Every delivery is updated at least once (pending, then sent), so a day's partition of
-- `deliveries` ends up all dead row versions, and its message's row is updated too. At the server's
-- default (vacuum at 20% dead) a 10 M-row day waits for 2 M dead rows before autovacuum cleans it;
-- at 5%, 500 k: smaller runs, more often, and the planner's numbers current within the hour.
CREATE OR REPLACE FUNCTION ductus_create_tier_partition(tab text, tier integer, day date) RETURNS text
    LANGUAGE plpgsql
    AS $$
DECLARE
    unit  text := ductus_tier_unit(tier);
    first date := date_trunc(unit, day::timestamp)::date;
    name  text := format('%s_t%s_%s', tab, tier, to_char(first, 'YYYYMMDD'));
BEGIN
    IF to_regclass(name) IS NULL THEN
        BEGIN
            EXECUTE format('CREATE TABLE %I PARTITION OF %I FOR VALUES FROM (%L) TO (%L) WITH (%s)',
                name, tab || '_t' || tier, first::timestamp AT TIME ZONE 'UTC',
                (first + ('1 ' || unit)::interval) AT TIME ZONE 'UTC', ductus_partition_autovacuum());
        EXCEPTION WHEN duplicate_table OR unique_violation THEN
            NULL; -- another session created it first
        END;
    END IF;
    RETURN name;
END $$;

CREATE OR REPLACE FUNCTION ductus_ensure_delivery_partitions(tier integer) RETURNS void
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
            EXECUTE format('CREATE TABLE IF NOT EXISTS %I PARTITION OF %I %s WITH (%s)', p.name,
                'deliveries_t' || tier, p.bounds, ductus_partition_autovacuum());
        EXCEPTION WHEN duplicate_table OR unique_violation THEN
            NULL;
        END;
    END LOOP;
END $_$;

-- The storage parameters above, in one place (docs/operate/database.md explains them).
CREATE FUNCTION ductus_partition_autovacuum() RETURNS text
    LANGUAGE sql IMMUTABLE
    AS $$ SELECT 'autovacuum_vacuum_scale_factor = 0.05, autovacuum_analyze_scale_factor = 0.02' $$;

-- Maintenance the engine found needed and hasn't finished (`ductus_runtime::maintenance`): a row
-- per task ("vacuum messages_t7_20261225", "compact …", "reindex …"), deleted once it's done or no
-- longer needed. A task needed for a day opens the `database` alert: with `maintenance: auto` the
-- engine couldn't do it (outside the window, locks, errors); with `report`, nobody did.
CREATE TABLE database_maintenance (
    task text PRIMARY KEY,
    action text NOT NULL,
    target text NOT NULL,
    why text NOT NULL,
    first_needed timestamptz NOT NULL DEFAULT now(),
    tries integer NOT NULL DEFAULT 0,
    last_tried timestamptz,
    last_error text
);
