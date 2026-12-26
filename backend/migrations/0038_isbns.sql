-- The ISBNs that files name, and where what is known of a book comes from.

ALTER TABLE book_formats
    -- The file that was read for this: it waits while this is not `object_key`.
    ADD COLUMN isbn_key text,
    -- {"sure", "candidates": [{"isbn", "edition"}]}
    ADD COLUMN isbns jsonb;
-- Books that are already there stay as they are.
UPDATE book_formats SET isbn_key = object_key;
CREATE INDEX idx_book_formats_isbn ON book_formats (book_id)
    WHERE object_key IS NOT NULL AND isbn_key IS DISTINCT FROM object_key;

-- Without a row, nobody knows.
CREATE TABLE book_origins (
    book_id uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    -- As `PATCH /books/{id}` calls it, or 'isbn'.
    field   text NOT NULL,
    -- 'file' or 'person'.
    origin  text NOT NULL,
    PRIMARY KEY (book_id, field)
);
