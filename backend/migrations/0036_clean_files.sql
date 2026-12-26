-- Files are made smaller in the background, without loss. The new file takes the place
-- of the original: what is known of it is kept here.

ALTER TABLE book_formats
    -- The file that was looked at: it waits for that while this is not `object_key`.
    ADD COLUMN clean_key text,
    -- How many times it was started, in case it stops the program each time.
    ADD COLUMN clean_tries smallint NOT NULL DEFAULT 0,
    -- 'cleaned', 'unchanged', or why the file was left as it was.
    ADD COLUMN clean_result text,
    ADD COLUMN clean_detail text,
    -- What was decided for each part: {"decisions": [...], "left_out"}.
    ADD COLUMN clean_log jsonb,
    -- Of the file that was added, if it was replaced since: to find it if it is added again.
    ADD COLUMN original_sha256 text,
    ADD COLUMN original_size bigint;
CREATE INDEX idx_book_formats_clean ON book_formats (book_id)
    WHERE object_key IS NOT NULL AND clean_key IS DISTINCT FROM object_key
    AND format IN ('EPUB', 'CBZ');

ALTER TABLE discarded_files
    -- Someone may be receiving it.
    ADD COLUMN removable_at timestamptz NOT NULL DEFAULT now(),
    -- Of the files that cleaning replaced, or 0.
    ADD COLUMN size bigint NOT NULL DEFAULT 0;
