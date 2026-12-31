-- Libraries that someone hides, for their own account only.
ALTER TABLE library_members ADD COLUMN hidden boolean NOT NULL DEFAULT false;
-- How long they stay shown once the password was given.
ALTER TABLE users ADD COLUMN hidden_minutes smallint NOT NULL DEFAULT 5
    CHECK (hidden_minutes BETWEEN 1 AND 240);

-- Until when a session shows them. Null when it does not: also after someone hid them at once.
ALTER TABLE sessions ADD COLUMN shown_until timestamptz;

-- The hidden library that each page of a session has open: it stays shown while the page says so.
CREATE TABLE session_pages (
    token_hash text NOT NULL REFERENCES sessions(token_hash) ON DELETE CASCADE,
    page       uuid NOT NULL,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    seen_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (token_hash, page)
);
CREATE INDEX session_pages_library_id_idx ON session_pages (library_id);
