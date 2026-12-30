-- Whether the AI may write a summary and tags for the books that no source knows.
ALTER TABLE libraries ADD COLUMN completes_unknown boolean NOT NULL DEFAULT false;

-- Whether the title that the book was added with is only the name of its file. Null for those
-- added before.
ALTER TABLE books ADD COLUMN title_is_file_name boolean;
