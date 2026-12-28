-- The database of the first release. Tables come in the order in which they need each other.

-- Accounts, libraries, and the rights of each user on each library.

CREATE EXTENSION IF NOT EXISTS citext;

CREATE TABLE users (
    id                  uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    email               citext NOT NULL UNIQUE,
    password_hash       text NOT NULL,
    totp_secret         text,
    is_global_admin     boolean NOT NULL DEFAULT false,
    created_at          timestamptz NOT NULL DEFAULT now(),
    -- Turning TOTP on takes two steps: the pending secret only becomes `totp_secret`, the
    -- second factor in use, once a first code has been checked.
    totp_pending_secret text,
    -- Name that is shown, given when the account is created.
    name                text,
    -- A code of the authenticator app is only accepted once: this is the period of
    -- 30 seconds of the last one.
    totp_last_step      bigint,
    -- How the user likes to see books: mode, sorting, columns and size of covers.
    display             jsonb,
    -- Someone whose account is deactivated cannot use it, but loses nothing.
    deactivated_at      timestamptz
);

CREATE TABLE libraries (
    id                uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name              text NOT NULL,
    created_at        timestamptz NOT NULL DEFAULT now(),
    -- Whether new books are completed.
    completes         boolean NOT NULL DEFAULT true,
    -- Whether the AI takes part in the completion of new books, if there is one.
    completes_with_ai boolean NOT NULL DEFAULT true,
    -- Whether the server recognises the text of pages that are only images.
    reads_scans       boolean NOT NULL DEFAULT true
);

CREATE TYPE library_role AS ENUM ('read', 'read_write', 'admin');

-- Membership of a library, with a role. Downloading is a right of its own.
CREATE TABLE library_members (
    user_id      uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    library_id   uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    role         library_role NOT NULL DEFAULT 'read',
    can_download boolean NOT NULL DEFAULT false,
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, library_id)
);

-- Web sessions. Only the hash of the token is stored. They expire.
CREATE TABLE sessions (
    token_hash text PRIMARY KEY,
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL
);

CREATE INDEX sessions_user_id_idx ON sessions (user_id);
CREATE INDEX sessions_expires_at_idx ON sessions (expires_at);

-- Links that let someone choose a new password, at most one for each account.
CREATE TABLE password_links (
    user_id    uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    token_hash text NOT NULL UNIQUE,  -- hash of the token, which is not stored itself
    -- The administrator who made it, or null for the command of the server.
    made_by    uuid REFERENCES users(id) ON DELETE CASCADE,
    expires_at timestamptz NOT NULL
);

-- Books. Close to the schema of Calibre, so that an import followed by an export loses
-- nothing. Authors, series, publishers, languages and tags belong to one library, as a
-- library of Rayonne corresponds to one of Calibre.

CREATE TABLE authors (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    name       text NOT NULL,
    sort       text,
    link       text NOT NULL DEFAULT '',
    UNIQUE (library_id, name)
);

CREATE TABLE series (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id  uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    name        text NOT NULL,
    sort        text,
    link        text NOT NULL DEFAULT '',
    -- How often it comes out, for all its issues.
    frequency   text
    CHECK (frequency IN ('daily', 'weekly', 'monthly', 'other')),
    -- That of a publication, as "1234-567X".
    issn        text,
    -- Those of its other forms, such as the one that is read online.
    other_issns text[] NOT NULL DEFAULT '{}',
    UNIQUE (library_id, name)
);

CREATE TABLE publishers (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    name       text NOT NULL,
    sort       text,
    link       text NOT NULL DEFAULT '',
    UNIQUE (library_id, name)
);

CREATE TABLE languages (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    code       text NOT NULL,  -- ISO 639-2 (lang_code in Calibre)
    UNIQUE (library_id, code)
);

CREATE TABLE tags (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    name       text NOT NULL,
    link       text NOT NULL DEFAULT '',
    UNIQUE (library_id, name)
);

CREATE TABLE books (
    id                 uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id         uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    calibre_id         bigint,  -- its id in Calibre
    calibre_uuid       text,  -- its uuid in Calibre, to find duplicates
    title              text NOT NULL,
    title_sort         text,
    author_sort        text,
    series_id          uuid REFERENCES series(id) ON DELETE SET NULL,
    series_index       double precision NOT NULL DEFAULT 1.0,
    publisher_id       uuid REFERENCES publishers(id) ON DELETE SET NULL,
    pubdate            timestamptz,
    added_at           timestamptz NOT NULL DEFAULT now(),  -- timestamp in Calibre
    last_modified      timestamptz NOT NULL DEFAULT now(),
    isbn               text,
    comments           text,
    has_cover          boolean NOT NULL DEFAULT false,
    cover_object_key   text,  -- neutral name in the encrypted storage
    -- A trashed book keeps its data and files, but is hidden everywhere except in
    -- the trash of its library, until it is restored or purged.
    deleted_at         timestamptz,
    -- Calibre's own rating of a book, in half stars. Users have theirs in
    -- `appreciations`.
    calibre_rating     smallint,
    -- What the shelves show of a book. Both values are computed in the background,
    -- from the file named by the key next to them: a new or replaced file has
    -- another name, and is found that way.
    -- '#rrggbb', or nothing if the cover cannot be read.
    cover_color        text,
    cover_color_key    text,
    -- What a document is. Another type only needs a wider check.
    kind               text NOT NULL DEFAULT 'book'
    CONSTRAINT books_kind CHECK (kind IN ('book', 'comic', 'newspaper', 'magazine')),
    -- A text: "12-13", "2024/3", "Special 5".
    issue_number       text,
    -- "Lausanne", "Evening".
    issue_edition      text,
    -- How much of `pubdate`, its first day, was given. The day if it is not told.
    date_precision     text CHECK (date_precision IN ('week', 'month', 'year')),
    -- The title was made from the name, the number, the date and the edition.
    title_built        boolean NOT NULL DEFAULT false,
    previous_cover_key text,
    UNIQUE (library_id, calibre_uuid)
);

CREATE INDEX idx_books_library ON books (library_id);

CREATE INDEX idx_books_series ON books (series_id);

CREATE TABLE book_authors (
    book_id   uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    author_id uuid NOT NULL REFERENCES authors(id) ON DELETE CASCADE,
    position  integer NOT NULL DEFAULT 0,
    -- Whether someone is named as an author, or only among those who took part.
    main      boolean NOT NULL DEFAULT true,
    PRIMARY KEY (book_id, author_id)
);

CREATE TABLE book_tags (
    book_id uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    tag_id  uuid NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (book_id, tag_id)
);

CREATE TABLE book_languages (
    book_id     uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    language_id uuid NOT NULL REFERENCES languages(id) ON DELETE CASCADE,
    position    integer NOT NULL DEFAULT 0,
    PRIMARY KEY (book_id, language_id)
);

-- What others call the book: isbn, amazon, google, doi…
CREATE TABLE book_identifiers (
    book_id uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    type    text NOT NULL,
    val     text NOT NULL,
    PRIMARY KEY (book_id, type)
);

