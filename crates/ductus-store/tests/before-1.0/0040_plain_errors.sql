-- Upgrade: adds each destination's last error in words that can't quote a message (instant: a nullable column without a default rewrites nothing)
-- Heavy: none
--
-- 0.9.5: a failure has two texts. The full one (what the code threw, the receiver's answer) can
-- quote the message, so it stays with the message, for people with the `payloads` permission. What
-- health summaries and alerts say is the plain one, kept here across restarts. Its own column, not
-- `last_error`: that holds what earlier versions wrote, full texts, and an earlier version still
-- running beside this one writes there.
ALTER TABLE destination_activity ADD COLUMN last_error_plain text;
