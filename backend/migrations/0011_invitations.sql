-- Accounts created by invitation, when registration is closed, which is the default. The
-- person receives a link by email, whose token works once and for a limited time, then
-- chooses a name and a password.

-- Name that is shown, given when the account is created.
ALTER TABLE users ADD COLUMN IF NOT EXISTS name text;

CREATE TABLE invitations (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    token_hash      text NOT NULL UNIQUE, -- hash of the token, which is not stored itself
    email           citext NOT NULL,
    is_global_admin boolean NOT NULL DEFAULT false,
    library_id      uuid REFERENCES libraries(id) ON DELETE CASCADE,
    library_role    library_role,
    can_download    boolean NOT NULL DEFAULT false,
    expires_at      timestamptz NOT NULL,
    accepted_at     timestamptz, -- when it was used
    created_at      timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX invitations_email_idx ON invitations (email);
