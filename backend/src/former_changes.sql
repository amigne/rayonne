-- What the first release changes in a database made by the former migrations, that these
-- did not have. `0001_init.sql` explains it.
ALTER TABLE book_formats
    ADD COLUMN index_key text,
    ADD COLUMN index_tries smallint NOT NULL DEFAULT 0,
    ADD COLUMN pages_try_key text,
    ADD COLUMN pages_tries smallint NOT NULL DEFAULT 0;

ALTER TABLE invitations
    ADD COLUMN invited_by uuid REFERENCES users(id) ON DELETE CASCADE;

CREATE TABLE password_links (
    user_id    uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    token_hash text NOT NULL UNIQUE,
    made_by    uuid REFERENCES users(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);

CREATE INDEX sessions_expires_at_idx ON sessions (expires_at);

CREATE TABLE master_key_check (
    only_row  boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    proof     bytea NOT NULL,
    changing  boolean NOT NULL DEFAULT false
);

ALTER TABLE imports
    ADD COLUMN catalogue_tries smallint NOT NULL DEFAULT 0;
