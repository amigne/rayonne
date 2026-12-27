-- PDFs made from those that are only images, with their recognised text: another file, next
-- to the original.
CREATE TABLE scan_copies (
    book_id uuid NOT NULL,
    format text NOT NULL,
    state text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'ready', 'refused')),
    -- Why it was refused: `signed`, `protected` or `failed`.
    reason text,
    tries smallint NOT NULL DEFAULT 0,
    queued_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    -- The original, and what `scans.changes` was, when this copy was made.
    source_key text,
    made_from bigint,
    object_key text UNIQUE,
    size bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (book_id, format),
    FOREIGN KEY (book_id, format) REFERENCES scans ON DELETE CASCADE
);
CREATE INDEX scan_copies_waiting ON scan_copies (queued_at) WHERE state = 'waiting';

-- Increases each time that the text of a page changes.
ALTER TABLE scans ADD COLUMN changes bigint NOT NULL DEFAULT 0;

-- Whatever deletes or replaces a copy, its file is then removed from storage. Someone may
-- be receiving it.
CREATE FUNCTION discard_scan_copy() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO discarded_files (object_key, removable_at, size)
        VALUES (OLD.object_key, now() + interval '1 hour', OLD.size)
        ON CONFLICT DO NOTHING;
    RETURN NULL;
END
$$;
CREATE TRIGGER scan_copy_deleted AFTER DELETE ON scan_copies
    FOR EACH ROW WHEN (OLD.object_key IS NOT NULL) EXECUTE FUNCTION discard_scan_copy();
CREATE TRIGGER scan_copy_replaced AFTER UPDATE OF object_key ON scan_copies
    FOR EACH ROW WHEN (OLD.object_key IS NOT NULL AND OLD.object_key IS DISTINCT FROM NEW.object_key)
    EXECUTE FUNCTION discard_scan_copy();
