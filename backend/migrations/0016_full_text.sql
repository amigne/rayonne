-- Full-text search in book descriptions and contents.
CREATE EXTENSION IF NOT EXISTS pg_trgm;

-- One search configuration per language PostgreSQL can stem. No word is ignored:
-- the usual lists would drop "été" in French, and "to be or not to be" whole.
-- `rayonne_simple` is for all other languages: words are compared as they are.
DO $$
DECLARE
    name text;
BEGIN
    FOR name IN
        SELECT cfgname FROM pg_ts_config WHERE cfgnamespace = 'pg_catalog'::regnamespace
    LOOP
        EXECUTE format('CREATE TEXT SEARCH CONFIGURATION rayonne_%s (COPY = pg_catalog.%I)',
                       name, name);
        IF name <> 'simple' THEN
            EXECUTE format('CREATE TEXT SEARCH DICTIONARY rayonne_%s
                            (TEMPLATE = snowball, Language = %I)', name, name);
            EXECUTE format('ALTER TEXT SEARCH CONFIGURATION rayonne_%s ALTER MAPPING FOR
                            asciiword, asciihword, hword_asciipart, word, hword, hword_part
                            WITH rayonne_%s', name, name);
        END IF;
    END LOOP;
END $$;

-- Removes accents and ligatures. This comes after stemming, which needs the
-- accents: "arrêtèrent" gives "arrêt", then "arret".
CREATE FUNCTION search_fold(content text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT replace(replace(replace(normalize(
        regexp_replace(normalize(content, NFD), '[\u0300-\u036f]', '', 'g'),
        NFC), 'œ', 'oe'), 'æ', 'ae'), 'ß', 'ss')
$$;

CREATE FUNCTION search_vector(language text, content text) RETURNS tsvector
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT search_fold(to_tsvector(('rayonne_' || language)::regconfig, content)::text)::tsvector
$$;

-- All the words of a query.
CREATE FUNCTION search_query(language text, query text) RETURNS tsquery
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT search_fold(
        websearch_to_tsquery(('rayonne_' || language)::regconfig, query)::text)::tsquery
$$;

-- The words of a query without the small ones ("the", "of"), so that a passage
-- can be found when these differ. All of them if there are no others.
CREATE FUNCTION search_query_main(language text, query text) RETURNS tsquery
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT CASE numnode(main) WHEN 0 THEN search_query(language, query) ELSE main END
    FROM (SELECT search_fold(websearch_to_tsquery(
        ('pg_catalog.' || language)::regconfig, query)::text)::tsquery AS main) q
$$;

-- Search configuration for a language code: ISO 639-1, 639-2 or 639-3, with or
-- without a region.
CREATE FUNCTION search_language(code text) RETURNS text LANGUAGE sql STABLE AS $$
    SELECT COALESCE(
        (SELECT l.name FROM (VALUES
            ('arabic', '{ar,ara}'), ('armenian', '{hy,hye,arm}'), ('basque', '{eu,eus,baq}'),
            ('catalan', '{ca,cat}'), ('danish', '{da,dan}'), ('dutch', '{nl,nld,dut}'),
            ('english', '{en,eng}'), ('esperanto', '{eo,epo}'), ('estonian', '{et,est}'),
            ('finnish', '{fi,fin}'), ('french', '{fr,fra,fre}'), ('german', '{de,deu,ger}'),
            ('greek', '{el,ell,gre}'), ('hindi', '{hi,hin}'), ('hungarian', '{hu,hun}'),
            ('indonesian', '{id,ind}'), ('irish', '{ga,gle}'), ('italian', '{it,ita}'),
            ('lithuanian', '{lt,lit}'), ('nepali', '{ne,nep}'),
            ('norwegian', '{no,nor,nb,nob,nn,nno}'), ('polish', '{pl,pol}'),
            ('portuguese', '{pt,por}'), ('romanian', '{ro,ron,rum}'), ('russian', '{ru,rus}'),
            ('serbian', '{sr,srp}'), ('spanish', '{es,spa}'), ('swedish', '{sv,swe}'),
            ('tamil', '{ta,tam}'), ('turkish', '{tr,tur}'), ('yiddish', '{yi,yid}')
         ) AS l (name, codes)
         JOIN pg_ts_config c ON c.cfgname = 'rayonne_' || l.name
         WHERE lower(split_part(replace(code, '_', '-'), '-', 1)) = ANY (l.codes::text[])
         LIMIT 1),
        'simple')
$$;

-- What the search looks at in the description of a book.
CREATE TABLE book_search (
    book_id  uuid PRIMARY KEY REFERENCES books (id) ON DELETE CASCADE,
    language text NOT NULL,
    -- Title, authors and series, in lower case without accents, for parts of
    -- words and typing errors.
    names    text NOT NULL,
    tsv      tsvector NOT NULL
);

CREATE FUNCTION refresh_book_search(book uuid) RETURNS void LANGUAGE sql AS $$
    INSERT INTO book_search (book_id, language, names, tsv)
    SELECT b.id, l.language, search_fold(lower(concat_ws(' ', b.title, n.authors, n.series))),
           setweight(search_vector(l.language, b.title), 'A') ||
           setweight(search_vector(l.language, concat_ws(' ', n.authors, n.series)), 'B') ||
           setweight(search_vector(l.language, COALESCE(n.tags, '')), 'C') ||
           -- Descriptions contain HTML, which the parser skips.
           setweight(search_vector(l.language, left(COALESCE(b.comments, ''), 100000)), 'D')
    FROM books b
    CROSS JOIN LATERAL (
        SELECT search_language((
            SELECT lg.code FROM book_languages bl JOIN languages lg ON lg.id = bl.language_id
            WHERE bl.book_id = b.id ORDER BY bl.position LIMIT 1)) AS language
    ) l
    CROSS JOIN LATERAL (
        SELECT (SELECT string_agg(a.name, ' ' ORDER BY ba.position) FROM book_authors ba
                JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id) AS authors,
               (SELECT s.name FROM series s WHERE s.id = b.series_id) AS series,
               (SELECT string_agg(t.name, ' ') FROM book_tags bt
                JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id) AS tags
    ) n
    WHERE b.id = book
    ON CONFLICT (book_id) DO UPDATE
        SET language = EXCLUDED.language, names = EXCLUDED.names, tsv = EXCLUDED.tsv
$$;

-- Triggers, so that no way of changing a book can forget the search.
CREATE FUNCTION book_search_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME = 'books' THEN
        PERFORM refresh_book_search(NEW.id);
    ELSIF TG_OP = 'DELETE' THEN
        PERFORM refresh_book_search(OLD.book_id);
    ELSE
        PERFORM refresh_book_search(NEW.book_id);
    END IF;
    RETURN NULL;
END $$;
CREATE TRIGGER book_search AFTER INSERT OR UPDATE OF title, comments, series_id ON books
    FOR EACH ROW EXECUTE FUNCTION book_search_changed();
CREATE TRIGGER book_search AFTER INSERT OR UPDATE OR DELETE ON book_authors
    FOR EACH ROW EXECUTE FUNCTION book_search_changed();
CREATE TRIGGER book_search AFTER INSERT OR UPDATE OR DELETE ON book_tags
    FOR EACH ROW EXECUTE FUNCTION book_search_changed();
CREATE TRIGGER book_search AFTER INSERT OR UPDATE OR DELETE ON book_languages
    FOR EACH ROW EXECUTE FUNCTION book_search_changed();

SELECT count(refresh_book_search(id)) FROM books;

CREATE INDEX idx_book_search_language ON book_search (language);
CREATE INDEX idx_book_search_tsv ON book_search USING gin (tsv);
CREATE INDEX idx_book_search_names ON book_search USING gin (names gin_trgm_ops);

-- Text of the books, in clear: PostgreSQL could not search it otherwise.
CREATE TABLE passages (
    book_id  uuid NOT NULL,
    format   text NOT NULL,
    position integer NOT NULL,
    -- {"page"} in a PDF (from 1), {"spine", "href", "offset"} in an EPUB.
    location jsonb NOT NULL,
    content  text NOT NULL,
    tsv      tsvector NOT NULL,
    PRIMARY KEY (book_id, format, position),
    FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE
);
CREATE INDEX idx_passages_tsv ON passages USING gin (tsv);

ALTER TABLE book_formats
    -- The object whose text is in `passages`. The text of a file is extracted
    -- again as long as this is not its current object.
    ADD COLUMN text_key text,
    ADD COLUMN text_language text,
    ADD COLUMN text_error text;
CREATE INDEX idx_book_formats_language ON book_formats (text_language);
CREATE INDEX idx_book_formats_text ON book_formats (format)
    WHERE object_key IS NOT NULL AND text_key IS DISTINCT FROM object_key;

-- Languages in use, read from the ends of the two indexes: this stays fast with
-- many books, unlike DISTINCT.
CREATE FUNCTION search_languages() RETURNS SETOF text LANGUAGE sql STABLE AS $$
    WITH RECURSIVE described (language) AS (
        SELECT min(language) FROM book_search
        UNION ALL
        SELECT (SELECT min(s.language) FROM book_search s WHERE s.language > d.language)
        FROM described d WHERE d.language IS NOT NULL
    ), extracted (language) AS (
        SELECT min(text_language) FROM book_formats
        UNION ALL
        SELECT (SELECT min(f.text_language) FROM book_formats f WHERE f.text_language > e.language)
        FROM extracted e WHERE e.language IS NOT NULL
    )
    SELECT language FROM described WHERE language IS NOT NULL
    UNION
    SELECT language FROM extracted WHERE language IS NOT NULL
$$;
