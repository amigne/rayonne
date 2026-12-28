-- What the first release changes in a database made by the former migrations, that these
-- did not have. `0001_init.sql` explains it.
ALTER TABLE book_formats
    ADD COLUMN index_key text,
    ADD COLUMN index_tries smallint NOT NULL DEFAULT 0,
    ADD COLUMN pages_try_key text,
    ADD COLUMN pages_tries smallint NOT NULL DEFAULT 0;

ALTER TABLE invitations
    ADD COLUMN invited_by uuid REFERENCES users(id) ON DELETE CASCADE;

CREATE TABLE password_links (
    user_id    uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    token_hash text NOT NULL UNIQUE,
    made_by    uuid REFERENCES users(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);

CREATE INDEX sessions_expires_at_idx ON sessions (expires_at);

CREATE TABLE master_key_check (
    only_row  boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    proof     bytea NOT NULL,
    changing  boolean NOT NULL DEFAULT false
);

ALTER TABLE imports
    ADD COLUMN catalogue_tries smallint NOT NULL DEFAULT 0;

-- The search and the list of changes follow a book once for all its people, tags, languages,
-- identifiers or values of columns, which are written together, and not once for each: a book
-- can have thousands of them.
CREATE FUNCTION book_search_parts_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM refresh_book_search(c.book_id) FROM (SELECT DISTINCT book_id FROM changed) c;
    RETURN NULL;
END $$;

CREATE FUNCTION book_parts_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM book_has_changed(ARRAY(SELECT DISTINCT book_id FROM changed));
    RETURN NULL;
END $$;

DO $$
DECLARE
    part text;
    kind text[];
BEGIN
    FOREACH kind SLICE 1 IN ARRAY ARRAY[
        ['book_search', 'book_search_parts_changed'], ['book_changes', 'book_parts_changed']] LOOP
        FOREACH part IN ARRAY ARRAY['book_authors', 'book_tags', 'book_languages', 'book_roles',
                                    'book_identifiers', 'custom_column_values'] LOOP
            -- Only the first ones are searched.
            CONTINUE WHEN kind[1] = 'book_search'
                AND part IN ('book_roles', 'book_identifiers', 'custom_column_values');
            EXECUTE format('DROP TRIGGER %I ON %I', kind[1], part);
            EXECUTE format('CREATE TRIGGER %I AFTER INSERT ON %I
                REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
                EXECUTE FUNCTION %I()', kind[1] || '_added', part, kind[2]);
            EXECUTE format('CREATE TRIGGER %I AFTER UPDATE ON %I
                REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
                EXECUTE FUNCTION %I()', kind[1] || '_updated', part, kind[2]);
            EXECUTE format('CREATE TRIGGER %I AFTER DELETE ON %I
                REFERENCING OLD TABLE AS changed FOR EACH STATEMENT
                EXECUTE FUNCTION %I()', kind[1] || '_removed', part, kind[2]);
        END LOOP;
    END LOOP;
END $$;

-- Deleting a book looks for its problems.
CREATE INDEX import_problems_book_id_idx ON import_problems (book_id);

-- Imports from Calibre left the ISBN of some books only among their identifiers.
UPDATE books b SET isbn = i.val FROM book_identifiers i
WHERE i.book_id = b.id AND lower(i.type) = 'isbn' AND i.val <> '' AND COALESCE(b.isbn, '') = '';

-- And that of others only where people do not see it. The index of the identifiers
-- refuses long values, which imports now cut in the same way.
UPDATE books SET isbn = left(isbn, 100) WHERE length(isbn) > 100;
INSERT INTO book_identifiers (book_id, type, val)
SELECT b.id, 'isbn', b.isbn FROM books b
WHERE COALESCE(b.isbn, '') <> '' AND NOT EXISTS (
    SELECT FROM book_identifiers i WHERE i.book_id = b.id AND lower(i.type) = 'isbn');
