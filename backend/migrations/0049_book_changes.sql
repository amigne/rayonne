-- When the record or the files of each book last changed, for the programs that keep a copy
-- of a library. A row stays for a while once the book has left the library.
CREATE TABLE book_changes (
    book_id    uuid NOT NULL,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    -- Never twice the same for a book: it is also the version of its record.
    changed_at timestamptz NOT NULL,
    -- In the trash, deleted for good, or in another library.
    gone       boolean NOT NULL DEFAULT false,
    PRIMARY KEY (book_id, library_id)
);
CREATE INDEX idx_book_changes ON book_changes (library_id, changed_at, book_id);
CREATE INDEX idx_book_changes_gone ON book_changes (changed_at) WHERE gone;

INSERT INTO book_changes (book_id, library_id, changed_at, gone)
SELECT id, library_id, LEAST(last_modified, now()), deleted_at IS NOT NULL FROM books;

-- The time is taken once the transaction has changed something: those who read the changes
-- count on it to know which transactions they have to wait for.
CREATE FUNCTION book_has_changed(books uuid[]) RETURNS void LANGUAGE sql AS $$
    INSERT INTO book_changes (book_id, library_id, changed_at, gone)
    SELECT b.id, b.library_id, clock_timestamp(), b.deleted_at IS NOT NULL
    FROM books b WHERE b.id = ANY(books) ORDER BY b.id
    ON CONFLICT (book_id, library_id) DO UPDATE SET
        changed_at = GREATEST(clock_timestamp(), book_changes.changed_at + interval '1 microsecond'),
        gone = EXCLUDED.gone
    -- What happens to a book in the trash is not worth telling.
    WHERE NOT (book_changes.gone AND EXCLUDED.gone)
$$;

CREATE FUNCTION book_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        IF TG_OP = 'DELETE' OR OLD.library_id <> NEW.library_id THEN
            -- Nobody follows a library that is being deleted.
            INSERT INTO book_changes (book_id, library_id, changed_at, gone)
            SELECT OLD.id, l.id, clock_timestamp(), true FROM libraries l WHERE l.id = OLD.library_id
            ON CONFLICT (book_id, library_id) DO UPDATE SET
                changed_at = GREATEST(clock_timestamp(), book_changes.changed_at + interval '1 microsecond'),
                gone = true;
        END IF;
    END IF;
    IF TG_OP <> 'DELETE' THEN
        PERFORM book_has_changed(ARRAY[NEW.id]);
    END IF;
    RETURN NULL;
END $$;

CREATE TRIGGER book_changes_new AFTER INSERT OR DELETE ON books
    FOR EACH ROW EXECUTE FUNCTION book_changed();
CREATE TRIGGER book_changes AFTER UPDATE ON books FOR EACH ROW
    WHEN ((OLD.library_id, OLD.kind, OLD.title, OLD.title_sort, OLD.series_id, OLD.series_index,
           OLD.publisher_id, OLD.pubdate, OLD.comments, OLD.cover_object_key,
           OLD.issue_number, OLD.issue_edition, OLD.date_precision, OLD.deleted_at)
          IS DISTINCT FROM
          (NEW.library_id, NEW.kind, NEW.title, NEW.title_sort, NEW.series_id, NEW.series_index,
           NEW.publisher_id, NEW.pubdate, NEW.comments, NEW.cover_object_key,
           NEW.issue_number, NEW.issue_edition, NEW.date_precision, NEW.deleted_at))
    EXECUTE FUNCTION book_changed();

CREATE FUNCTION part_of_book_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM book_has_changed(ARRAY[CASE WHEN TG_OP = 'DELETE' THEN OLD.book_id ELSE NEW.book_id END]);
    RETURN NULL;
END $$;

CREATE TRIGGER book_changes AFTER INSERT OR UPDATE OR DELETE ON book_authors
    FOR EACH ROW EXECUTE FUNCTION part_of_book_changed();
CREATE TRIGGER book_changes AFTER INSERT OR UPDATE OR DELETE ON book_roles
    FOR EACH ROW EXECUTE FUNCTION part_of_book_changed();
CREATE TRIGGER book_changes AFTER INSERT OR UPDATE OR DELETE ON book_tags
    FOR EACH ROW EXECUTE FUNCTION part_of_book_changed();
CREATE TRIGGER book_changes AFTER INSERT OR UPDATE OR DELETE ON book_languages
    FOR EACH ROW EXECUTE FUNCTION part_of_book_changed();
CREATE TRIGGER book_changes AFTER INSERT OR UPDATE OR DELETE ON book_identifiers
    FOR EACH ROW EXECUTE FUNCTION part_of_book_changed();
CREATE TRIGGER book_changes AFTER INSERT OR UPDATE OR DELETE ON custom_column_values
    FOR EACH ROW EXECUTE FUNCTION part_of_book_changed();
CREATE TRIGGER book_changes_new AFTER INSERT OR DELETE ON book_formats
    FOR EACH ROW EXECUTE FUNCTION part_of_book_changed();
-- Not when its text has been read, for example.
CREATE TRIGGER book_changes AFTER UPDATE ON book_formats FOR EACH ROW
    WHEN ((OLD.format, OLD.original_name, OLD.file_size, OLD.object_key, OLD.sha256)
          IS DISTINCT FROM
          (NEW.format, NEW.original_name, NEW.file_size, NEW.object_key, NEW.sha256))
    EXECUTE FUNCTION part_of_book_changed();

CREATE FUNCTION name_of_books_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM book_has_changed(CASE TG_TABLE_NAME
        WHEN 'authors' THEN ARRAY(SELECT book_id FROM book_authors WHERE author_id = NEW.id
                                  UNION SELECT book_id FROM book_roles WHERE author_id = NEW.id)
        WHEN 'tags' THEN ARRAY(SELECT book_id FROM book_tags WHERE tag_id = NEW.id)
        WHEN 'publishers' THEN ARRAY(SELECT id FROM books WHERE publisher_id = NEW.id)
        WHEN 'series' THEN ARRAY(SELECT id FROM books WHERE series_id = NEW.id)
    END);
    RETURN NULL;
END $$;

CREATE TRIGGER book_changes AFTER UPDATE ON authors FOR EACH ROW
    WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION name_of_books_changed();
CREATE TRIGGER book_changes AFTER UPDATE ON tags FOR EACH ROW
    WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION name_of_books_changed();
CREATE TRIGGER book_changes AFTER UPDATE ON publishers FOR EACH ROW
    WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION name_of_books_changed();
CREATE TRIGGER book_changes AFTER UPDATE ON series FOR EACH ROW
    WHEN ((OLD.name, OLD.frequency, OLD.issn) IS DISTINCT FROM (NEW.name, NEW.frequency, NEW.issn))
    EXECUTE FUNCTION name_of_books_changed();

-- Books are looked for by the file and by the identifiers that a program has.
CREATE INDEX idx_book_formats_sha256 ON book_formats (sha256);
CREATE INDEX idx_book_formats_original_sha256 ON book_formats (original_sha256)
    WHERE original_sha256 IS NOT NULL;
CREATE INDEX idx_book_identifiers_val ON book_identifiers (type, lower(val));
CREATE INDEX idx_book_identifiers_isbn
    ON book_identifiers (regexp_replace(upper(val), '[^0-9X]', '', 'g')) WHERE type = 'isbn';
