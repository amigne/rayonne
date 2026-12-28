-- The search follows a book once for all its people, tags or languages, which are written
-- together, and not once for each: a book can have thousands of them.
DROP TRIGGER book_search ON book_authors;
DROP TRIGGER book_search ON book_tags;
DROP TRIGGER book_search ON book_languages;

CREATE FUNCTION book_search_parts_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM refresh_book_search(c.book_id) FROM (SELECT DISTINCT book_id FROM changed) c;
    RETURN NULL;
END $$;

DO $$
DECLARE
    part text;
BEGIN
    FOREACH part IN ARRAY ARRAY['book_authors', 'book_tags', 'book_languages'] LOOP
        EXECUTE format('CREATE TRIGGER book_search_added AFTER INSERT ON %I
            REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
            EXECUTE FUNCTION book_search_parts_changed()', part);
        EXECUTE format('CREATE TRIGGER book_search_updated AFTER UPDATE ON %I
            REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
            EXECUTE FUNCTION book_search_parts_changed()', part);
        EXECUTE format('CREATE TRIGGER book_search_removed AFTER DELETE ON %I
            REFERENCING OLD TABLE AS changed FOR EACH STATEMENT
            EXECUTE FUNCTION book_search_parts_changed()', part);
    END LOOP;
END $$;
