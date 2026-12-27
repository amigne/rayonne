-- The Grand Comics Database, which limits how much it can be asked.

-- Requests sent lately, by way of access: without an account, or with a token.
CREATE TABLE source_requests (
    access text NOT NULL,
    at     timestamptz NOT NULL DEFAULT clock_timestamp()
);
CREATE INDEX idx_source_requests ON source_requests (access, at);

-- Until when a source asked to be left alone.
CREATE TABLE source_pauses (
    access text PRIMARY KEY,
    until  timestamptz NOT NULL
);

-- To ask whether an old answer is still right, instead of getting it again.
ALTER TABLE source_answers ADD COLUMN etag text;

ALTER TABLE completions
    -- Waits until a source with a limit can be asked again.
    ADD COLUMN limited boolean NOT NULL DEFAULT false,
    -- What the other sources say was written in the meantime.
    ADD COLUMN draft   boolean NOT NULL DEFAULT false;

ALTER TABLE batch_books
    -- As in `completions`. The others go first.
    ADD COLUMN limited boolean NOT NULL DEFAULT false;

-- The page of a book in each source that knows it, to name them.
CREATE TABLE book_pages (
    book_id uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    source  text NOT NULL,
    url     text NOT NULL,
    PRIMARY KEY (book_id, source)
);
