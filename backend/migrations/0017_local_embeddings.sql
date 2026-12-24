-- Vectors of the passages, next to those of the books, and what they were
-- computed with: vectors of two models or sizes cannot be compared.
CREATE TABLE embedding_space (
    only_row   boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    model      text NOT NULL,
    dimensions integer NOT NULL,
    -- Why the vectors cannot be computed at the moment, if so.
    error      text
);
INSERT INTO embedding_space (model, dimensions) VALUES ('', 1024);

-- Computed again from scratch by the server.
TRUNCATE book_embeddings;
ALTER TABLE book_embeddings
    DROP COLUMN model,
    DROP COLUMN dim,
    ALTER COLUMN embedding TYPE halfvec(1024);

CREATE TABLE passage_embeddings (
    book_id   uuid NOT NULL,
    format    text NOT NULL,
    position  integer NOT NULL,
    -- NULL if the model refused the passage.
    embedding halfvec(1024),
    PRIMARY KEY (book_id, format, position),
    FOREIGN KEY (book_id, format, position) REFERENCES passages ON DELETE CASCADE
);
CREATE INDEX idx_passage_embeddings_hnsw
    ON passage_embeddings USING hnsw (embedding halfvec_cosine_ops);

ALTER TABLE book_formats
    -- The object whose passages all have a vector.
    ADD COLUMN vectors_key text,
    ADD COLUMN vectors_error text;
CREATE INDEX idx_book_formats_vectors ON book_formats (book_id)
    WHERE text_key = object_key AND text_error IS NULL AND vectors_key IS DISTINCT FROM text_key;

-- The vector of a book depends on the same fields as its search words.
CREATE FUNCTION book_embedding_outdated() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    DELETE FROM book_embeddings WHERE book_id = NEW.book_id;
    RETURN NULL;
END $$;
CREATE TRIGGER book_embedding AFTER UPDATE ON book_search
    FOR EACH ROW WHEN (OLD.tsv IS DISTINCT FROM NEW.tsv)
    EXECUTE FUNCTION book_embedding_outdated();
