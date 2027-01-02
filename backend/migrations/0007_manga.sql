-- Manga, which are read from right to left.
ALTER TABLE books DROP CONSTRAINT books_kind,
    ADD CONSTRAINT books_kind CHECK (kind IN ('book', 'comic', 'manga', 'newspaper', 'magazine'));

-- Null for that of the type. Both settings were always saved together: who only chose the double
-- page never said anything of the direction.
ALTER TABLE reader_settings ALTER COLUMN rtl DROP NOT NULL;
UPDATE reader_settings SET rtl = NULL WHERE NOT rtl;
