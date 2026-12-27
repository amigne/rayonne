-- What a token can do, where, and until when. Those that exist keep all the rights of their
-- owner: `rights` is null.
ALTER TABLE api_tokens
    ADD COLUMN rights text[],
    ADD COLUMN all_libraries boolean NOT NULL DEFAULT true,
    ADD COLUMN expires_at timestamptz;

-- Those that it reaches, unless it reaches all of them. When they are deleted, it reaches
-- nothing.
CREATE TABLE api_token_libraries (
    token_id uuid NOT NULL REFERENCES api_tokens(id) ON DELETE CASCADE,
    library_id uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    PRIMARY KEY (token_id, library_id)
);
CREATE INDEX api_token_libraries_library ON api_token_libraries (library_id);
