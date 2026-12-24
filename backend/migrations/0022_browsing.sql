-- Where each user is with a book. No row means unread.
CREATE TABLE reading_status (
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books (id) ON DELETE CASCADE,
    status     text NOT NULL CHECK (status IN ('reading', 'read')),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, book_id)
);
CREATE INDEX idx_reading_status_book ON reading_status (book_id);

INSERT INTO reading_status (user_id, book_id, status, updated_at)
SELECT user_id, book_id, 'reading', max(updated_at) FROM reading_positions
GROUP BY user_id, book_id;

-- Uploaded books had no sort keys, unlike those that come from Calibre. Same
-- rules as `title_sort` and `author_sort` in routes/edit.rs.
UPDATE books SET title_sort =
    regexp_replace(title, '^(the|a|an|le|la|les|un|une|des) +(\S.*)$', '\2, \1', 'i')
WHERE title_sort IS NULL;
UPDATE books b SET author_sort = (
    SELECT string_agg(
        CASE WHEN strpos(a.name, ',') = 0 THEN regexp_replace(a.name, '^(.*) (.*)$', '\2, \1')
             ELSE a.name END, ' & ' ORDER BY ba.position)
    FROM book_authors ba JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id)
WHERE author_sort IS NULL;

-- Lists in the usual orders. The expressions are those of filters.rs; an index
-- entry cannot be longer than about 2,700 bytes.
CREATE INDEX idx_books_by_title ON books
    (library_id, left(COALESCE(NULLIF(title_sort, ''), title), 200), id)
    WHERE deleted_at IS NULL;
CREATE INDEX idx_books_by_author ON books
    (library_id, left(NULLIF(author_sort, ''), 200),
     left(COALESCE(NULLIF(title_sort, ''), title), 200), id)
    WHERE deleted_at IS NULL;
CREATE INDEX idx_books_by_date ON books (library_id, added_at, id) WHERE deleted_at IS NULL;

-- Books of an author, a tag, a language or a publisher.
CREATE INDEX idx_book_authors_author ON book_authors (author_id);
CREATE INDEX idx_book_tags_tag ON book_tags (tag_id);
CREATE INDEX idx_book_languages_language ON book_languages (language_id);
CREATE INDEX idx_books_publisher ON books (publisher_id);
