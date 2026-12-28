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

-- Some letters take more room once they are normalized: before, so that the words that become
-- too long are left out as the others, and not refused with the whole text.
CREATE OR REPLACE FUNCTION search_vector(language text, content text) RETURNS tsvector
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT search_fold(to_tsvector(('rayonne_' || language)::regconfig,
                                   normalize(content, NFC))::text)::tsvector
$$;
