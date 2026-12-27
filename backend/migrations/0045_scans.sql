-- Pages that are only images, whose text is recognised by the server.
ALTER TABLE libraries ADD COLUMN reads_scans boolean NOT NULL DEFAULT true;

ALTER TABLE book_formats
    -- The object whose pages were looked at, as `text_key`.
    ADD COLUMN scan_key text,
    -- Files that were there before are only read when someone asks for it.
    ADD COLUMN scan_new boolean NOT NULL DEFAULT false;
ALTER TABLE book_formats ALTER COLUMN scan_new SET DEFAULT true;

-- What the background work can use, for the server to know. Without a row, nothing waits.
CREATE TABLE ocr_engines (
    name text PRIMARY KEY,
    version text NOT NULL,
    languages text[] NOT NULL
);

-- Files with pages to read.
CREATE TABLE scans (
    book_id uuid NOT NULL,
    format text NOT NULL,
    -- `left` until someone asks for it, `language` if its language is not installed.
    state text NOT NULL CHECK (state IN ('waiting', 'done', 'left', 'language')),
    by_hand boolean NOT NULL DEFAULT false,
    queued_at timestamptz NOT NULL DEFAULT clock_timestamp(),
    -- The first and the last pages were read, or could not be.
    ends_read boolean NOT NULL DEFAULT false,
    -- As Tesseract names them, such as `fra+eng`. Null until it is known.
    language text,
    missing text,
    PRIMARY KEY (book_id, format),
    FOREIGN KEY (book_id, format) REFERENCES book_formats (book_id, format) ON DELETE CASCADE
);
CREATE INDEX scans_waiting ON scans (by_hand, ends_read, queued_at) WHERE state = 'waiting';

CREATE TABLE scan_pages (
    book_id uuid NOT NULL,
    format text NOT NULL,
    -- From 1: a page of a PDF, or one of the pictures of an EPUB.
    page integer NOT NULL,
    -- As in `passages`.
    location jsonb NOT NULL,
    -- Longest side of the image to read, in pixels.
    side integer NOT NULL,
    is_end boolean NOT NULL,
    -- The file has a text for this page, but in fonts that do not say which letters they draw.
    is_garbled boolean NOT NULL DEFAULT false,
    -- The rest of the book has text: this can be an illustration.
    may_be_picture boolean NOT NULL DEFAULT false,
    state text NOT NULL DEFAULT 'waiting' CHECK (state IN ('waiting', 'read', 'picture', 'failed')),
    tries smallint NOT NULL DEFAULT 0,
    engine text,
    engine_version text,
    language text,
    -- {"width", "height", "lines": [[paragraph, [[x, y, width, height, confidence, "word"]]]]}
    words jsonb,
    -- From 0 to 100.
    confidence real,
    PRIMARY KEY (book_id, format, page),
    FOREIGN KEY (book_id, format) REFERENCES scans ON DELETE CASCADE
);

-- It was recognised from an image.
ALTER TABLE passages ADD COLUMN recognised boolean NOT NULL DEFAULT false;
