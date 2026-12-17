-- Upgrade: marks standby engines (1.2.2, the official build's automatic failover) and adds the fence a delivery's status passes: an engine another took over from can't record what it sent.
-- Heavy: none
ALTER TABLE engines ADD COLUMN standby boolean NOT NULL DEFAULT false;

-- True, or an error (SQLSTATE DU001) when another engine owns the interface of `destination`:
-- `engine` was cut off (a frozen VM, a lost network) long enough for a standby to claim its
-- interfaces, and must stop sending. NULL `engine` (tools, tests) and an unowned interface pass.
CREATE FUNCTION ductus_fence(destination integer, engine text) RETURNS boolean
LANGUAGE plpgsql STABLE AS $$
DECLARE
    holder text;
BEGIN
    IF engine IS NULL THEN
        RETURN true;
    END IF;
    SELECT o.instance INTO holder
    FROM destinations d JOIN interface_owners o ON o.interface = d.interface
    WHERE d.id = destination;
    IF holder IS NOT NULL AND holder <> engine THEN
        RAISE EXCEPTION 'engine % no longer runs this interface: engine % took it over', engine, holder
            USING ERRCODE = 'DU001';
    END IF;
    RETURN true;
END
$$;
