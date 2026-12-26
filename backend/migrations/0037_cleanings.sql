-- Owners start the cleaning of files themselves, and follow what is decided.

ALTER TABLE book_formats
    ADD COLUMN cleaned_at timestamptz,
    -- Order in which files were looked at, to follow the log.
    ADD COLUMN clean_number bigint;
CREATE SEQUENCE clean_numbers;
UPDATE book_formats SET cleaned_at = now(), clean_number = nextval('clean_numbers')
    WHERE clean_result IS NOT NULL;
CREATE INDEX idx_book_formats_clean_number ON book_formats (clean_number);

-- The last cleaning that was asked for in each library.
CREATE TABLE cleanings (
    library_id uuid PRIMARY KEY REFERENCES libraries(id) ON DELETE CASCADE,
    started_by uuid REFERENCES users(id) ON DELETE SET NULL,
    started_at timestamptz NOT NULL DEFAULT now(),
    ended_at   timestamptz,
    -- Before all was done.
    stopped    boolean NOT NULL DEFAULT false,
    -- Libraries take turns.
    worked_at  timestamptz
);
CREATE INDEX idx_cleanings_running ON cleanings (worked_at) WHERE ended_at IS NULL;

CREATE TABLE cleaning_files (
    book_id    uuid NOT NULL,
    format     text NOT NULL,
    library_id uuid NOT NULL REFERENCES cleanings(library_id) ON DELETE CASCADE,
    -- As `book_formats.clean_result`. Waits without it; 'stopped' if it was given up.
    result     text,
    saved      bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (book_id, format),
    FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE
);
CREATE INDEX idx_cleaning_files_library ON cleaning_files (library_id, result);

-- What the check of the new file found: {"difference", "file"}.
ALTER TABLE book_formats ALTER COLUMN clean_detail TYPE jsonb USING NULL;
