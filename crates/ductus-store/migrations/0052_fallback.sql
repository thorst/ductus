-- Upgrade: records which deliveries went to a destination's fallback, and lets an alert be about a destination on its fallback (1.2.8).
-- Heavy: none
-- `deliveries.fallback` is true for a message a destination sent to its `fallback:` receiver
-- (null otherwise, as on every delivery before 1.2.8). A nullable column without a default:
-- added to every partition without rewriting any, and 1 byte on the rows that set it.
ALTER TABLE deliveries ADD COLUMN fallback boolean;
-- `alert_state.state` names the health state an alert is about; this adds `fallback`. A check
-- constraint on a small table: replaced in one statement each way.
ALTER TABLE alert_state DROP CONSTRAINT alert_state_state_check;
ALTER TABLE alert_state ADD CONSTRAINT alert_state_state_check CHECK (state = ANY (ARRAY['ok', 'error', 'stalled', 'behind', 'stopped', 'silent', 'missed', 'certificate', 'keyless', 'hotspot', 'fallback']));
