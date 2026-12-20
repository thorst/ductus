-- Upgrade: lets an alert be about the new `hotspot` state (1.2.7: one lane carries most of an interface's messages).
-- Heavy: none
-- `alert_state.state` names the health state an alert is about; this adds `hotspot` to those it
-- accepts. A check constraint on a small table: replaced in one statement each way.
ALTER TABLE alert_state DROP CONSTRAINT alert_state_state_check;
ALTER TABLE alert_state ADD CONSTRAINT alert_state_state_check CHECK (state = ANY (ARRAY['ok', 'error', 'stalled', 'behind', 'stopped', 'silent', 'missed', 'certificate', 'keyless', 'hotspot']));
