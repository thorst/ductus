-- Upgrade: search (1.3.4): messages get indexes by key (the MRN) and by control id (MSH-10). Partitions made from now on get them as they're made; database maintenance builds them on the partitions already there, in its window, without holding up writes.
-- Heavy: none

-- `ON ONLY`: the index is made on the partitioned table alone (instantly, holding up nothing),
-- marked invalid until every partition has its own. `messages` is partitioned twice (by tier,
-- then by day or week; the held area by month), so each tier's table gets its own `ON ONLY`
-- index, attached to the top one: a partition made under it from now on gets the index with it.
CREATE INDEX messages_by_key ON ONLY messages (ordering_key, received_at);
CREATE INDEX messages_by_control_id ON ONLY messages (control_id);

DO $$
DECLARE
    p record;
BEGIN
    FOR p IN
        SELECT c.relname::text AS name FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid
        WHERE i.inhparent = 'messages'::regclass AND c.relkind = 'p'
    LOOP
        EXECUTE format('CREATE INDEX %I ON ONLY %I (ordering_key, received_at)', p.name || '_by_key', p.name);
        EXECUTE format('ALTER INDEX messages_by_key ATTACH PARTITION %I', p.name || '_by_key');
        EXECUTE format('CREATE INDEX %I ON ONLY %I (control_id)', p.name || '_by_control_id', p.name);
        EXECUTE format('ALTER INDEX messages_by_control_id ATTACH PARTITION %I', p.name || '_by_control_id');
    END LOOP;
END $$;
