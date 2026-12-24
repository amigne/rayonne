-- Answers of public bibliographic sources that allow keeping them, so that they
-- are not asked the same twice. Nothing tells who asked.
CREATE TABLE source_answers (
    url        text PRIMARY KEY,
    answer     text NOT NULL,
    expires_at timestamptz NOT NULL
);
CREATE INDEX idx_source_answers_expiry ON source_answers (expires_at);
