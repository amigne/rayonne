-- Jetons d'API personnels, révocables. Le jeton brut n'est jamais stocké :
-- seule son empreinte SHA-256 l'est (comme pour les sessions).
CREATE TABLE api_tokens (
    id           uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id      uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    name         text NOT NULL,
    token_hash   text NOT NULL UNIQUE,
    created_at   timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz,
    revoked      boolean NOT NULL DEFAULT false
);

CREATE INDEX idx_api_tokens_user ON api_tokens (user_id);
