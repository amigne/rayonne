-- New newspapers and magazines are recognised and completed by themselves.

ALTER TABLE series
    -- That of a publication, as "1234-567X".
    ADD COLUMN issn        text,
    -- Those of its other forms, such as the one that is read online.
    ADD COLUMN other_issns text[] NOT NULL DEFAULT '{}';

-- What was doubtful when these issues were still books.
DELETE FROM book_doubts d USING books b
WHERE b.id = d.book_id AND b.kind IN ('newspaper', 'magazine');
