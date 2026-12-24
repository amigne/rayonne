-- One rating and review per criterion instead of one per book. Existing ones
-- become the overall rating. The quality of an ebook belongs to its file, so
-- that rating names a format of the book, and goes away with it.
ALTER TABLE appreciations
    ADD COLUMN criterion text NOT NULL DEFAULT 'overall'
        CHECK (criterion IN ('overall', 'writing', 'content', 'ebook')),
    ADD COLUMN format text,
    ADD CHECK ((criterion = 'ebook') = (format IS NOT NULL)),
    ADD FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE,
    DROP CONSTRAINT appreciations_pkey,
    ADD UNIQUE NULLS NOT DISTINCT (user_id, book_id, criterion, format);
ALTER TABLE appreciations ALTER COLUMN criterion DROP DEFAULT;
