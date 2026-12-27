-- The AI chooses between sources that disagree about a new book.

ALTER TABLE libraries
    -- Whether the AI takes part in the completion of new books, if there is one.
    ADD COLUMN completes_with_ai boolean NOT NULL DEFAULT true;

ALTER TABLE book_origins
    -- If the AI chose the value: those between which it did, as in `book_doubts`.
    ADD COLUMN among jsonb;

ALTER TABLE completions
    -- What the AI answered. It is asked once for each book.
    ADD COLUMN verdict       jsonb,
    ADD COLUMN model         text,
    ADD COLUMN input_tokens  bigint NOT NULL DEFAULT 0,
    ADD COLUMN output_tokens bigint NOT NULL DEFAULT 0;
