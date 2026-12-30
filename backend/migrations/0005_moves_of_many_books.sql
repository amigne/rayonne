-- Many books that go to another library, one after the other: how far it is, for the one who
-- asked. They are forgotten a day later.
CREATE TABLE book_moves (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    from_library uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    to_library uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    books uuid[] NOT NULL,
    done int NOT NULL DEFAULT 0,
    -- The first ones that could not be moved, with why, and how many they are.
    stayed jsonb NOT NULL DEFAULT '[]',
    stayed_count int NOT NULL DEFAULT 0,
    -- Why the others were not tried.
    error jsonb,
    is_over boolean NOT NULL DEFAULT false,
    started_at timestamptz NOT NULL DEFAULT now(),
    -- A server that stops leaves it unfinished.
    seen_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX book_moves_user_idx ON book_moves (user_id);
CREATE INDEX book_moves_from_idx ON book_moves (from_library);
CREATE INDEX book_moves_to_idx ON book_moves (to_library);
