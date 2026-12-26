-- What a document is. Another type only needs a wider check.
ALTER TABLE books ADD COLUMN kind text NOT NULL DEFAULT 'book'
    CONSTRAINT books_kind CHECK (kind IN ('book', 'comic', 'newspaper', 'magazine'));

-- The rule for new documents.
UPDATE books b SET kind = 'comic'
WHERE EXISTS (SELECT FROM book_formats f WHERE f.book_id = b.id)
  AND NOT EXISTS (
    SELECT FROM book_formats f WHERE f.book_id = b.id AND f.format NOT IN ('CBZ', 'CBR')
  );
