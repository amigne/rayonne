-- Tokens that the language model used each month, to limit them.
CREATE TABLE ai_usage (
    -- First day of the month, in UTC.
    month   date NOT NULL,
    -- NULL for the whole server, including accounts deleted since.
    user_id uuid REFERENCES users (id) ON DELETE CASCADE,
    tokens  bigint NOT NULL DEFAULT 0,
    UNIQUE NULLS NOT DISTINCT (month, user_id)
);
