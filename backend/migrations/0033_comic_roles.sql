-- What people did in a comic. Everyone is in book_authors; those without a row here
-- have no known role, like the people of the comics that exist already.
CREATE TABLE book_roles (
    book_id   uuid NOT NULL,
    author_id uuid NOT NULL,
    role      text NOT NULL CHECK (role IN
        ('writer', 'artist', 'inker', 'colorist', 'letterer', 'cover_artist', 'translator')),
    position  integer NOT NULL,
    PRIMARY KEY (book_id, role, author_id),
    FOREIGN KEY (book_id, author_id) REFERENCES book_authors (book_id, author_id)
        ON DELETE CASCADE
);
CREATE INDEX idx_book_roles_person ON book_roles (book_id, author_id);

-- Whether someone is named as an author, or only among those who took part.
ALTER TABLE book_authors ADD COLUMN main boolean NOT NULL DEFAULT true;
