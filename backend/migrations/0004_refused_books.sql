-- As for passages, a book that the model refused is written, so that it is counted among the
-- failures and not sent again until something changes.
ALTER TABLE book_embeddings
    ALTER COLUMN embedding DROP NOT NULL,
    ADD COLUMN error text,
    ADD CHECK ((embedding IS NULL) = (error IS NOT NULL));

-- Tells whether a change of master key that starts again goes to the same key.
ALTER TABLE master_key_check ADD COLUMN new_proof bytea;
