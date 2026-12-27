-- Tells whether a master key is that of the data. Only one row.
CREATE TABLE master_key_check (
    only_row  boolean PRIMARY KEY DEFAULT true CHECK (only_row),
    proof     bytea NOT NULL,  -- opens with the key, and tells nothing about it
    -- A command is protecting everything with another key.
    changing  boolean NOT NULL DEFAULT false
);
