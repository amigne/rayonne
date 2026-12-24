-- Books that no library has, and that a user does not want to be recommended.
-- What tells them apart is kept, since only their source knows them.
CREATE TABLE absent_dismissals (
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    source     text NOT NULL,
    source_id  text NOT NULL,
    title      text NOT NULL,
    authors    text[] NOT NULL,
    series     text,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, source, source_id)
);