-- Files: a book can have several formats.
-- object_key is the neutral name in the encrypted storage (NULL until it is uploaded).
CREATE TABLE book_formats (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    book_id         uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format          text NOT NULL,  -- EPUB, PDF, CBZ, CBR…
    original_name   text NOT NULL,  -- name without extension (data.name in Calibre)
    file_size       bigint NOT NULL DEFAULT 0,
    object_key      text,
    sha256          text,  -- hash of the content before encryption, to find duplicates
    -- The object whose text is in `passages`. The text of a file is extracted
    -- again as long as this is not its current object.
    text_key        text,
    text_language   text,
    text_error      text,
    -- The object whose passages all have a vector.
    vectors_key     text,
    vectors_error   text,
    -- Estimated from the length of the text if the format has no pages.
    pages           integer,
    pages_key       text,
    -- The file whose pages are being counted, and how many times this was started, in case it
    -- stops the program each time.
    pages_try_key   text,
    pages_tries     smallint NOT NULL DEFAULT 0,
    -- Chapters in their order: [{"title", "level", "location"}], or nothing.
    contents        jsonb,
    -- The file that they come from: they wait to be read while it is not `object_key`.
    contents_key    text,
    -- The file that was looked at: it waits for that while this is not `object_key`.
    clean_key       text,
    -- How many times it was started, in case it stops the program each time.
    clean_tries     smallint NOT NULL DEFAULT 0,
    -- 'cleaned', 'unchanged', or why the file was left as it was.
    clean_result    text,
    clean_detail    jsonb,
    -- What was decided for each part: {"decisions": [...], "left_out"}.
    clean_log       jsonb,
    -- Of the file that was added, if it was replaced since: to find it if it is added again.
    original_sha256 text,
    original_size   bigint,
    cleaned_at      timestamptz,
    -- Order in which files were looked at, to follow the log.
    clean_number    bigint,
    -- The file that was read for this: it waits while this is not `object_key`.
    isbn_key        text,
    -- {"sure", "candidates": [{"isbn", "edition"}]}
    isbns           jsonb,
    -- The object whose pages were looked at, as `text_key`.
    scan_key        text,
    -- Read without being asked for. False for files older than this reading.
    scan_new        boolean NOT NULL DEFAULT true,
    -- The file that is being read for its text, chapters, ISBN and scanned pages, and how many
    -- times one of these was started, in case it stops the program each time.
    index_key       text,
    index_tries     smallint NOT NULL DEFAULT 0,
    UNIQUE (book_id, format)
);

-- Custom columns of Calibre, kept for the exports.
CREATE TABLE custom_columns (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id  uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    label       text NOT NULL,  -- technical name (#label)
    name        text NOT NULL,  -- name that is shown
    datatype    text NOT NULL,  -- text, comments, int, float, bool, datetime, rating, enumeration, series…
    is_multiple boolean NOT NULL DEFAULT false,
    display     jsonb NOT NULL DEFAULT '{}'::jsonb,
    -- Whether the column is normalized in Calibre, which decides the tables that
    -- an export creates.
    normalized  boolean NOT NULL DEFAULT true,
    editable    boolean NOT NULL DEFAULT true,
    UNIQUE (library_id, label)
);

CREATE TABLE custom_column_values (
    id        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    column_id uuid NOT NULL REFERENCES custom_columns(id) ON DELETE CASCADE,
    book_id   uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    value     text NOT NULL,  -- as it is; several rows if is_multiple
    -- Order of the values of a book, and number in the series for series columns.
    position  integer NOT NULL DEFAULT 0,
    extra     double precision
);

CREATE INDEX idx_ccv_column ON custom_column_values (column_id);

CREATE INDEX idx_ccv_book ON custom_column_values (book_id);

-- Personal API tokens, which can be revoked. As for sessions, only their SHA-256 hash
-- is stored.
CREATE TABLE api_tokens (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id       uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name          text NOT NULL,
    token_hash    text UNIQUE,
    created_at    timestamptz NOT NULL DEFAULT now(),
    last_used_at  timestamptz,
    revoked       boolean NOT NULL DEFAULT false,
    -- What a token can do, where, and until when. It has all the rights of its owner
    -- if `rights` is null.
    rights        text[],
    all_libraries boolean NOT NULL DEFAULT true,
    expires_at    timestamptz,
    -- The address of the document that describes the assistant.
    client_id     text,
    CONSTRAINT api_tokens_secret CHECK ((token_hash IS NULL) = (client_id IS NOT NULL))
);

CREATE INDEX idx_api_tokens_user ON api_tokens (user_id);

-- Where each user stopped reading each format of a book. The place is JSON that only the
-- interface understands: a CFI for EPUB, a page number for PDF and CBZ…
CREATE TABLE reading_positions (
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format     text NOT NULL,
    position   jsonb NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, book_id, format)
);

-- Annotations (highlighted passages and notes) and ratings (stars and review).

-- An annotation belongs to a user and to a place of one format of a book: a CFI for EPUB,
-- a page for PDF and CBZ.
CREATE TABLE annotations (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format     text NOT NULL,
    location   jsonb NOT NULL,  -- the place (CFI, page…)
    excerpt    text,  -- highlighted passage
    note       text,  -- note of the user
    color      text NOT NULL DEFAULT 'yellow',
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    -- Annotations, ratings and reviews are private until their author shares them
    -- with the library.
    shared     boolean NOT NULL DEFAULT false
);

CREATE INDEX idx_annotations_user_book ON annotations (user_id, book_id);

-- One rating from 1 to 5, with its review, for each user, book and criterion.
CREATE TABLE appreciations (
    user_id    uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    rating     smallint NOT NULL CHECK (rating BETWEEN 1 AND 5),
    review     text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    -- The quality of an ebook belongs to its file, so
    -- that rating names a format of the book, and goes away with it.
    criterion  text NOT NULL
        CHECK (criterion IN ('overall', 'writing', 'content', 'ebook')),
    format     text,
    shared     boolean NOT NULL DEFAULT false,
    CHECK ((criterion = 'ebook') = (format IS NOT NULL)),
    FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE,
    UNIQUE NULLS NOT DISTINCT (user_id, book_id, criterion, format)
);

CREATE INDEX idx_appreciations_book ON appreciations (book_id);

-- Search by meaning. Vectors are stored as halfvec (half precision, 2 bytes for each
-- dimension), with an HNSW index on the cosine distance.
CREATE EXTENSION IF NOT EXISTS vector;

