-- Search by meaning. Vectors are stored as halfvec (half precision, 2 bytes for each
-- dimension), with an HNSW index on the cosine distance.
CREATE EXTENSION IF NOT EXISTS vector;

CREATE TABLE book_embeddings (
    book_id    uuid PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
    model      text NOT NULL,
    dim        integer NOT NULL,
    embedding  halfvec(512) NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_book_embeddings_hnsw
    ON book_embeddings USING hnsw (embedding halfvec_cosine_ops);
