-- The index of a primary key refuses rows with long texts, such as many names told to be
-- different.
ALTER TABLE distinct_names DROP CONSTRAINT distinct_names_pkey;

CREATE INDEX idx_distinct_names ON distinct_names (library_id, field);
