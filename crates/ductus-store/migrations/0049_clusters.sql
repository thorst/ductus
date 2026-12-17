-- Upgrade: adds clusters (1.2.3, the official build's clustering): engines that share their interfaces' lanes, each lane leased to one of them, and the fence a clustered engine's delivery statuses pass.
-- Heavy: none
ALTER TABLE engines ADD COLUMN cluster text;

-- The members of a cluster that run each interface (an engine outside a cluster has none): who a
-- lane may be leased to. Written with the claim; removed when the engine stops or by the
-- cluster's coordinator once the engine ended.
CREATE TABLE interface_members (
    interface text NOT NULL,
    instance text NOT NULL,
    since timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (interface, instance)
);

-- Which member of a cluster reads each lane of a clustered interface. `moving_to`: the coordinator
-- moves the lane there; the holder keeps it until its workers have saved what they had in hand,
-- then hands it over (only then does the other read it). No row: nobody reads the lane yet.
CREATE TABLE lane_leases (
    interface text NOT NULL,
    lane integer NOT NULL,
    instance text NOT NULL,
    moving_to text,
    since timestamp with time zone DEFAULT now() NOT NULL,
    PRIMARY KEY (interface, lane)
);
CREATE INDEX lane_leases_instance ON lane_leases (instance);

-- As 0048's, but the interface's owner may be any member of the engine's cluster.
CREATE OR REPLACE FUNCTION ductus_fence(destination integer, engine text) RETURNS boolean
LANGUAGE plpgsql STABLE AS $$
DECLARE
    holder text;
    holder_cluster text;
    mine text;
BEGIN
    IF engine IS NULL THEN
        RETURN true;
    END IF;
    SELECT o.instance, h.cluster INTO holder, holder_cluster
    FROM destinations d JOIN interface_owners o ON o.interface = d.interface
         LEFT JOIN engines h ON h.instance = o.instance
    WHERE d.id = destination;
    IF holder IS NULL OR holder = engine THEN
        RETURN true;
    END IF;
    SELECT e.cluster INTO mine FROM engines e WHERE e.instance = engine;
    IF holder_cluster IS NOT NULL AND holder_cluster = mine THEN
        RETURN true;
    END IF;
    RAISE EXCEPTION 'engine % no longer runs this interface: engine % took it over', engine, holder
        USING ERRCODE = 'DU001';
END
$$;

-- True, or an error (SQLSTATE DU001) when lane `lane` of the interface of `destination` is leased to
-- another engine: `engine`, a member of a cluster, was cut off long enough for the coordinator to
-- give its lane to another member, and must stop sending it. An unleased lane passes (an engine
-- outside a cluster, or nobody's yet).
CREATE FUNCTION ductus_lane_fence(destination integer, lane integer, engine text) RETURNS boolean
LANGUAGE plpgsql STABLE AS $$
DECLARE
    holder text;
BEGIN
    SELECT l.instance INTO holder
    FROM destinations d JOIN lane_leases l ON l.interface = d.interface AND l.lane = ductus_lane_fence.lane
    WHERE d.id = destination;
    IF holder IS NOT NULL AND holder <> engine THEN
        RAISE EXCEPTION 'engine % no longer reads lane % of this interface: engine % does now', engine, lane, holder
            USING ERRCODE = 'DU001';
    END IF;
    RETURN true;
END
$$;
