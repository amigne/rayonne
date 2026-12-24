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
