-- What the shelves show of a book. Both values are computed in the background,
-- from the file named by the key next to them: a new or replaced file has
-- another name, and is found that way.
ALTER TABLE books
    -- '#rrggbb', or nothing if the cover cannot be read.
    ADD COLUMN cover_color text,
    ADD COLUMN cover_color_key text;
ALTER TABLE book_formats
    -- Estimated from the length of the text if the format has no pages.
    ADD COLUMN pages integer,
    ADD COLUMN pages_key text;
CREATE INDEX idx_books_color ON books (id)
    WHERE cover_object_key IS NOT NULL AND cover_color_key IS DISTINCT FROM cover_object_key;
CREATE INDEX idx_book_formats_pages ON book_formats (format)
    WHERE object_key IS NOT NULL AND pages_key IS DISTINCT FROM object_key;

-- How the user likes to see books: mode, sorting, columns and size of covers.
ALTER TABLE users ADD COLUMN display jsonb;
