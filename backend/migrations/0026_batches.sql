-- Requests for metadata about many books, answered in the background.
CREATE TABLE batches (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id    uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    started_by    uuid REFERENCES users (id) ON DELETE SET NULL,
    created_at    timestamptz NOT NULL DEFAULT now(),
    sources       text[] NOT NULL,
    language      text NOT NULL,
    -- The one that the "ai" source stands for.
    model         text,
    books         integer NOT NULL,
    -- Books for which the sources had nothing new.
    nothing       integer NOT NULL DEFAULT 0,
    stopped       boolean NOT NULL DEFAULT false,
    -- What the model has used so far, for this many answers.
    answers       integer NOT NULL DEFAULT 0,
    input_tokens  bigint NOT NULL DEFAULT 0,
    output_tokens bigint NOT NULL DEFAULT 0,
    worked_at     timestamptz,
    -- Why the work waits until `resume_at`, after this many failures in a row.
    problem       text,
    resume_at     timestamptz,
    failures      integer NOT NULL DEFAULT 0
);
CREATE INDEX idx_batches_library ON batches (library_id);

-- Books that wait for an answer, then for someone to review it. They leave this
-- table once reviewed. Nothing else is written to a book on behalf of a batch.
CREATE TABLE batch_books (
    book_id  uuid PRIMARY KEY REFERENCES books (id) ON DELETE CASCADE,
    batch_id uuid NOT NULL REFERENCES batches (id) ON DELETE CASCADE,
    position integer NOT NULL,
    state    text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'ready', 'failed')),
    -- JSON object: what each source found, null, or {"error": code}.
    answers  text NOT NULL DEFAULT '{}',
    tries    integer NOT NULL DEFAULT 0
);
CREATE INDEX idx_batch_books_batch ON batch_books (batch_id, state, position);

-- Names that look alike, but that someone said are not the same.
CREATE TABLE distinct_names (
    library_id uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    field      text NOT NULL,
    names      text[] NOT NULL,
    PRIMARY KEY (library_id, field, names)
);
