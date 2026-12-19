-- Upgrade: adds node pools and roles (1.2.5, the official build's clustering): which pools a cluster member runs and whether it takes input, delivers, or both.
-- Heavy: none
-- The pools a cluster member runs (`ductus run --pool`): NULL for an engine started without
-- `--pool` (the pool `default`). Shown on the Overview; the member chose its interfaces by them.
ALTER TABLE engines ADD COLUMN pools text[];

-- What a cluster member does (`ductus run --role`): `intake` (listens and stores, reads no lane),
-- `deliver` (reads lanes, listens for nothing), or NULL for both. The coordinator leases lanes
-- only to members that deliver, and gives interfaces' file pickup and schedules only to members
-- that take input.
ALTER TABLE engines ADD COLUMN role text;
