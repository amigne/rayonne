-- Version 0.1.0 took the January 1 of a book or a comic that came from Calibre for a whole day, after
-- its update had made years of those that were already there. Without a row in `book_origins`, no
-- person, file or source gave this date.
UPDATE books b SET date_precision = 'year'
WHERE b.date_precision IS NULL AND b.kind NOT IN ('newspaper', 'magazine')
    AND b.calibre_id IS NOT NULL
    AND b.pubdate = date_trunc('year', b.pubdate AT TIME ZONE 'UTC') AT TIME ZONE 'UTC'
    AND NOT EXISTS (SELECT FROM book_origins o WHERE o.book_id = b.id AND o.field = 'pubdate');
