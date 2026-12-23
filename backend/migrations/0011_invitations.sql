-- Création de compte sur invitation (inscriptions verrouillées : mode par
-- défaut). L'administrateur invite par e-mail ; l'invité reçoit un lien portant
-- un jeton unique, à usage unique et à durée limitée, puis fixe son nom et son
-- mot de passe.

-- Nom affiché, renseigné à l'acceptation d'une invitation ou à l'auto-inscription.
ALTER TABLE users ADD COLUMN IF NOT EXISTS name text;

CREATE TABLE invitations (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    token_hash      text NOT NULL UNIQUE, -- empreinte du jeton (le jeton en clair n'est pas stocké)
    email           citext NOT NULL,
    is_global_admin boolean NOT NULL DEFAULT false,
    library_id      uuid REFERENCES libraries(id) ON DELETE CASCADE,
    library_role    library_role,
    can_download    boolean NOT NULL DEFAULT false,
    expires_at      timestamptz NOT NULL,
    accepted_at     timestamptz, -- usage unique : renseigné à la consommation
    created_at      timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX invitations_email_idx ON invitations (email);
