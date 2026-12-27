-- Pages that a slower engine reads again, once for each of its versions, and whose better
-- text is kept.
ALTER TABLE scan_pages
    -- The first reading was difficult, or missed a part of the page.
    ADD COLUMN is_doubtful boolean NOT NULL DEFAULT false,
    -- Most of the words that were found do not exist.
    ADD COLUMN is_poor boolean NOT NULL DEFAULT false,
    -- Someone asked for it.
    ADD COLUMN second_asked boolean NOT NULL DEFAULT false,
    ADD COLUMN second_tries smallint NOT NULL DEFAULT 0,
    -- The version that read it again, even if its text was not kept.
    ADD COLUMN second_version text;
CREATE INDEX scan_pages_second ON scan_pages (book_id, format)
    WHERE is_doubtful OR second_asked;

-- The search does not have the last changes of its pages yet.
ALTER TABLE scans ADD COLUMN is_behind boolean NOT NULL DEFAULT false;
