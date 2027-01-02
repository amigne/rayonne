-- Files whose chapters, or whose pages that are only images, were not looked for yet: there are
-- few of them, and the server asks for the next one all the time.
CREATE INDEX idx_book_formats_contents ON book_formats (index_tries)
    WHERE object_key IS NOT NULL AND contents_key IS DISTINCT FROM object_key;

CREATE INDEX idx_book_formats_scan ON book_formats (index_tries)
    WHERE text_key = object_key AND scan_key IS DISTINCT FROM object_key;
