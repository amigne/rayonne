-- Keeps whether a custom column of Calibre is normalized, which decides the tables that
-- an export creates.
ALTER TABLE custom_columns ADD COLUMN normalized boolean NOT NULL DEFAULT true;
