-- Annotations (highlighted passages and notes) and ratings (stars and review).

-- An annotation belongs to a user and to a place of one format of a book: a CFI for EPUB,
-- a page for PDF and CBZ.
CREATE TABLE annotations (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format     text NOT NULL,
    location   jsonb NOT NULL,                 -- the place (CFI, page…)
    excerpt    text,                           -- highlighted passage
    note       text,                           -- note of the user
    color      text NOT NULL DEFAULT 'yellow',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX idx_annotations_user_book ON annotations (user_id, book_id);

-- One rating from 1 to 5, with its review, for each user and book.
CREATE TABLE appreciations (
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    rating     smallint NOT NULL CHECK (rating BETWEEN 1 AND 5),
    review     text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, book_id)
);
CREATE INDEX idx_appreciations_book ON appreciations (book_id);
