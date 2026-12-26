-- Issues of newspapers and magazines. The name of the publication is that of the
-- series, so that names are suggested, merged and exported in the same way.

-- How often it comes out, for all its issues.
ALTER TABLE series ADD COLUMN frequency text
    CHECK (frequency IN ('daily', 'weekly', 'monthly', 'other'));

ALTER TABLE books
    -- A text: "12-13", "2024/3", "Special 5".
    ADD COLUMN issue_number text,
    -- "Lausanne", "Evening".
    ADD COLUMN issue_edition text,
    -- How much of `pubdate`, its first day, was given. The day if it is not told.
    ADD COLUMN date_precision text CHECK (date_precision IN ('week', 'month', 'year')),
    -- The title was made from the name, the number, the date and the edition.
    ADD COLUMN title_built boolean NOT NULL DEFAULT false;

-- 2 before 10.
CREATE COLLATION natural_order (provider = icu, locale = 'und-u-kn-true');

-- As it was given: "2026-03-12", "2026-W11", "2026-03" or "2026".
CREATE FUNCTION issue_date(first timestamptz, date_precision text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT to_char(first AT TIME ZONE 'UTC', CASE date_precision
        WHEN 'week' THEN 'IYYY-"W"IW'
        WHEN 'month' THEN 'YYYY-MM'
        WHEN 'year' THEN 'YYYY'
        ELSE 'YYYY-MM-DD' END)
$$;

-- The same as people write it, in French and in English, to find it.
CREATE FUNCTION issue_date_words(first timestamptz, date_precision text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT CASE date_precision
        WHEN 'week' THEN to_char(day, '"semaine" FMIW "week" FMIW IYYY')
        WHEN 'year' THEN to_char(day, 'YYYY')
        ELSE concat_ws(' ',
            CASE WHEN date_precision IS NULL THEN to_char(day, 'FMDD') END, french,
            to_char(day, 'YYYY'),
            CASE WHEN date_precision IS NULL THEN to_char(day, 'FMDD') END, english,
            to_char(day, 'YYYY'),
            CASE WHEN date_precision IS NULL THEN to_char(day, 'DD.MM.YYYY DD/MM/YYYY') END)
        END
    FROM (SELECT first AT TIME ZONE 'UTC' AS day) d
    CROSS JOIN LATERAL (SELECT
        ('{janvier,février,mars,avril,mai,juin,juillet,août,septembre,octobre,novembre,décembre}'
            ::text[])[extract(month FROM day)::int] AS french,
        ('{January,February,March,April,May,June,July,August,September,October,November,December}'
            ::text[])[extract(month FROM day)::int] AS english) m
    WHERE first IS NOT NULL
$$;

-- As before, with what tells an issue from the others.
CREATE OR REPLACE FUNCTION refresh_book_search(book uuid) RETURNS void LANGUAGE sql AS $$
    INSERT INTO book_search (book_id, language, names, tsv)
    SELECT b.id, l.language, search_fold(lower(concat_ws(' ', b.title, n.authors, n.series))),
           setweight(search_vector(l.language, concat_ws(' ', b.title, n.issue)), 'A') ||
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
                JOIN authors a ON a.id = ba.author_id
                WHERE ba.book_id = b.id AND b.kind NOT IN ('newspaper', 'magazine')) AS authors,
               (SELECT s.name FROM series s WHERE s.id = b.series_id) AS series,
               (SELECT string_agg(t.name, ' ') FROM book_tags bt
                JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id) AS tags,
               CASE WHEN b.kind IN ('newspaper', 'magazine') THEN
                   concat_ws(' ', b.issue_number, b.issue_edition,
                             issue_date(b.pubdate, b.date_precision),
                             issue_date_words(b.pubdate, b.date_precision)) END AS issue
    ) n
    WHERE b.id = book
    ON CONFLICT (book_id) DO UPDATE
        SET language = EXCLUDED.language, names = EXCLUDED.names, tsv = EXCLUDED.tsv
$$;
DROP TRIGGER book_search ON books;
CREATE TRIGGER book_search AFTER INSERT OR UPDATE OF title, comments, series_id, kind,
    issue_number, issue_edition, pubdate, date_precision ON books
    FOR EACH ROW EXECUTE FUNCTION book_search_changed();
SELECT count(refresh_book_search(id)) FROM books WHERE kind IN ('newspaper', 'magazine');
