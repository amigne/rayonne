-- Links that let someone choose a new password, at most one for each account.
CREATE TABLE password_links (
    user_id    uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    token_hash text NOT NULL UNIQUE,  -- hash of the token, which is not stored itself
    -- The administrator who made it, or null for the command of the server.
    made_by    uuid REFERENCES users(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);

CREATE INDEX sessions_expires_at_idx ON sessions (expires_at);
