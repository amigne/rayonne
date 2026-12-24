-- A code of the authenticator app is only accepted once: this is the period of
-- 30 seconds of the last one.
ALTER TABLE users ADD COLUMN totp_last_step bigint;

-- Codes that replace the authenticator app, each of them once. Like tokens, only
-- their hashes are kept.
CREATE TABLE recovery_codes (
    user_id   uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash text NOT NULL,
    used_at   timestamptz,
    PRIMARY KEY (user_id, code_hash)
);
