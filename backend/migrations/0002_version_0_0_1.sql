-- The covers of EPUBs that do not name them are found since 0.0.1. Those of the books that
-- have none are looked for again, once for each file.
ALTER TABLE book_formats
    -- The file whose cover was looked for: it waits for that while this is not `object_key`.
    ADD COLUMN cover_key text,
    -- How many times it was started, in case it stops the program each time.
    ADD COLUMN cover_tries smallint NOT NULL DEFAULT 0;

CREATE INDEX idx_books_without_cover ON books (id)
    WHERE cover_object_key IS NULL AND deleted_at IS NULL;

-- The index of a primary key refuses rows with long texts, such as many names told to be
-- different.
ALTER TABLE distinct_names DROP CONSTRAINT distinct_names_pkey;

CREATE INDEX idx_distinct_names ON distinct_names (library_id, field);

-- As for passages, a book that the model refused is written, so that it is counted among the
-- failures and not sent again until something changes.
ALTER TABLE book_embeddings
    ALTER COLUMN embedding DROP NOT NULL,
    ADD COLUMN error text,
    ADD CHECK ((embedding IS NULL) = (error IS NOT NULL));

-- Tells whether a change of master key that starts again goes to the same key.
ALTER TABLE master_key_check ADD COLUMN new_proof bytea;
