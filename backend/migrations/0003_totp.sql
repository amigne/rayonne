-- Enrôlement TOTP en deux temps : le secret « en attente » n'est promu dans
-- `totp_secret` (second facteur actif) qu'après vérification d'un premier code.
ALTER TABLE users ADD COLUMN totp_pending_secret text;
