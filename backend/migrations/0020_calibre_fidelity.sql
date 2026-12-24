-- What Calibre knows and Rayonne did not keep, for exports without losses.

-- Calibre's own rating of a book, in half stars. Users have theirs in
-- `appreciations`.
ALTER TABLE books ADD COLUMN calibre_rating smallint;

ALTER TABLE series ADD COLUMN link text NOT NULL DEFAULT '';
ALTER TABLE publishers ADD COLUMN link text NOT NULL DEFAULT '';
ALTER TABLE tags ADD COLUMN link text NOT NULL DEFAULT '';

ALTER TABLE custom_columns ADD COLUMN editable boolean NOT NULL DEFAULT true;
-- Order of the values of a book, and number in the series for series columns.
ALTER TABLE custom_column_values ADD COLUMN position integer NOT NULL DEFAULT 0;
ALTER TABLE custom_column_values ADD COLUMN extra double precision;

-- Calibre writes the commas of author names as `|`, and unknown dates as the
-- year 101. Imports now read both properly.
UPDATE authors a SET name = replace(name, '|', ',')
WHERE name LIKE '%|%' AND NOT EXISTS (
    SELECT 1 FROM authors b
    WHERE b.library_id = a.library_id AND b.name = replace(a.name, '|', ',')
);
UPDATE books SET pubdate = NULL WHERE pubdate < '0102-01-01 00:00:00+00';
