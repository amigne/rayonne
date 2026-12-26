-- What is inside the documents: chapters, read from the files, and the articles of
-- newspapers and magazines, written by people.

ALTER TABLE book_formats
    -- Chapters in their order: [{"title", "level", "location"}], or nothing.
    ADD COLUMN contents jsonb,
    -- The file that they come from: they wait to be read while it is not `object_key`.
    ADD COLUMN contents_key text;

CREATE TABLE articles (
    book_id  uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    position integer NOT NULL,
    title    text NOT NULL,
    -- Not in `authors`: they did not write the whole issue.
    authors  text[] NOT NULL DEFAULT '{}',
    section  text,
    -- In the file, from 1.
    page     integer CHECK (page > 0),
    PRIMARY KEY (book_id, position)
);

-- As before, with the articles of an issue.
CREATE OR REPLACE FUNCTION refresh_book_search(book uuid) RETURNS void LANGUAGE sql AS $$
    INSERT INTO book_search (book_id, language, names, tsv)
    SELECT b.id, l.language,
           search_fold(lower(concat_ws(' ', b.title, n.authors, n.series,
                                       left(n.articles, 50000)))),
           setweight(search_vector(l.language, concat_ws(' ', b.title, n.issue)), 'A') ||
           setweight(search_vector(l.language, concat_ws(' ', n.authors, n.series,
                                                         left(n.articles, 100000))), 'B') ||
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
                JOIN authors a ON a.id = ba.author_id
                WHERE ba.book_id = b.id AND b.kind NOT IN ('newspaper', 'magazine')) AS authors,
               (SELECT s.name FROM series s WHERE s.id = b.series_id) AS series,
               (SELECT string_agg(t.name, ' ') FROM book_tags bt
                JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id) AS tags,
               (SELECT string_agg(concat_ws(' ', a.title, array_to_string(a.authors, ' ')), ' '
                                  ORDER BY a.position) FROM articles a
                WHERE a.book_id = b.id AND b.kind IN ('newspaper', 'magazine')) AS articles,
               CASE WHEN b.kind IN ('newspaper', 'magazine') THEN
                   concat_ws(' ', b.issue_number, b.issue_edition,
                             issue_date(b.pubdate, b.date_precision),
                             issue_date_words(b.pubdate, b.date_precision)) END AS issue
    ) n
    WHERE b.id = book
    ON CONFLICT (book_id) DO UPDATE
        SET language = EXCLUDED.language, names = EXCLUDED.names, tsv = EXCLUDED.tsv
$$;

-- Once for all the articles of a book, which are written together.
CREATE FUNCTION articles_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM refresh_book_search(c.book_id) FROM (SELECT DISTINCT book_id FROM changed) c;
    RETURN NULL;
END $$;
CREATE TRIGGER book_search_added AFTER INSERT ON articles
    REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION articles_changed();
CREATE TRIGGER book_search_removed AFTER DELETE ON articles
    REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION articles_changed();
