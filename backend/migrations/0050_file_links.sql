-- Links that a token was given to receive or to send one file, for a few minutes. They stop
-- working with it.
CREATE TABLE file_links (
    -- Of the secret part of the link, which is not kept.
    ticket_hash text PRIMARY KEY,
    token_id    uuid NOT NULL REFERENCES api_tokens (id) ON DELETE CASCADE,
    -- The library that gets a new book, or else the book whose file it is.
    library_id  uuid REFERENCES libraries (id) ON DELETE CASCADE,
    book_id     uuid REFERENCES books (id) ON DELETE CASCADE,
    -- The file to receive. Null for a file to send.
    format      text,
    -- What to write in the record of a new book.
    record      jsonb,
    -- Whether the file replaces the one of the same format.
    replaces    boolean NOT NULL DEFAULT false,
    expires_at  timestamptz NOT NULL,
    CHECK ((library_id IS NULL) <> (book_id IS NULL)),
    CHECK (format IS NULL OR book_id IS NOT NULL)
);
CREATE INDEX idx_file_links_token ON file_links (token_id);
CREATE INDEX idx_file_links_library ON file_links (library_id);
CREATE INDEX idx_file_links_book ON file_links (book_id);
