-- Lot 3 : annotations (surlignages + notes) et appréciations (note + critique).

-- Une annotation ancre un surlignage/une note à une position opaque du livre
-- (CFI EPUB, page PDF, planche CBZ), par utilisateur et par format.
CREATE TABLE annotations (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format     text NOT NULL,
    location   jsonb NOT NULL,                 -- ancre (CFI, page…)
    excerpt    text,                           -- passage surligné
    note       text,                           -- note libre de l'utilisateur
    color      text NOT NULL DEFAULT 'yellow',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX idx_annotations_user_book ON annotations (user_id, book_id);

-- Une appréciation : note 1–5 et critique, un seul exemplaire par (utilisateur, livre).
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
