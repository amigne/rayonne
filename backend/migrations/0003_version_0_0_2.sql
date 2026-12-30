-- EPUBs that could not be read before 0.0.1 can be since. Those that failed are read once more,
-- with all that was looked for in them and not found.
UPDATE book_formats
SET text_key = NULL, text_error = NULL, contents_key = NULL, index_tries = 0,
    isbn_key = NULL, scan_key = NULL, pages_key = NULL, cover_key = NULL, cover_tries = 0
WHERE format = 'EPUB' AND text_error IS NOT NULL;
