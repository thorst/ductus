-- Upgrade: adds a second factor to local accounts (one-time codes from an app, recovery codes)
-- Heavy: none
--
-- Five columns on `users`, all empty: adding them rewrites nothing (the catalog only). An
-- engine before 1.0.2 never reads them, so going back still works; its sign-in then asks only
-- for the password.
--
-- The app's key has to be read back to check a code, so it is kept sealed with the engine's
-- DUCTUS_SECRET_KEY (ductus_core::totp), never in the clear; recovery codes only by their
-- SHA-256.

ALTER TABLE users
    -- The app's key, sealed: a nonce, then the ciphertext. NULL: no second factor.
    ADD COLUMN second_factor_key bytea,
    -- A key shown to be scanned and not yet confirmed with a code from the app.
    ADD COLUMN second_factor_pending bytea,
    ADD COLUMN second_factor_at timestamp with time zone,
    -- The last 30-second step whose code was taken: a code works once.
    ADD COLUMN second_factor_step bigint,
    -- The SHA-256 of each recovery code not used yet.
    ADD COLUMN recovery_codes bytea[] DEFAULT '{}'::bytea[] NOT NULL;
