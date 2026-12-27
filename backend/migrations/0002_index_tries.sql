-- The file that is being read for its text, chapters, ISBN and scanned pages, and how many
-- times one of these was started, in case it stops the program each time.
ALTER TABLE book_formats
    ADD COLUMN IF NOT EXISTS index_key text,
    ADD COLUMN IF NOT EXISTS index_tries smallint NOT NULL DEFAULT 0;
