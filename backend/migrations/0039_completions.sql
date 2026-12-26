-- New books are completed by themselves, and doubtful values are marked.

ALTER TABLE libraries
    -- Whether new books are completed.
    ADD COLUMN completes boolean NOT NULL DEFAULT true;

ALTER TABLE book_origins
    -- 'file', 'source', 'ai' or 'person' in `origin`. The sources that gave the value:
    ADD COLUMN sources   text[] NOT NULL DEFAULT '{}',
    ADD COLUMN at        timestamptz NOT NULL DEFAULT now(),
    -- Someone said that it is right: it is not questioned any more.
    ADD COLUMN confirmed boolean NOT NULL DEFAULT false;

-- Books completed together, by an import or because someone asked for it.
CREATE TABLE completion_runs (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    -- 'import' or 'books'.
    kind       text NOT NULL,
    started_by uuid REFERENCES users(id) ON DELETE SET NULL,
    started_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX idx_completion_runs_library ON completion_runs (library_id, started_at);

CREATE TABLE completions (
    book_id   uuid PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
    -- Without one, the book was added alone.
    run_id    uuid REFERENCES completion_runs(id) ON DELETE SET NULL,
    -- 'waiting', 'done', 'left' (nothing to ask), 'failed', 'undoing' or 'undone'.
    state     text NOT NULL DEFAULT 'waiting',
    queued_at timestamptz NOT NULL DEFAULT now(),
    ended_at  timestamptz,
    -- Answers by source, until all have answered. As text, since it is never searched.
    answers   text NOT NULL DEFAULT '{}',
    tries     integer NOT NULL DEFAULT 0,
    resume_at timestamptz,
    changed   boolean NOT NULL DEFAULT false,
    -- What was changed, as it was.
    before    jsonb
);
CREATE INDEX idx_completions_waiting ON completions (queued_at) WHERE state IN ('waiting', 'undoing');
CREATE INDEX idx_completions_run ON completions (run_id);

-- A book with one of these is to check.
CREATE TABLE book_doubts (
    book_id uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    -- As in `book_origins`, or 'record' for the book as a whole.
    field   text NOT NULL,
    reason  text NOT NULL,
    -- [{"value", "sources"}], the most likely one first.
    choices jsonb NOT NULL DEFAULT '[]',
    PRIMARY KEY (book_id, field)
);
