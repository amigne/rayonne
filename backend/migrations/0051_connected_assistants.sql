-- An assistant that someone connected by signing in has the limits of an API token, but its
-- secrets change all the time. They are apart, below.
ALTER TABLE api_tokens
    ALTER COLUMN token_hash DROP NOT NULL,
    -- The address of the document that describes the assistant.
    ADD COLUMN client_id text,
    ADD CONSTRAINT api_tokens_secret CHECK ((token_hash IS NULL) = (client_id IS NOT NULL));

CREATE TABLE oauth_secrets (
    -- Of the secret, which is not kept.
    secret_hash  text PRIMARY KEY,
    token_id     uuid NOT NULL REFERENCES api_tokens (id) ON DELETE CASCADE,
    kind         text NOT NULL CHECK (kind IN ('code', 'access', 'refresh')),
    -- What the one who brings a code must know.
    redirect_uri text,
    challenge    text,
    expires_at   timestamptz NOT NULL,
    -- Codes and refresh tokens work once. Another use tells that they were stolen.
    used_at      timestamptz,
    CHECK ((kind = 'code') = (redirect_uri IS NOT NULL AND challenge IS NOT NULL))
);
CREATE INDEX idx_oauth_secrets_token ON oauth_secrets (token_id);