CREATE TABLE book_embeddings (
    book_id    uuid PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
    embedding  halfvec(1024) NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX idx_book_embeddings_hnsw
    ON book_embeddings USING hnsw (embedding halfvec_cosine_ops);

-- Settings that the global administrator changes without a restart. Values that are not
-- secret are stored as they are (`value`). Secrets, such as API keys, are encrypted with
-- the master key (`value_enc`, AES-256-GCM), and the API never gives them back.
CREATE TABLE app_settings (
    key        text PRIMARY KEY,
    value      text,
    value_enc  bytea,
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- Accounts created by invitation, when registration is closed, which is the default. The
-- person receives a link by email, whose token works once and for a limited time, then
-- chooses a name and a password.
CREATE TABLE invitations (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    token_hash      text NOT NULL UNIQUE,  -- hash of the token, which is not stored itself
    email           citext NOT NULL,
    is_global_admin boolean NOT NULL DEFAULT false,
    library_id      uuid REFERENCES libraries(id) ON DELETE CASCADE,
    library_role    library_role,
    can_download    boolean NOT NULL DEFAULT false,
    expires_at      timestamptz NOT NULL,
    accepted_at     timestamptz,  -- when it was used
    created_at      timestamptz NOT NULL DEFAULT now(),
    -- Who made it: it only counts while they may still make it.
    invited_by      uuid REFERENCES users(id) ON DELETE CASCADE
);

CREATE INDEX invitations_email_idx ON invitations (email);

-- How each user reads each book. No row means the defaults for its format.
CREATE TABLE reader_settings (
    user_id     uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    book_id     uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    double_page boolean NOT NULL,
    rtl         boolean NOT NULL,
    PRIMARY KEY (user_id, book_id)
);

-- Shared annotations are looked up by book.
CREATE INDEX idx_annotations_shared ON annotations (book_id) WHERE shared;

-- Full-text search in book descriptions and contents.
CREATE EXTENSION IF NOT EXISTS pg_trgm;

-- One search configuration per language PostgreSQL can stem. No word is ignored:
-- the usual lists would drop "été" in French, and "to be or not to be" whole.
-- `rayonne_simple` is for all other languages: words are compared as they are.
DO $$
DECLARE
    name text;
BEGIN
    FOR name IN
        SELECT cfgname FROM pg_ts_config WHERE cfgnamespace = 'pg_catalog'::regnamespace
    LOOP
        EXECUTE format('CREATE TEXT SEARCH CONFIGURATION rayonne_%s (COPY = pg_catalog.%I)',
                       name, name);
        IF name <> 'simple' THEN
            EXECUTE format('CREATE TEXT SEARCH DICTIONARY rayonne_%s
                            (TEMPLATE = snowball, Language = %I)', name, name);
            EXECUTE format('ALTER TEXT SEARCH CONFIGURATION rayonne_%s ALTER MAPPING FOR
                            asciiword, asciihword, hword_asciipart, word, hword, hword_part
                            WITH rayonne_%s', name, name);
        END IF;
    END LOOP;
END $$;

-- Removes accents and ligatures. This comes after stemming, which needs the
-- accents: "arrêtèrent" gives "arrêt", then "arret".
CREATE FUNCTION search_fold(content text) RETURNS text
LANGUAGE sql IMMUTABLE STRICT PARALLEL SAFE AS $$
    SELECT replace(replace(replace(normalize(
        regexp_replace(normalize(content, NFD), '[\u0300-\u036f]', '', 'g'),
        NFC), 'œ', 'oe'), 'æ', 'ae'), 'ß', 'ss')
$$;

CREATE FUNCTION search_vector(language text, content text) RETURNS tsvector
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT search_fold(to_tsvector(('rayonne_' || language)::regconfig, content)::text)::tsvector
$$;

-- All the words of a query.
CREATE FUNCTION search_query(language text, query text) RETURNS tsquery
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT search_fold(
        websearch_to_tsquery(('rayonne_' || language)::regconfig, query)::text)::tsquery
$$;

-- The words of a query without the small ones ("the", "of"), so that a passage
-- can be found when these differ. All of them if there are no others.
CREATE FUNCTION search_query_main(language text, query text) RETURNS tsquery
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT CASE numnode(main) WHEN 0 THEN search_query(language, query) ELSE main END
    FROM (SELECT search_fold(websearch_to_tsquery(
        ('pg_catalog.' || language)::regconfig, query)::text)::tsquery AS main) q
$$;

-- Search configuration for a language code: ISO 639-1, 639-2 or 639-3, with or
-- without a region.
CREATE FUNCTION search_language(code text) RETURNS text LANGUAGE sql STABLE AS $$
    SELECT COALESCE(
        (SELECT l.name FROM (VALUES
            ('arabic', '{ar,ara}'), ('armenian', '{hy,hye,arm}'), ('basque', '{eu,eus,baq}'),
            ('catalan', '{ca,cat}'), ('danish', '{da,dan}'), ('dutch', '{nl,nld,dut}'),
            ('english', '{en,eng}'), ('esperanto', '{eo,epo}'), ('estonian', '{et,est}'),
            ('finnish', '{fi,fin}'), ('french', '{fr,fra,fre}'), ('german', '{de,deu,ger}'),
            ('greek', '{el,ell,gre}'), ('hindi', '{hi,hin}'), ('hungarian', '{hu,hun}'),
            ('indonesian', '{id,ind}'), ('irish', '{ga,gle}'), ('italian', '{it,ita}'),
            ('lithuanian', '{lt,lit}'), ('nepali', '{ne,nep}'),
            ('norwegian', '{no,nor,nb,nob,nn,nno}'), ('polish', '{pl,pol}'),
            ('portuguese', '{pt,por}'), ('romanian', '{ro,ron,rum}'), ('russian', '{ru,rus}'),
            ('serbian', '{sr,srp}'), ('spanish', '{es,spa}'), ('swedish', '{sv,swe}'),
            ('tamil', '{ta,tam}'), ('turkish', '{tr,tur}'), ('yiddish', '{yi,yid}')
         ) AS l (name, codes)
         JOIN pg_ts_config c ON c.cfgname = 'rayonne_' || l.name
         WHERE lower(split_part(replace(code, '_', '-'), '-', 1)) = ANY (l.codes::text[])
         LIMIT 1),
        'simple')
$$;

-- What the search looks at in the description of a book.
CREATE TABLE book_search (
    book_id  uuid PRIMARY KEY REFERENCES books (id) ON DELETE CASCADE,
    language text NOT NULL,
    -- Title, authors and series, in lower case without accents, for parts of
    -- words and typing errors.
    names    text NOT NULL,
    tsv      tsvector NOT NULL
);


-- Triggers, so that no way of changing a book can forget the search.
CREATE FUNCTION book_search_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME = 'books' THEN
        PERFORM refresh_book_search(NEW.id);
    ELSIF TG_OP = 'DELETE' THEN
        PERFORM refresh_book_search(OLD.book_id);
    ELSE
        PERFORM refresh_book_search(NEW.book_id);
    END IF;
    RETURN NULL;
END $$;


CREATE INDEX idx_book_search_language ON book_search (language);

CREATE INDEX idx_book_search_tsv ON book_search USING gin (tsv);

CREATE INDEX idx_book_search_names ON book_search USING gin (names gin_trgm_ops);

-- Text of the books, in clear: PostgreSQL could not search it otherwise.
CREATE TABLE passages (
    book_id    uuid NOT NULL,
    format     text NOT NULL,
    position   integer NOT NULL,
    -- {"page"} in a PDF (from 1), {"spine", "href", "offset"} in an EPUB.
    location   jsonb NOT NULL,
    content    text NOT NULL,
    tsv        tsvector NOT NULL,
    -- It was recognised from an image.
    recognised boolean NOT NULL DEFAULT false,
    PRIMARY KEY (book_id, format, position),
    FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE
);

CREATE INDEX idx_passages_tsv ON passages USING gin (tsv);

CREATE INDEX idx_book_formats_language ON book_formats (text_language);

CREATE INDEX idx_book_formats_text ON book_formats (format)
    WHERE object_key IS NOT NULL AND text_key IS DISTINCT FROM object_key;

-- Languages in use, read from the ends of the two indexes: this stays fast with
-- many books, unlike DISTINCT.
CREATE FUNCTION search_languages() RETURNS SETOF text LANGUAGE sql STABLE AS $$
    WITH RECURSIVE described (language) AS (
        SELECT min(language) FROM book_search
        UNION ALL
        SELECT (SELECT min(s.language) FROM book_search s WHERE s.language > d.language)
        FROM described d WHERE d.language IS NOT NULL
    ), extracted (language) AS (
        SELECT min(text_language) FROM book_formats
        UNION ALL
        SELECT (SELECT min(f.text_language) FROM book_formats f WHERE f.text_language > e.language)
        FROM extracted e WHERE e.language IS NOT NULL
    )
    SELECT language FROM described WHERE language IS NOT NULL
    UNION
    SELECT language FROM extracted WHERE language IS NOT NULL
$$;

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

-- Stems of the words of a query, without the small ones unless there are no
-- others. Used to find which words to highlight in a text.
CREATE FUNCTION search_words(language text, query text) RETURNS text[]
LANGUAGE sql STABLE STRICT PARALLEL SAFE AS $$
    SELECT CASE cardinality(main)
        WHEN 0 THEN tsvector_to_array(search_vector(language, query)) ELSE main END
    FROM (SELECT tsvector_to_array(search_fold(to_tsvector(
        ('pg_catalog.' || language)::regconfig, query)::text)::tsvector) AS main) q
$$;

-- Who did what, and when. Users, libraries and books are named as they were at
-- the time and without foreign keys, so that entries outlive them.
CREATE TABLE audit_log (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    at          timestamptz NOT NULL DEFAULT now(),
    -- Missing when nobody was signed in, as for a failed sign-in.
    actor_id    uuid,
    actor       text,
    action      text NOT NULL,
    outcome     text NOT NULL CHECK (outcome IN ('success', 'refused', 'failed')),
    library_id  uuid,
    target_kind text,
    target_id   uuid,
    target      text,
    details     jsonb NOT NULL DEFAULT '{}'
);

CREATE INDEX idx_audit_log_at ON audit_log (at);

CREATE INDEX idx_audit_log_library ON audit_log (library_id, id DESC);

-- Entries are only ever added, then removed after the retention period. This
-- guards against mistakes in the application, not against the owner of the
-- database.
CREATE FUNCTION audit_log_is_append_only() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP = 'DELETE' AND current_setting('rayonne.audit_retention', true) = 'on' THEN
        RETURN NULL;
    END IF;
    RAISE EXCEPTION 'the audit log cannot be changed';
END $$;

CREATE TRIGGER audit_log_append_only BEFORE UPDATE OR DELETE OR TRUNCATE ON audit_log
    FOR EACH STATEMENT EXECUTE FUNCTION audit_log_is_append_only();

-- Codes that replace the authenticator app, each of them once. Like tokens, only
-- their hashes are kept.
CREATE TABLE recovery_codes (
    user_id   uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash text NOT NULL,
    used_at   timestamptz,
    PRIMARY KEY (user_id, code_hash)
);

-- Where each user is with a book. No row means unread.
CREATE TABLE reading_status (
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books (id) ON DELETE CASCADE,
    status     text NOT NULL CHECK (status IN ('reading', 'read')),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, book_id)
);

CREATE INDEX idx_reading_status_book ON reading_status (book_id);

-- Lists in the usual orders. The expressions are those of filters.rs; an index
-- entry cannot be longer than about 2,700 bytes.
CREATE INDEX idx_books_by_title ON books
    (library_id, left(COALESCE(NULLIF(title_sort, ''), title), 200), id)
    WHERE deleted_at IS NULL;

CREATE INDEX idx_books_by_author ON books
    (library_id, left(NULLIF(author_sort, ''), 200),
     left(COALESCE(NULLIF(title_sort, ''), title), 200), id)
    WHERE deleted_at IS NULL;

CREATE INDEX idx_books_by_date ON books (library_id, added_at, id) WHERE deleted_at IS NULL;

-- Books of an author, a tag, a language or a publisher.
CREATE INDEX idx_book_authors_author ON book_authors (author_id);

CREATE INDEX idx_book_tags_tag ON book_tags (tag_id);

CREATE INDEX idx_book_languages_language ON book_languages (language_id);

CREATE INDEX idx_books_publisher ON books (publisher_id);

-- Libraries that a user browses together, under a name of their own.
CREATE TABLE catalogues (
    id      uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name    text NOT NULL,
    UNIQUE (user_id, name),
    UNIQUE (id, user_id)
);

-- They refer to the access of the user, not just to the library: losing one
-- removes the other.
CREATE TABLE catalogue_libraries (
    catalogue_id uuid NOT NULL,
    user_id      uuid NOT NULL,
    library_id   uuid NOT NULL,
    PRIMARY KEY (catalogue_id, library_id),
    FOREIGN KEY (catalogue_id, user_id) REFERENCES catalogues (id, user_id) ON DELETE CASCADE,
    FOREIGN KEY (user_id, library_id)
        REFERENCES library_members (user_id, library_id) ON DELETE CASCADE
);

CREATE INDEX idx_catalogue_libraries_member ON catalogue_libraries (user_id, library_id);

-- Named ways of showing books: mode, filters and sorting.
CREATE TABLE views (
    id       uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id  uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    name     text NOT NULL,
    settings jsonb NOT NULL,
    UNIQUE (user_id, name)
);

CREATE INDEX idx_books_color ON books (id)
    WHERE cover_object_key IS NOT NULL AND cover_color_key IS DISTINCT FROM cover_object_key;

CREATE INDEX idx_book_formats_pages ON book_formats (format)
    WHERE object_key IS NOT NULL AND pages_key IS DISTINCT FROM object_key;

-- Answers of public bibliographic sources that allow keeping them, so that they
-- are not asked the same twice. Nothing tells who asked.
CREATE TABLE source_answers (
    url        text PRIMARY KEY,
    answer     text NOT NULL,
    expires_at timestamptz NOT NULL,
    -- To ask whether an old answer is still right, instead of getting it again.
    etag       text
);

CREATE INDEX idx_source_answers_expiry ON source_answers (expires_at);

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
    tries    integer NOT NULL DEFAULT 0,
    -- As in `completions`. The others go first.
    limited  boolean NOT NULL DEFAULT false
);

CREATE INDEX idx_batch_books_batch ON batch_books (batch_id, state, position);

-- Names that look alike, but that someone said are not the same.
CREATE TABLE distinct_names (
    library_id uuid NOT NULL REFERENCES libraries (id) ON DELETE CASCADE,
    field      text NOT NULL,
    names      text[] NOT NULL,
    PRIMARY KEY (library_id, field, names)
);

-- Books that a user does not want to be recommended.
CREATE TABLE dismissals (
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    book_id    uuid NOT NULL REFERENCES books (id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, book_id)
);

CREATE INDEX idx_dismissals_book ON dismissals (book_id);

-- Books that no library has, and that a user does not want to be recommended.
-- What tells them apart is kept, since only their source knows them.
CREATE TABLE absent_dismissals (
    user_id    uuid NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    source     text NOT NULL,
    source_id  text NOT NULL,
    title      text NOT NULL,
    authors    text[] NOT NULL,
    series     text,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, source, source_id)
);

-- Stored files that nothing uses any more, until they are removed from storage.
CREATE TABLE discarded_files (
    object_key   text PRIMARY KEY,
    -- Someone may be receiving it.
    removable_at timestamptz NOT NULL DEFAULT now(),
    -- Of the files that were replaced, or 0.
    size         bigint NOT NULL DEFAULT 0
);

-- Tokens that the language model used each month, to limit them.
CREATE TABLE ai_usage (
    -- First day of the month, in UTC.
    month   date NOT NULL,
    -- NULL for the whole server, including accounts deleted since.
    user_id uuid REFERENCES users (id) ON DELETE CASCADE,
    tokens  bigint NOT NULL DEFAULT 0,
    UNIQUE NULLS NOT DISTINCT (month, user_id)
);

-- What people did in a comic. Everyone is in book_authors; those without a row here
-- have no known role.
CREATE TABLE book_roles (
    book_id   uuid NOT NULL,
    author_id uuid NOT NULL,
    role      text NOT NULL CHECK (role IN
        ('writer', 'artist', 'inker', 'colorist', 'letterer', 'cover_artist', 'translator')),
    position  integer NOT NULL,
    PRIMARY KEY (book_id, role, author_id),
    FOREIGN KEY (book_id, author_id) REFERENCES book_authors (book_id, author_id)
        ON DELETE CASCADE
);

CREATE INDEX idx_book_roles_person ON book_roles (book_id, author_id);

-- 2 comes before 10.
CREATE COLLATION natural_order (provider = icu, locale = 'und-u-kn-true');

-- As it was given: "2026-03-12", "2026-W11", "2026-03" or "2026".
CREATE FUNCTION issue_date(first timestamptz, date_precision text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT to_char(first AT TIME ZONE 'UTC', CASE date_precision
        WHEN 'week' THEN 'IYYY-"W"IW'
        WHEN 'month' THEN 'YYYY-MM'
        WHEN 'year' THEN 'YYYY'
        ELSE 'YYYY-MM-DD' END)
$$;

-- The same as people write it, in French and in English, to find it.
CREATE FUNCTION issue_date_words(first timestamptz, date_precision text) RETURNS text
LANGUAGE sql STABLE AS $$
    SELECT CASE date_precision
        WHEN 'week' THEN to_char(day, '"semaine" FMIW "week" FMIW IYYY')
        WHEN 'year' THEN to_char(day, 'YYYY')
        ELSE concat_ws(' ',
            CASE WHEN date_precision IS NULL THEN to_char(day, 'FMDD') END, french,
            to_char(day, 'YYYY'),
            CASE WHEN date_precision IS NULL THEN to_char(day, 'FMDD') END, english,
            to_char(day, 'YYYY'),
            CASE WHEN date_precision IS NULL THEN to_char(day, 'DD.MM.YYYY DD/MM/YYYY') END)
        END
    FROM (SELECT first AT TIME ZONE 'UTC' AS day) d
    CROSS JOIN LATERAL (SELECT
        ('{janvier,février,mars,avril,mai,juin,juillet,août,septembre,octobre,novembre,décembre}'
            ::text[])[extract(month FROM day)::int] AS french,
        ('{January,February,March,April,May,June,July,August,September,October,November,December}'
            ::text[])[extract(month FROM day)::int] AS english) m
    WHERE first IS NOT NULL
$$;



CREATE TRIGGER book_search AFTER INSERT OR UPDATE OF title, comments, series_id, kind,
    issue_number, issue_edition, pubdate, date_precision ON books
    FOR EACH ROW EXECUTE FUNCTION book_search_changed();

-- What people wrote about the content of newspapers and magazines.
CREATE TABLE articles (
    book_id  uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    position integer NOT NULL,
    title    text NOT NULL,
    -- Not in `authors`: they did not write the whole issue.
    authors  text[] NOT NULL DEFAULT '{}',
    section  text,
    -- In the file, from 1.
    page     integer CHECK (page > 0),
    PRIMARY KEY (book_id, position)
);

-- Writes what the search looks at in the description of a book.
CREATE OR REPLACE FUNCTION refresh_book_search(book uuid) RETURNS void LANGUAGE sql AS $$
    INSERT INTO book_search (book_id, language, names, tsv)
    SELECT b.id, l.language,
           search_fold(lower(concat_ws(' ', b.title, n.authors, n.series,
                                       left(n.articles, 50000)))),
           setweight(search_vector(l.language, concat_ws(' ', b.title, n.issue)), 'A') ||
           setweight(search_vector(l.language, concat_ws(' ', n.authors, n.series,
                                                         left(n.articles, 100000))), 'B') ||
           setweight(search_vector(l.language, COALESCE(n.tags, '')), 'C') ||
           -- Descriptions contain HTML, which the parser skips.
           setweight(search_vector(l.language, left(COALESCE(b.comments, ''), 100000)), 'D')
    FROM books b
    CROSS JOIN LATERAL (
        SELECT search_language((
            SELECT lg.code FROM book_languages bl JOIN languages lg ON lg.id = bl.language_id
            WHERE bl.book_id = b.id ORDER BY bl.position LIMIT 1)) AS language
    ) l
    CROSS JOIN LATERAL (
        SELECT (SELECT string_agg(a.name, ' ' ORDER BY ba.position) FROM book_authors ba
                JOIN authors a ON a.id = ba.author_id
                WHERE ba.book_id = b.id AND b.kind NOT IN ('newspaper', 'magazine')) AS authors,
               (SELECT s.name FROM series s WHERE s.id = b.series_id) AS series,
               (SELECT string_agg(t.name, ' ') FROM book_tags bt
                JOIN tags t ON t.id = bt.tag_id WHERE bt.book_id = b.id) AS tags,
               (SELECT string_agg(concat_ws(' ', a.title, array_to_string(a.authors, ' ')), ' '
                                  ORDER BY a.position) FROM articles a
                WHERE a.book_id = b.id AND b.kind IN ('newspaper', 'magazine')) AS articles,
               CASE WHEN b.kind IN ('newspaper', 'magazine') THEN
                   concat_ws(' ', b.issue_number, b.issue_edition,
                             issue_date(b.pubdate, b.date_precision),
                             issue_date_words(b.pubdate, b.date_precision)) END AS issue
    ) n
    WHERE b.id = book
    ON CONFLICT (book_id) DO UPDATE
        SET language = EXCLUDED.language, names = EXCLUDED.names, tsv = EXCLUDED.tsv
$$;

-- Once for all the articles of a book, which are written together.
CREATE FUNCTION articles_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM refresh_book_search(c.book_id) FROM (SELECT DISTINCT book_id FROM changed) c;
    RETURN NULL;
END $$;

CREATE TRIGGER book_search_added AFTER INSERT ON articles
    REFERENCING NEW TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION articles_changed();

CREATE TRIGGER book_search_removed AFTER DELETE ON articles
    REFERENCING OLD TABLE AS changed FOR EACH STATEMENT EXECUTE FUNCTION articles_changed();

CREATE INDEX idx_book_formats_clean ON book_formats (book_id)
    WHERE object_key IS NOT NULL AND clean_key IS DISTINCT FROM object_key
    AND format IN ('EPUB', 'CBZ');

CREATE SEQUENCE clean_numbers;

CREATE INDEX idx_book_formats_clean_number ON book_formats (clean_number);

-- The last cleaning that was asked for in each library.
CREATE TABLE cleanings (
    library_id uuid PRIMARY KEY REFERENCES libraries(id) ON DELETE CASCADE,
    started_by uuid REFERENCES users(id) ON DELETE SET NULL,
    started_at timestamptz NOT NULL DEFAULT now(),
    ended_at   timestamptz,
    -- Before all was done.
    stopped    boolean NOT NULL DEFAULT false,
    -- Libraries take turns.
    worked_at  timestamptz
);

CREATE INDEX idx_cleanings_running ON cleanings (worked_at) WHERE ended_at IS NULL;

-- Its files.
CREATE TABLE cleaning_files (
    book_id    uuid NOT NULL,
    format     text NOT NULL,
    library_id uuid NOT NULL REFERENCES cleanings(library_id) ON DELETE CASCADE,
    -- As `book_formats.clean_result`. Waits without it; 'stopped' if it was given up.
    result     text,
    saved      bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (book_id, format),
    FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE
);

CREATE INDEX idx_cleaning_files_library ON cleaning_files (library_id, result);

CREATE INDEX idx_book_formats_isbn ON book_formats (book_id)
    WHERE object_key IS NOT NULL AND isbn_key IS DISTINCT FROM object_key;

-- Without a row, nobody knows.
CREATE TABLE book_origins (
    book_id   uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    -- As `PATCH /books/{id}` calls it, or 'isbn'.
    field     text NOT NULL,
    -- 'file', 'source', 'ai' or 'person'.
    origin    text NOT NULL,
    -- Those that gave the value.
    sources   text[] NOT NULL DEFAULT '{}',
    at        timestamptz NOT NULL DEFAULT now(),
    -- Someone said that it is right: it is not questioned any more.
    confirmed boolean NOT NULL DEFAULT false,
    -- If the AI chose the value: those between which it did, as in `book_doubts`.
    among     jsonb,
    PRIMARY KEY (book_id, field)
);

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

-- How far each book is with that.
CREATE TABLE completions (
    book_id       uuid PRIMARY KEY REFERENCES books(id) ON DELETE CASCADE,
    -- Without one, the book was added alone.
    run_id        uuid REFERENCES completion_runs(id) ON DELETE SET NULL,
    -- 'waiting', 'done', 'left' (nothing to ask), 'failed', 'undoing' or 'undone'.
    state         text NOT NULL DEFAULT 'waiting',
    queued_at     timestamptz NOT NULL DEFAULT now(),
    ended_at      timestamptz,
    -- Answers by source, until all have answered. As text, since it is never searched.
    answers       text NOT NULL DEFAULT '{}',
    tries         integer NOT NULL DEFAULT 0,
    resume_at     timestamptz,
    changed       boolean NOT NULL DEFAULT false,
    -- What was changed, as it was.
    before        jsonb,
    -- What the AI answered. It is asked once for each book.
    verdict       jsonb,
    model         text,
    input_tokens  bigint NOT NULL DEFAULT 0,
    output_tokens bigint NOT NULL DEFAULT 0,
    -- Waits until a source with a limit can be asked again.
    limited       boolean NOT NULL DEFAULT false,
    -- What the other sources say was written in the meantime.
    draft         boolean NOT NULL DEFAULT false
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

-- Requests sent lately to a source that limits them, by way of access: without an account, or
-- with a token.
CREATE TABLE source_requests (
    access text NOT NULL,
    at     timestamptz NOT NULL DEFAULT clock_timestamp()
);

CREATE INDEX idx_source_requests ON source_requests (access, at);

-- Until when a source asked to be left alone.
CREATE TABLE source_pauses (
    access text PRIMARY KEY,
    until  timestamptz NOT NULL
);

-- The page of a book in each source that knows it, to name them.
CREATE TABLE book_pages (
    book_id uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    source  text NOT NULL,
    url     text NOT NULL,
    PRIMARY KEY (book_id, source)
);

-- Imports from Calibre, which go on without the page that started them.
CREATE TABLE imports (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    -- Null once they are deleted: the import then ends, and gives its access back.
    library_id    uuid REFERENCES libraries ON DELETE SET NULL,
    user_id       uuid REFERENCES users ON DELETE SET NULL,
    source        text NOT NULL CHECK (source IN ('nextcloud', 'webdav', 'server')),
    -- Of the WebDAV server. Null for a folder of the server.
    address       text,
    folder        text NOT NULL,
    -- User name and password, encrypted for this import only.
    access        bytea,
    state         text NOT NULL DEFAULT 'running'
        CHECK (state IN ('running', 'needs_access', 'done', 'cancelled', 'failed')),
    stop          boolean NOT NULL DEFAULT false,
    -- Only the files that an earlier import could not have.
    only_problems boolean NOT NULL DEFAULT false,
    -- Why it waits, or why it ended.
    problem       text,
    resume_at     timestamptz NOT NULL DEFAULT now(),
    failures      integer NOT NULL DEFAULT 0,
    refusals      integer NOT NULL DEFAULT 0,
    -- The `metadata.db` of the library, in storage.
    catalogue_key text,
    -- How many times it was read since the last success, in case it stops the program each time.
    catalogue_tries smallint NOT NULL DEFAULT 0,
    -- Identifier in Calibre of the last book that was dealt with.
    done_id       bigint NOT NULL DEFAULT -1,
    -- What is stored of the next one.
    current       jsonb,
    title         text,
    -- Null until the catalogue is read.
    books_total   integer,
    books_done    integer NOT NULL DEFAULT 0,
    bytes_total   bigint NOT NULL DEFAULT 0,
    bytes_done    bigint NOT NULL DEFAULT 0,
    bytes_current bigint NOT NULL DEFAULT 0,
    -- Without the time spent waiting.
    seconds       double precision NOT NULL DEFAULT 0,
    outcome       jsonb NOT NULL DEFAULT '{}',
    run_id        uuid REFERENCES completion_runs ON DELETE SET NULL,
    started_at    timestamptz NOT NULL DEFAULT clock_timestamp(),
    finished_at   timestamptz,
    -- When to ask Nextcloud again to delete the app password.
    revoke_at     timestamptz,
    revocations   integer NOT NULL DEFAULT 0,
    -- It could not be deleted.
    access_left   boolean NOT NULL DEFAULT false
);

CREATE UNIQUE INDEX imports_library ON imports (library_id) WHERE state IN ('running', 'needs_access');

CREATE UNIQUE INDEX imports_user ON imports (user_id) WHERE state IN ('running', 'needs_access');

-- Files that an import could not have, and books that it could not save.
CREATE TABLE import_problems (
    id        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    import_id uuid NOT NULL REFERENCES imports ON DELETE CASCADE,
    book_id   uuid REFERENCES books ON DELETE CASCADE,
    title     text NOT NULL,
    -- Folder of the book in the library, and name of its file there.
    path      text NOT NULL,
    name      text NOT NULL,
    -- Null for a cover.
    format    text,
    size      bigint NOT NULL DEFAULT 0,
    reason    text NOT NULL,
    -- It was tried again at the end.
    final     boolean NOT NULL DEFAULT false
);

CREATE INDEX import_problems_import ON import_problems (import_id);

-- What the background work can use, for the server to know. Without a row, nothing waits.
CREATE TABLE ocr_engines (
    name      text PRIMARY KEY,
    version   text NOT NULL,
    languages text[] NOT NULL
);

-- Files with pages to read.
CREATE TABLE scans (
    book_id   uuid NOT NULL,
    format    text NOT NULL,
    -- `left` until someone asks for it, `language` if its language is not installed.
    state     text NOT NULL CHECK (state IN ('waiting', 'done', 'left', 'language')),
    by_hand   boolean NOT NULL DEFAULT false,
    queued_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    -- The first and the last pages were read, or could not be.
    ends_read boolean NOT NULL DEFAULT false,
    -- As Tesseract names them, such as `fra+eng`. Null until it is known.
    language  text,
    missing   text,
    -- The search does not have the last changes of its pages yet.
    is_behind boolean NOT NULL DEFAULT false,
    -- Increases each time that the text of a page changes.
    changes   bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (book_id, format),
    FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE
);

CREATE INDEX scans_waiting ON scans (by_hand, ends_read, queued_at) WHERE state = 'waiting';

-- Their pages, and what was read on them.
CREATE TABLE scan_pages (
    book_id        uuid NOT NULL,
    format         text NOT NULL,
    -- From 1: a page of a PDF, or one of the pictures of an EPUB.
    page           integer NOT NULL,
    -- As in `passages`.
    location       jsonb NOT NULL,
    -- Longest side of the image to read, in pixels.
    side           integer NOT NULL,
    is_end         boolean NOT NULL,
    -- The file has a text for this page, but in fonts that do not say which letters they draw.
    is_garbled     boolean NOT NULL DEFAULT false,
    -- The rest of the book has text: this can be an illustration.
    may_be_picture boolean NOT NULL DEFAULT false,
    state          text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'read', 'picture', 'failed')),
    tries          smallint NOT NULL DEFAULT 0,
    engine         text,
    engine_version text,
    language       text,
    -- {"width", "height", "lines": [[paragraph, [[x, y, width, height, confidence, "word"]]]]}
    words          jsonb,
    -- From 0 to 100.
    confidence     real,
    -- A slower engine reads some pages again, once for each of its versions. The better text
    -- is kept.
    -- The first reading was difficult, or missed a part of the page.
    is_doubtful    boolean NOT NULL DEFAULT false,
    -- Most of the words that were found do not exist.
    is_poor        boolean NOT NULL DEFAULT false,
    -- Someone asked for it.
    second_asked   boolean NOT NULL DEFAULT false,
    second_tries   smallint NOT NULL DEFAULT 0,
    -- The version that read it again, even if its text was not kept.
    second_version text,
    PRIMARY KEY (book_id, format, page),
    FOREIGN KEY (book_id, format) REFERENCES scans ON DELETE CASCADE
);

CREATE INDEX scan_pages_second ON scan_pages (book_id, format)
    WHERE is_doubtful OR second_asked;

-- PDFs made from those that are only images, with their recognised text: another file, next
-- to the original.
CREATE TABLE scan_copies (
    book_id    uuid NOT NULL,
    format     text NOT NULL,
    state      text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'ready', 'refused')),
    -- Why it was refused: `signed`, `protected` or `failed`.
    reason     text,
    tries      smallint NOT NULL DEFAULT 0,
    queued_at  timestamptz NOT NULL DEFAULT clock_timestamp(),
    -- The original, and what `scans.changes` was, when this copy was made.
    source_key text,
    made_from  bigint,
    object_key text UNIQUE,
    size       bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (book_id, format),
    FOREIGN KEY (book_id, format) REFERENCES scans ON DELETE CASCADE
);

