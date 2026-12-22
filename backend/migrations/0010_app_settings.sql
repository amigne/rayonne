-- Réglages applicatifs modifiables à chaud par l'administrateur global.
-- Les valeurs non secrètes sont stockées en clair (`value`) ; les secrets
-- (clés d'API, etc.) sont chiffrés au repos (`value_enc`, AES-256-GCM sous la
-- clé maîtresse) et ne sont jamais renvoyés en clair par l'API.
CREATE TABLE app_settings (
    key        text PRIMARY KEY,
    value      text,
    value_enc  bytea,
    updated_at timestamptz NOT NULL DEFAULT now()
);
