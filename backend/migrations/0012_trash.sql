-- A trashed book keeps its data and files, but is hidden everywhere except in
-- the trash of its library, until it is restored or purged.
ALTER TABLE books ADD COLUMN deleted_at timestamptz;
