-- The covers of EPUBs that do not name them are found since 0.0.1. Those of the books that
-- have none are looked for again, once for each file.
ALTER TABLE book_formats
    -- The file whose cover was looked for: it waits for that while this is not `object_key`.
    ADD COLUMN cover_key text,
    -- How many times it was started, in case it stops the program each time.
    ADD COLUMN cover_tries smallint NOT NULL DEFAULT 0;

CREATE INDEX idx_books_without_cover ON books (id)
    WHERE cover_object_key IS NULL AND deleted_at IS NULL;
