-- Files with a document type were left as damaged before 0.0.2, which can clean them. Those that
-- were left so are looked at once more.
UPDATE book_formats SET clean_key = NULL, clean_tries = 0
WHERE format = 'EPUB' AND clean_result = 'damaged';

-- Many books that go to another library, one after the other: how far it is, for the one who
-- asked. They are forgotten a day later.
CREATE TABLE book_moves (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    from_library uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    to_library uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    books uuid[] NOT NULL,
    done int NOT NULL DEFAULT 0,
    -- The first ones that could not be moved, with why, and how many they are.
    stayed jsonb NOT NULL DEFAULT '[]',
    stayed_count int NOT NULL DEFAULT 0,
    -- Why the others were not tried.
    error jsonb,
    is_over boolean NOT NULL DEFAULT false,
    started_at timestamptz NOT NULL DEFAULT now(),
    -- A server that stops leaves it unfinished.
    seen_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX book_moves_user_idx ON book_moves (user_id);
CREATE INDEX book_moves_from_idx ON book_moves (from_library);
CREATE INDEX book_moves_to_idx ON book_moves (to_library);

-- The same change made to many books, how far it is, and what to put back if the one who asked
-- changes their mind. They are forgotten a day later.
CREATE TABLE book_edits (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    fields text[] NOT NULL,
    total int NOT NULL,
    done int NOT NULL DEFAULT 0,
    -- Books that have other values than before.
    changed int NOT NULL DEFAULT 0,
    -- Why nothing was changed, and the title of the book that prevented it.
    error jsonb,
    error_book text,
    -- The values are being put back, or were.
    is_undo boolean NOT NULL DEFAULT false,
    is_over boolean NOT NULL DEFAULT false,
    -- A server that stops leaves it unfinished, and the books as they were.
    seen_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX book_edits_user_idx ON book_edits (user_id);
CREATE INDEX book_edits_library_idx ON book_edits (library_id);

CREATE TABLE book_edit_values (
    edit_id uuid NOT NULL REFERENCES book_edits (id) ON DELETE CASCADE,
    book_id uuid NOT NULL REFERENCES books (id) ON DELETE CASCADE,
    before jsonb NOT NULL,
    after jsonb NOT NULL,
    PRIMARY KEY (edit_id, book_id)
);
CREATE INDEX book_edit_values_book_idx ON book_edit_values (book_id);

-- Where the pages of a CBR are, encrypted: its list of files is spread over it, and takes one
-- request for each file when the storage is elsewhere.
ALTER TABLE book_formats
    ADD COLUMN outline bytea,
    -- The file that was looked at for this: it waits while this is not `object_key`.
    ADD COLUMN outline_key text;

CREATE INDEX idx_book_formats_outline ON book_formats (book_id)
    WHERE format = 'CBR' AND object_key IS NOT NULL AND outline_key IS DISTINCT FROM object_key;

-- What is made of a file is told of it by its key.
CREATE INDEX idx_book_formats_object ON book_formats (object_key);

-- A file that was inside another one: the book from which all of them come, and how deep it was.
ALTER TABLE book_formats
    ADD COLUMN embedded_root uuid,
    ADD COLUMN embedded_depth smallint NOT NULL DEFAULT 0;
CREATE INDEX idx_book_formats_embedded ON book_formats (embedded_root)
    WHERE embedded_root IS NOT NULL;

-- A cleaning that only says what it would do: here, and not with the files.
ALTER TABLE cleanings ADD COLUMN simulation boolean NOT NULL DEFAULT false;
ALTER TABLE cleaning_files
    ADD COLUMN tries smallint NOT NULL DEFAULT 0,
    ADD COLUMN detail jsonb,
    ADD COLUMN log jsonb,
    ADD COLUMN looked_at timestamptz,
    ADD COLUMN number bigint;

-- It says nothing of another file.
CREATE FUNCTION forget_outline() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    NEW.outline := NULL;
    NEW.outline_key := NULL;
    RETURN NEW;
END $$;

CREATE TRIGGER forget_outline BEFORE UPDATE OF object_key ON book_formats FOR EACH ROW
    WHEN (OLD.object_key IS DISTINCT FROM NEW.object_key) EXECUTE FUNCTION forget_outline();

-- The versions for reading of the files for Kindle: EPUBs that only the server uses, next to
-- the originals. They are made in the background.
CREATE TABLE reading_copies (
    book_id    uuid NOT NULL,
    format     text NOT NULL,
    -- The original that was read, and the version of what read it. Another one is made when
    -- they are no longer the current ones.
    source_key text,
    version    integer,
    object_key text UNIQUE,
    size       bigint NOT NULL DEFAULT 0,
    -- Why there is none: `protected` or `failed`.
    reason     text CHECK (reason IN ('protected', 'failed')),
    -- The original that is being read, and how many times this was started, in case it stops
    -- the program each time.
    try_key    text,
    tries      smallint NOT NULL DEFAULT 0,
    PRIMARY KEY (book_id, format),
    FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE
);

-- Those that have none are looked for all the time.
CREATE INDEX idx_book_formats_kindle ON book_formats (book_id)
    WHERE object_key IS NOT NULL AND format IN ('AZW3', 'AZW', 'MOBI', 'PRC');

CREATE TRIGGER reading_copy_deleted AFTER DELETE ON reading_copies
    FOR EACH ROW WHEN (OLD.object_key IS NOT NULL) EXECUTE FUNCTION discard_scan_copy();

CREATE TRIGGER reading_copy_replaced AFTER UPDATE OF object_key ON reading_copies
    FOR EACH ROW WHEN (OLD.object_key IS NOT NULL AND OLD.object_key IS DISTINCT FROM NEW.object_key)
    EXECUTE FUNCTION discard_scan_copy();

-- The source modules that the administrator connected: programs that find books in other
-- catalogues. Their keys are among the settings, encrypted.
CREATE TABLE source_modules (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    url         text NOT NULL,
    -- What it says of itself, once checked.
    description jsonb NOT NULL,
    checked_at  timestamptz NOT NULL DEFAULT now(),
    enabled     boolean NOT NULL DEFAULT true,
    -- Whether new books are completed with it.
    completes   boolean NOT NULL DEFAULT false,
    created_at  timestamptz NOT NULL DEFAULT now(),
    -- It stays after that, without its address, to name what it gave.
    removed_at  timestamptz
);

-- Whether the AI may write a summary and tags for the books that no source knows.
ALTER TABLE libraries ADD COLUMN completes_unknown boolean NOT NULL DEFAULT false;

-- Whether the title that the book was added with is only the name of its file. Null for those
-- added before.
ALTER TABLE books ADD COLUMN title_is_file_name boolean;

-- Libraries that someone hides, for their own account only.
ALTER TABLE library_members ADD COLUMN hidden boolean NOT NULL DEFAULT false;
-- How long they stay shown once the password was given.
ALTER TABLE users ADD COLUMN hidden_minutes smallint NOT NULL DEFAULT 5
    CHECK (hidden_minutes BETWEEN 1 AND 240);

-- Until when a session shows them. Null when it does not: also after someone hid them at once.
ALTER TABLE sessions ADD COLUMN shown_until timestamptz;

-- The hidden library that each page of a session has open: it stays shown while the page says so.
CREATE TABLE session_pages (
    token_hash text NOT NULL REFERENCES sessions(token_hash) ON DELETE CASCADE,
    page       uuid NOT NULL,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    seen_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (token_hash, page)
);
CREATE INDEX session_pages_library_id_idx ON session_pages (library_id);

-- Books and comics can have a month or a year alone too. The week is only for issues: those that
-- were some once have the month with most of its days.
UPDATE books SET date_precision = 'month', pubdate = date_trunc('month',
    (pubdate AT TIME ZONE 'UTC') + interval '3 days') AT TIME ZONE 'UTC'
WHERE date_precision = 'week' AND kind NOT IN ('newspaper', 'magazine');

-- A January 1 of a book or a comic nearly always comes from a year alone, that files, sources and
-- Calibre completed. The day stays, unless someone gave or confirmed it.
UPDATE books b SET date_precision = 'year'
WHERE b.date_precision IS NULL AND b.kind NOT IN ('newspaper', 'magazine')
    AND b.pubdate = date_trunc('year', b.pubdate AT TIME ZONE 'UTC') AT TIME ZONE 'UTC'
    AND NOT EXISTS (SELECT FROM book_origins o WHERE o.book_id = b.id AND o.field = 'pubdate'
        AND (o.origin = 'person' OR o.confirmed));

-- The same for the values between which someone or the AI chooses, and for the former ones.
UPDATE book_doubts d SET choices = regexp_replace(d.choices::text,
    '"value": "(\d{4})-01-01"', '"value": "\1"', 'g')::jsonb
FROM books b WHERE b.id = d.book_id AND b.kind NOT IN ('newspaper', 'magazine')
    AND d.field = 'pubdate' AND d.choices::text ~ '"value": "\d{4}-01-01"';
UPDATE book_origins o SET among = regexp_replace(o.among::text,
    '"value": "(\d{4})-01-01"', '"value": "\1"', 'g')::jsonb
FROM books b WHERE b.id = o.book_id AND b.kind NOT IN ('newspaper', 'magazine')
    AND o.field = 'pubdate' AND o.among::text ~ '"value": "\d{4}-01-01"';
UPDATE completions c SET before = jsonb_set(c.before, '{values,pubdate}',
    to_jsonb(left(c.before #>> '{values,pubdate}', 4)))
FROM books b WHERE b.id = c.book_id AND b.kind NOT IN ('newspaper', 'magazine')
    AND c.before #>> '{values,pubdate}' ~ '^\d{4}-01-01$'
    AND c.before #>> '{origins,pubdate,origin}' IS DISTINCT FROM 'person'
    AND c.before #>> '{origins,pubdate,confirmed}' IS DISTINCT FROM 'true';
UPDATE completions c SET verdict = regexp_replace(c.verdict::text,
    '"value": "(\d{4})-01-01"', '"value": "\1"', 'g')::jsonb
FROM books b WHERE b.id = c.book_id AND b.kind NOT IN ('newspaper', 'magazine')
    AND c.verdict::text ~ '"value": "\d{4}-01-01"';
-- What the sources already said to the books that wait for others.
UPDATE completions c SET answers = regexp_replace(c.answers,
    '"(published|pubdate)":\s*"(\d{4})-01-01"', '"\1":"\2"', 'g')
FROM books b WHERE b.id = c.book_id AND b.kind NOT IN ('newspaper', 'magazine')
    AND c.answers ~ '"(published|pubdate)":\s*"\d{4}-01-01"';
-- And to those of a batch that wait for someone.
UPDATE batch_books w SET answers = regexp_replace(w.answers,
    '"(published|pubdate)":\s*"(\d{4})-01-01"', '"\1":"\2"', 'g')
FROM books b WHERE b.id = w.book_id AND b.kind NOT IN ('newspaper', 'magazine')
    AND w.answers ~ '"(published|pubdate)":\s*"\d{4}-01-01"';
