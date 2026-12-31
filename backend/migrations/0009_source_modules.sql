-- The source modules that the administrator connected: programs that find books in other
-- catalogues. Their keys are among the settings, encrypted.
CREATE TABLE source_modules (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    url         text NOT NULL,
    -- What it says of itself, once checked.
    description jsonb NOT NULL,
    checked_at  timestamptz NOT NULL DEFAULT now(),
    enabled     boolean NOT NULL DEFAULT true,
    -- Whether new books are completed with it.
    completes   boolean NOT NULL DEFAULT false,
    created_at  timestamptz NOT NULL DEFAULT now(),
    -- It stays after that, without its address, to name what it gave.
    removed_at  timestamptz
);
