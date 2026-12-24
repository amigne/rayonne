-- Annotations, ratings and reviews are private until their author shares them
-- with the library. This includes the ones that exist already.
ALTER TABLE annotations ADD COLUMN shared boolean NOT NULL DEFAULT false;
ALTER TABLE appreciations ADD COLUMN shared boolean NOT NULL DEFAULT false;

-- Shared annotations are looked up by book.
CREATE INDEX idx_annotations_shared ON annotations (book_id) WHERE shared;
