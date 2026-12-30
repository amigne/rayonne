-- Files with a document type were left as damaged before 0.0.2, which can clean them. Those that
-- were left so are looked at once more.
UPDATE book_formats SET clean_key = NULL, clean_tries = 0
WHERE format = 'EPUB' AND clean_result = 'damaged';
