-- The same change made to many books, how far it is, and what to put back if the one who asked
-- changes their mind. They are forgotten a day later.
CREATE TABLE book_edits (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    fields text[] NOT NULL,
    total int NOT NULL,
    done int NOT NULL DEFAULT 0,
    -- Books that have other values than before.
    changed int NOT NULL DEFAULT 0,
    -- Why nothing was changed, and the title of the book that prevented it.
    error jsonb,
    error_book text,
    -- The values are being put back, or were.
    is_undo boolean NOT NULL DEFAULT false,
    is_over boolean NOT NULL DEFAULT false,
    -- A server that stops leaves it unfinished, and the books as they were.
    seen_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX book_edits_user_idx ON book_edits (user_id);
CREATE INDEX book_edits_library_idx ON book_edits (library_id);

CREATE TABLE book_edit_values (
    edit_id uuid NOT NULL REFERENCES book_edits (id) ON DELETE CASCADE,
    book_id uuid NOT NULL REFERENCES books (id) ON DELETE CASCADE,
    before jsonb NOT NULL,
    after jsonb NOT NULL,
    PRIMARY KEY (edit_id, book_id)
);
CREATE INDEX book_edit_values_book_idx ON book_edit_values (book_id);
