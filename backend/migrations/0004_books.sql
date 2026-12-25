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
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    name       text NOT NULL,
    sort       text,
    UNIQUE (library_id, name)
);

CREATE TABLE publishers (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    name       text NOT NULL,
    sort       text,
    UNIQUE (library_id, name)
);

CREATE TABLE languages (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    code       text NOT NULL,              -- code ISO 639-2 (lang_code chez Calibre)
    UNIQUE (library_id, code)
);

CREATE TABLE tags (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    name       text NOT NULL,
    UNIQUE (library_id, name)
);

CREATE TABLE books (
    id               uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id       uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    calibre_id       bigint,               -- its id in Calibre
    calibre_uuid     text,                 -- its uuid in Calibre, to find duplicates
    title            text NOT NULL,
    title_sort       text,
    author_sort      text,
    series_id        uuid REFERENCES series(id) ON DELETE SET NULL,
    series_index     double precision NOT NULL DEFAULT 1.0,
    publisher_id     uuid REFERENCES publishers(id) ON DELETE SET NULL,
    pubdate          timestamptz,
    added_at         timestamptz NOT NULL DEFAULT now(),  -- « timestamp » chez Calibre
    last_modified    timestamptz NOT NULL DEFAULT now(),
    isbn             text,
    comments         text,
    has_cover        boolean NOT NULL DEFAULT false,
    cover_object_key text,                 -- neutral name in the encrypted storage
    UNIQUE (library_id, calibre_uuid)
);

CREATE INDEX idx_books_library ON books (library_id);
CREATE INDEX idx_books_series ON books (series_id);

CREATE TABLE book_authors (
    book_id   uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    author_id uuid NOT NULL REFERENCES authors(id) ON DELETE CASCADE,
    position  integer NOT NULL DEFAULT 0,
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

-- Identifiants externes : isbn, amazon, google, doi…
CREATE TABLE book_identifiers (
    book_id uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    type    text NOT NULL,
    val     text NOT NULL,
    PRIMARY KEY (book_id, type)
);

-- Files: a book can have several formats.
-- object_key is the neutral name in the encrypted storage (NULL until it is uploaded).
CREATE TABLE book_formats (
    id            uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    book_id       uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    format        text NOT NULL,           -- EPUB, PDF, CBZ, CBR…
    original_name text NOT NULL,           -- name without extension (data.name in Calibre)
    file_size     bigint NOT NULL DEFAULT 0,
    object_key    text,
    sha256        text,                    -- hash of the content before encryption, to find duplicates
    UNIQUE (book_id, format)
);

-- Custom columns of Calibre, kept for the exports.
CREATE TABLE custom_columns (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    library_id  uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    label       text NOT NULL,             -- technical name (#label)
    name        text NOT NULL,             -- name that is shown
    datatype    text NOT NULL,             -- text, comments, int, float, bool, datetime, rating, enumeration, series…
    is_multiple boolean NOT NULL DEFAULT false,
    display     jsonb NOT NULL DEFAULT '{}'::jsonb,
    UNIQUE (library_id, label)
);

CREATE TABLE custom_column_values (
    id        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    column_id uuid NOT NULL REFERENCES custom_columns(id) ON DELETE CASCADE,
    book_id   uuid NOT NULL REFERENCES books(id) ON DELETE CASCADE,
    value     text NOT NULL                -- valeur brute ; plusieurs lignes si is_multiple
);

CREATE INDEX idx_ccv_column ON custom_column_values (column_id);
CREATE INDEX idx_ccv_book ON custom_column_values (book_id);
