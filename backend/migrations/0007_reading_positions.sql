-- Where each user stopped reading each format of a book. The place is JSON that only the
-- interface understands: a CFI for EPUB, a page number for PDF and CBZ…
CREATE TABLE reading_positions (
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format     text NOT NULL,
    position   jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, book_id, format)
);
