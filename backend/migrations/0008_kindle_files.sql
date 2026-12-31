-- The versions for reading of the files for Kindle: EPUBs that only the server uses, next to
-- the originals. They are made in the background.
CREATE TABLE reading_copies (
    book_id    uuid NOT NULL,
    format     text NOT NULL,
    -- The original that was read, and the version of what read it. Another one is made when
    -- they are no longer the current ones.
    source_key text,
    version    integer,
    object_key text UNIQUE,
    size       bigint NOT NULL DEFAULT 0,
    -- Why there is none: `protected` or `failed`.
    reason     text CHECK (reason IN ('protected', 'failed')),
    -- The original that is being read, and how many times this was started, in case it stops
    -- the program each time.
    try_key    text,
    tries      smallint NOT NULL DEFAULT 0,
    PRIMARY KEY (book_id, format),
    FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE
);

CREATE TRIGGER reading_copy_deleted AFTER DELETE ON reading_copies
    FOR EACH ROW WHEN (OLD.object_key IS NOT NULL) EXECUTE FUNCTION discard_scan_copy();

CREATE TRIGGER reading_copy_replaced AFTER UPDATE OF object_key ON reading_copies
    FOR EACH ROW WHEN (OLD.object_key IS NOT NULL AND OLD.object_key IS DISTINCT FROM NEW.object_key)
    EXECUTE FUNCTION discard_scan_copy();
