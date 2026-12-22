-- Socle Lot 0 : comptes, bibliothèques et droits (par utilisateur × bibliothèque).

CREATE EXTENSION IF NOT EXISTS citext;

CREATE TABLE users (
    id              uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    email           citext NOT NULL UNIQUE,
    password_hash   text NOT NULL,
    totp_secret     text,
    is_global_admin boolean NOT NULL DEFAULT false,
    created_at      timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE libraries (
    id         uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    name       text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TYPE library_role AS ENUM ('read', 'read_write', 'admin');

-- Appartenance d'un utilisateur à une bibliothèque, avec son rôle et ses
-- capacités. Le téléchargement est un droit distinct (cf. cahier des charges).
CREATE TABLE library_members (
    user_id      uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    library_id   uuid NOT NULL REFERENCES libraries(id) ON DELETE CASCADE,
    role         library_role NOT NULL DEFAULT 'read',
    can_download boolean NOT NULL DEFAULT false,
    created_at   timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, library_id)
);