CREATE INDEX scan_copies_waiting ON scan_copies (queued_at) WHERE state = 'waiting';

-- Whatever deletes or replaces a copy, its file is then removed from storage. Someone may
-- be receiving it.
CREATE FUNCTION discard_scan_copy() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO discarded_files (object_key, removable_at, size)
        VALUES (OLD.object_key, now() + interval '1 hour', OLD.size)
        ON CONFLICT DO NOTHING;
    RETURN NULL;
END
$$;

CREATE TRIGGER scan_copy_deleted AFTER DELETE ON scan_copies
    FOR EACH ROW WHEN (OLD.object_key IS NOT NULL) EXECUTE FUNCTION discard_scan_copy();

CREATE TRIGGER scan_copy_replaced AFTER UPDATE OF object_key ON scan_copies
    FOR EACH ROW WHEN (OLD.object_key IS NOT NULL AND OLD.object_key IS DISTINCT FROM NEW.object_key)
    EXECUTE FUNCTION discard_scan_copy();

-- Those that it reaches, unless it reaches all of them. When they are deleted, it reaches
-- nothing.
CREATE TABLE api_token_libraries (
    token_id   uuid NOT NULL REFERENCES api_tokens(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    PRIMARY KEY (token_id, library_id)
);

CREATE INDEX api_token_libraries_library ON api_token_libraries (library_id);

-- When the record or the files of each book last changed, for the programs that keep a copy
-- of a library. A row stays for a while once the book has left the library.
CREATE TABLE book_changes (
    book_id    uuid NOT NULL,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    -- Never twice the same for a book: it is also the version of its record.
    changed_at timestamptz NOT NULL,
    -- In the trash, deleted for good, or in another library.
    gone       boolean NOT NULL DEFAULT false,
    PRIMARY KEY (book_id, library_id)
);

CREATE INDEX idx_book_changes ON book_changes (library_id, changed_at, book_id);

CREATE INDEX idx_book_changes_gone ON book_changes (changed_at) WHERE gone;

-- The time is taken once the transaction has changed something: those who read the changes
-- count on it to know which transactions they have to wait for.
CREATE FUNCTION book_has_changed(books uuid[]) RETURNS void LANGUAGE sql AS $$
    INSERT INTO book_changes (book_id, library_id, changed_at, gone)
    SELECT b.id, b.library_id, clock_timestamp(), b.deleted_at IS NOT NULL
    FROM books b WHERE b.id = ANY(books) ORDER BY b.id
    ON CONFLICT (book_id, library_id) DO UPDATE SET
        changed_at = GREATEST(clock_timestamp(), book_changes.changed_at + interval '1 microsecond'),
        gone = EXCLUDED.gone
    -- What happens to a book in the trash is not worth telling.
    WHERE NOT (book_changes.gone AND EXCLUDED.gone)
$$;

CREATE FUNCTION book_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF TG_OP <> 'INSERT' THEN
        IF TG_OP = 'DELETE' OR OLD.library_id <> NEW.library_id THEN
            -- Nobody follows a library that is being deleted.
            INSERT INTO book_changes (book_id, library_id, changed_at, gone)
            SELECT OLD.id, l.id, clock_timestamp(), true FROM libraries l WHERE l.id = OLD.library_id
            ON CONFLICT (book_id, library_id) DO UPDATE SET
                changed_at = GREATEST(clock_timestamp(), book_changes.changed_at + interval '1 microsecond'),
                gone = true;
        END IF;
    END IF;
    IF TG_OP <> 'DELETE' THEN
        PERFORM book_has_changed(ARRAY[NEW.id]);
    END IF;
    RETURN NULL;
END $$;

CREATE TRIGGER book_changes_new AFTER INSERT OR DELETE ON books
    FOR EACH ROW EXECUTE FUNCTION book_changed();

CREATE TRIGGER book_changes AFTER UPDATE ON books FOR EACH ROW
    WHEN ((OLD.library_id, OLD.kind, OLD.title, OLD.title_sort, OLD.series_id, OLD.series_index,
           OLD.publisher_id, OLD.pubdate, OLD.comments, OLD.cover_object_key,
           OLD.issue_number, OLD.issue_edition, OLD.date_precision, OLD.deleted_at)
          IS DISTINCT FROM
          (NEW.library_id, NEW.kind, NEW.title, NEW.title_sort, NEW.series_id, NEW.series_index,
           NEW.publisher_id, NEW.pubdate, NEW.comments, NEW.cover_object_key,
           NEW.issue_number, NEW.issue_edition, NEW.date_precision, NEW.deleted_at))
    EXECUTE FUNCTION book_changed();

CREATE FUNCTION part_of_book_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM book_has_changed(ARRAY[CASE WHEN TG_OP = 'DELETE' THEN OLD.book_id ELSE NEW.book_id END]);
    RETURN NULL;
END $$;

CREATE TRIGGER book_changes_new AFTER INSERT OR DELETE ON book_formats
    FOR EACH ROW EXECUTE FUNCTION part_of_book_changed();

-- Not when its text has been read, for example.
CREATE TRIGGER book_changes AFTER UPDATE ON book_formats FOR EACH ROW
    WHEN ((OLD.format, OLD.original_name, OLD.file_size, OLD.object_key, OLD.sha256)
          IS DISTINCT FROM
          (NEW.format, NEW.original_name, NEW.file_size, NEW.object_key, NEW.sha256))
    EXECUTE FUNCTION part_of_book_changed();

CREATE FUNCTION name_of_books_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM book_has_changed(CASE TG_TABLE_NAME
        WHEN 'authors' THEN ARRAY(SELECT book_id FROM book_authors WHERE author_id = NEW.id
                                  UNION SELECT book_id FROM book_roles WHERE author_id = NEW.id)
        WHEN 'tags' THEN ARRAY(SELECT book_id FROM book_tags WHERE tag_id = NEW.id)
        WHEN 'publishers' THEN ARRAY(SELECT id FROM books WHERE publisher_id = NEW.id)
        WHEN 'series' THEN ARRAY(SELECT id FROM books WHERE series_id = NEW.id)
    END);
    RETURN NULL;
END $$;

CREATE TRIGGER book_changes AFTER UPDATE ON authors FOR EACH ROW
    WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION name_of_books_changed();

CREATE TRIGGER book_changes AFTER UPDATE ON tags FOR EACH ROW
    WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION name_of_books_changed();

CREATE TRIGGER book_changes AFTER UPDATE ON publishers FOR EACH ROW
    WHEN (OLD.name IS DISTINCT FROM NEW.name) EXECUTE FUNCTION name_of_books_changed();

CREATE TRIGGER book_changes AFTER UPDATE ON series FOR EACH ROW
    WHEN ((OLD.name, OLD.frequency, OLD.issn) IS DISTINCT FROM (NEW.name, NEW.frequency, NEW.issn))
    EXECUTE FUNCTION name_of_books_changed();

-- Books are looked for by the file and by the identifiers that a program has.
CREATE INDEX idx_book_formats_sha256 ON book_formats (sha256);

CREATE INDEX idx_book_formats_original_sha256 ON book_formats (original_sha256)
    WHERE original_sha256 IS NOT NULL;

CREATE INDEX idx_book_identifiers_val ON book_identifiers (type, lower(val));

CREATE INDEX idx_book_identifiers_isbn
    ON book_identifiers (regexp_replace(upper(val), '[^0-9X]', '', 'g')) WHERE type = 'isbn';

-- Links that a token was given to receive or to send one file, for a few minutes. They stop
-- working with it.
CREATE TABLE file_links (
    -- Of the secret part of the link, which is not kept.
    ticket_hash text PRIMARY KEY,
    token_id    uuid NOT NULL REFERENCES api_tokens (id) ON DELETE CASCADE,
    -- The library that gets a new book, or else the book whose file it is.
    library_id  uuid REFERENCES libraries (id) ON DELETE CASCADE,
    book_id     uuid REFERENCES books (id) ON DELETE CASCADE,
    -- The file to receive. Null for a file to send.
    format      text,
    -- What to write in the record of a new book.
    record      jsonb,
    -- Whether the file replaces the one of the same format.
    replaces    boolean NOT NULL DEFAULT false,
    expires_at  timestamptz NOT NULL,
    CHECK ((library_id IS NULL) <> (book_id IS NULL)),
    CHECK (format IS NULL OR book_id IS NOT NULL)
);

CREATE INDEX idx_file_links_token ON file_links (token_id);

CREATE INDEX idx_file_links_library ON file_links (library_id);

CREATE INDEX idx_file_links_book ON file_links (book_id);

-- The secrets of assistants connected by signing in: a connection is a row of `api_tokens`,
-- without a secret there.
CREATE TABLE oauth_secrets (
    -- Of the secret, which is not kept.
    secret_hash  text PRIMARY KEY,
    token_id     uuid NOT NULL REFERENCES api_tokens (id) ON DELETE CASCADE,
    kind         text NOT NULL CHECK (kind IN ('code', 'access', 'refresh')),
    -- What the one who brings a code must know.
    redirect_uri text,
    challenge    text,
    expires_at   timestamptz NOT NULL,
    -- Codes and refresh tokens work once. Another use tells that they were stolen.
    used_at      timestamptz,
    CHECK ((kind = 'code') = (redirect_uri IS NOT NULL AND challenge IS NOT NULL))
);

CREATE INDEX idx_oauth_secrets_token ON oauth_secrets (token_id);

-- Tells whether a master key is that of the data. Only one row.
CREATE TABLE master_key_check (
    only_row  boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    proof     bytea NOT NULL,  -- opens with the key, and tells nothing about it
    -- A command is protecting everything with another key.
    changing  boolean NOT NULL DEFAULT false
);

-- The search and the list of changes follow a book once for all its people, tags, languages,
-- identifiers or values of columns, which are written together, and not once for each: a book
-- can have thousands of them.
CREATE FUNCTION book_search_parts_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM refresh_book_search(c.book_id) FROM (SELECT DISTINCT book_id FROM changed) c;
    RETURN NULL;
END $$;

CREATE FUNCTION book_parts_changed() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM book_has_changed(ARRAY(SELECT DISTINCT book_id FROM changed));
    RETURN NULL;
END $$;

DO $$
DECLARE
    part text;
    kind text[];
BEGIN
    FOREACH kind SLICE 1 IN ARRAY ARRAY[
        ['book_search', 'book_search_parts_changed'], ['book_changes', 'book_parts_changed']] LOOP
        FOREACH part IN ARRAY ARRAY['book_authors', 'book_tags', 'book_languages', 'book_roles',
                                    'book_identifiers', 'custom_column_values'] LOOP
            -- Only the first ones are searched.
            CONTINUE WHEN kind[1] = 'book_search'
                AND part IN ('book_roles', 'book_identifiers', 'custom_column_values');
            EXECUTE format('CREATE TRIGGER %I AFTER INSERT ON %I
                REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
                EXECUTE FUNCTION %I()', kind[1] || '_added', part, kind[2]);
            EXECUTE format('CREATE TRIGGER %I AFTER UPDATE ON %I
                REFERENCING NEW TABLE AS changed FOR EACH STATEMENT
                EXECUTE FUNCTION %I()', kind[1] || '_updated', part, kind[2]);
            EXECUTE format('CREATE TRIGGER %I AFTER DELETE ON %I
                REFERENCING OLD TABLE AS changed FOR EACH STATEMENT
                EXECUTE FUNCTION %I()', kind[1] || '_removed', part, kind[2]);
        END LOOP;
    END LOOP;
END $$;

-- Deleting a book looks for its problems.
CREATE INDEX import_problems_book_id_idx ON import_problems (book_id);
