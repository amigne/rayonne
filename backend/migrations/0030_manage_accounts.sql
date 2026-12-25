-- Someone whose account is deactivated cannot use it, but loses nothing.
ALTER TABLE users ADD COLUMN deactivated_at timestamptz;

-- Stored files of deleted libraries, until they are removed from storage.
CREATE TABLE discarded_files (
    object_key text PRIMARY KEY
);
