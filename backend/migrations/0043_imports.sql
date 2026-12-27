-- Imports from Calibre, which go on without the page that started them.
CREATE TABLE imports (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    -- Null once they are deleted: the import then ends, and gives its access back.
    library_id uuid REFERENCES libraries ON DELETE SET NULL,
    user_id uuid REFERENCES users ON DELETE SET NULL,
    source text NOT NULL CHECK (source IN ('nextcloud', 'webdav', 'server')),
    -- Of the WebDAV server. Null for a folder of the server.
    address text,
    folder text NOT NULL,
    -- User name and password, encrypted for this import only.
    access bytea,
    state text NOT NULL DEFAULT 'running'
        CHECK (state IN ('running', 'needs_access', 'done', 'cancelled', 'failed')),
    stop boolean NOT NULL DEFAULT false,
    -- Only the files that an earlier import could not have.
    only_problems boolean NOT NULL DEFAULT false,
    -- Why it waits, or why it ended.
    problem text,
    resume_at timestamptz NOT NULL DEFAULT now(),
    failures integer NOT NULL DEFAULT 0,
    refusals integer NOT NULL DEFAULT 0,
    -- The `metadata.db` of the library, in storage.
    catalogue_key text,
    -- Identifier in Calibre of the last book that was dealt with.
    done_id bigint NOT NULL DEFAULT -1,
    -- What is stored of the next one.
    current jsonb,
    title text,
    -- Null until the catalogue is read.
    books_total integer,
    books_done integer NOT NULL DEFAULT 0,
    bytes_total bigint NOT NULL DEFAULT 0,
    bytes_done bigint NOT NULL DEFAULT 0,
    bytes_current bigint NOT NULL DEFAULT 0,
    -- Without the time spent waiting.
    seconds double precision NOT NULL DEFAULT 0,
    outcome jsonb NOT NULL DEFAULT '{}',
    run_id uuid REFERENCES completion_runs ON DELETE SET NULL,
    started_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    finished_at timestamptz,
    -- When to ask Nextcloud again to delete the app password.
    revoke_at timestamptz,
    revocations integer NOT NULL DEFAULT 0,
    -- It could not be deleted.
    access_left boolean NOT NULL DEFAULT false
);
CREATE UNIQUE INDEX imports_library ON imports (library_id) WHERE state IN ('running', 'needs_access');
CREATE UNIQUE INDEX imports_user ON imports (user_id) WHERE state IN ('running', 'needs_access');

-- Files that an import could not have, and books that it could not save.
CREATE TABLE import_problems (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    import_id uuid NOT NULL REFERENCES imports ON DELETE CASCADE,
    book_id uuid REFERENCES books ON DELETE CASCADE,
    title text NOT NULL,
    -- Folder of the book in the library, and name of its file there.
    path text NOT NULL,
    name text NOT NULL,
    -- Null for a cover.
    format text,
    size bigint NOT NULL DEFAULT 0,
    reason text NOT NULL,
    -- It was tried again at the end.
    final boolean NOT NULL DEFAULT false
);
CREATE INDEX import_problems_import ON import_problems (import_id);
