-- Where the pages of a CBR are, encrypted: its list of files is spread over it, and takes one
-- request for each file when the storage is elsewhere.
ALTER TABLE book_formats
    ADD COLUMN outline bytea,
    -- The file that was looked at for this: it waits while this is not `object_key`.
    ADD COLUMN outline_key text;

CREATE INDEX idx_book_formats_outline ON book_formats (book_id)
    WHERE format = 'CBR' AND object_key IS NOT NULL AND outline_key IS DISTINCT FROM object_key;

-- It says nothing of another file.
CREATE FUNCTION forget_outline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.outline := NULL;
    NEW.outline_key := NULL;
    RETURN NEW;
END $$;

CREATE TRIGGER forget_outline BEFORE UPDATE OF object_key ON book_formats FOR EACH ROW
    WHEN (OLD.object_key IS DISTINCT FROM NEW.object_key) EXECUTE FUNCTION forget_outline();
