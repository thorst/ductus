-- Upgrade: adds an operator's pause of a link-sourced interface to interface_activity (instant: nullable columns without a default rewrite nothing)
-- Heavy: none
--
-- 0.8.10.3: an operator on the receiving engine pauses one `source: link` interface (planned
-- maintenance): its sending engines hold their messages, say so on their destination's page, and
-- don't alert until the pause's end (plus the stall threshold). Saved here so it holds across a
-- restart of the receiving engine; ended at `link_paused_until` without anyone acting (the
-- engine reads a pause past its end as no pause, so no task clears the row).
ALTER TABLE interface_activity
    ADD COLUMN link_paused_at    timestamptz,
    ADD COLUMN link_paused_by    text,
    ADD COLUMN link_pause_reason text,
    ADD COLUMN link_paused_until timestamptz;
