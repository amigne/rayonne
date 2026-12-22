-- Position de lecture par (utilisateur, livre, format). La position est opaque
-- (CFI EPUB, numéro de page PDF, index de planche CBZ…), stockée en JSON.
CREATE TABLE reading_positions (
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format     text NOT NULL,
    position   jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, book_id, format)
);
