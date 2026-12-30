-- Upgrade: WORM (1.3.8, the official build): a cold segment's object can be locked in its store until a date (`archive.cold.lock`); its row says until when, and nothing deletes the row before.
-- Heavy: none: columns added without a rewrite, an index over locked segments only (none yet), and a trigger.

-- `lock_until`: the date the store itself keeps the object until (S3 Object Lock, Azure's
-- immutability policy), as read back from it after locking. NULL: not locked.
-- `cold_version`: the object's version in a bucket or container that keeps versions (a lock needs
-- one). Reading and deleting name it: deleting an object there without its version only hides it,
-- and keeps its bytes.
ALTER TABLE archive_segments
    ADD COLUMN lock_until timestamptz,
    ADD COLUMN cold_version text;
ALTER TABLE archive_cold_deletes ADD COLUMN cold_version text;

-- Only locked segments are in it, so an archive without locks pays nothing for it.
CREATE INDEX archive_segments_locked ON archive_segments (interface, lock_until) WHERE lock_until IS NOT NULL;

-- A locked segment's row stays until its date: without it nothing would know of an object that
-- can't be deleted. The purge skips them; this stops what doesn't know to (an engine older than
-- 1.3.8 after a rollback, a DELETE typed by hand). A partition dropped whole goes past it.
CREATE FUNCTION ductus_refuse_locked_segment() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    RAISE EXCEPTION 'archive segment % of % is locked until % (archive.cold.lock): it can''t be deleted before',
        OLD.id, OLD.interface, OLD.lock_until USING ERRCODE = 'restrict_violation';
END $$;
CREATE TRIGGER archive_segments_locked BEFORE DELETE ON archive_segments
    FOR EACH ROW WHEN (OLD.lock_until > now()) EXECUTE FUNCTION ductus_refuse_locked_segment();

-- An engine of 1.3.8 or later says so: its purge leaves locked segments alone. Segments are locked
-- only while no running engine says `false`.
ALTER TABLE engines ADD COLUMN cold_lock boolean NOT NULL DEFAULT false;
