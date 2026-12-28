-- Tables of a custom column. From Calibre (src/calibre/db/backend.py),
-- Copyright (C) 2008 Kovid Goyal <kovid@kovidgoyal.net>, license: GPL v3.
-- {n}, {type}, {collate} and {extra} are replaced.

-- normalized
CREATE TABLE custom_column_{n}(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    value {type} NOT NULL {collate},
    link TEXT NOT NULL DEFAULT '',
    UNIQUE(value));
CREATE INDEX custom_column_{n}_idx ON custom_column_{n} (value {collate});
CREATE TABLE books_custom_column_{n}_link(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    book INTEGER NOT NULL,
    value INTEGER NOT NULL,
    {extra}
    UNIQUE(book, value));
CREATE INDEX books_custom_column_{n}_link_aidx ON books_custom_column_{n}_link (value);
CREATE INDEX books_custom_column_{n}_link_bidx ON books_custom_column_{n}_link (book);
CREATE TRIGGER fkc_update_books_custom_column_{n}_link_a
    BEFORE UPDATE OF book ON books_custom_column_{n}_link
    BEGIN
        SELECT CASE
            WHEN (SELECT id from books WHERE id=NEW.book) IS NULL
            THEN RAISE(ABORT, 'Foreign key violation: book not in books')
        END;
    END;
CREATE TRIGGER fkc_update_books_custom_column_{n}_link_b
    BEFORE UPDATE OF author ON books_custom_column_{n}_link
    BEGIN
        SELECT CASE
            WHEN (SELECT id from custom_column_{n} WHERE id=NEW.value) IS NULL
            THEN RAISE(ABORT, 'Foreign key violation: value not in custom_column_{n}')
        END;
    END;
CREATE TRIGGER fkc_insert_books_custom_column_{n}_link
    BEFORE INSERT ON books_custom_column_{n}_link
    BEGIN
        SELECT CASE
            WHEN (SELECT id from books WHERE id=NEW.book) IS NULL
            THEN RAISE(ABORT, 'Foreign key violation: book not in books')
            WHEN (SELECT id from custom_column_{n} WHERE id=NEW.value) IS NULL
            THEN RAISE(ABORT, 'Foreign key violation: value not in custom_column_{n}')
        END;
    END;
CREATE TRIGGER fkc_delete_books_custom_column_{n}_link
    AFTER DELETE ON custom_column_{n}
    BEGIN
        DELETE FROM books_custom_column_{n}_link WHERE value=OLD.id;
    END;
CREATE VIEW tag_browser_custom_column_{n} AS SELECT
    id,
    value,
    (SELECT COUNT(id) FROM books_custom_column_{n}_link WHERE value=custom_column_{n}.id) count,
    (SELECT AVG(r.rating)
     FROM books_custom_column_{n}_link,
          books_ratings_link as bl,
          ratings as r
     WHERE books_custom_column_{n}_link.value=custom_column_{n}.id and bl.book=books_custom_column_{n}_link.book and
           r.id = bl.rating and r.rating <> 0) avg_rating,
    value AS sort
FROM custom_column_{n};
CREATE VIEW tag_browser_filtered_custom_column_{n} AS SELECT
    id,
    value,
    (SELECT COUNT(books_custom_column_{n}_link.id) FROM books_custom_column_{n}_link WHERE value=custom_column_{n}.id AND
    books_list_filter(book)) count,
    (SELECT AVG(r.rating)
     FROM books_custom_column_{n}_link,
          books_ratings_link as bl,
          ratings as r
     WHERE books_custom_column_{n}_link.value=custom_column_{n}.id AND bl.book=books_custom_column_{n}_link.book AND
           r.id = bl.rating AND r.rating <> 0 AND
           books_list_filter(bl.book)) avg_rating,
    value AS sort
FROM custom_column_{n};

-- not normalized
CREATE TABLE custom_column_{n}(
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    book INTEGER,
    value {type} NOT NULL {collate},
    UNIQUE(book));
CREATE INDEX custom_column_{n}_idx ON custom_column_{n} (book);
CREATE TRIGGER fkc_insert_custom_column_{n}
    BEFORE INSERT ON custom_column_{n}
    BEGIN
        SELECT CASE
            WHEN (SELECT id from books WHERE id=NEW.book) IS NULL
            THEN RAISE(ABORT, 'Foreign key violation: book not in books')
        END;
    END;
CREATE TRIGGER fkc_update_custom_column_{n}
    BEFORE UPDATE OF book ON custom_column_{n}
    BEGIN
        SELECT CASE
            WHEN (SELECT id from books WHERE id=NEW.book) IS NULL
            THEN RAISE(ABORT, 'Foreign key violation: book not in books')
        END;
    END;
