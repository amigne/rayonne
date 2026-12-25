# Rayonne

Application web multi-utilisateur de gestion de bibliothèques d'ebooks, avec
import/export au format Calibre, stockage objet chiffré, consultation web,
annotations, recherche sémantique et recommandations.

- **Serveur / API :** Rust + Axum
- **Base de données :** PostgreSQL (plein texte, `pg_trgm`, `pgvector`)
- **Interface web :** Svelte, servie par le même binaire
- **Déploiement :** Docker Compose (images amd64 et arm64)
- **Licence :** AGPL-3.0-or-later, see [LICENSE](LICENSE)

[CHANGELOG.md](CHANGELOG.md) lists the changes. [AGENTS.md](AGENTS.md) explains how to
build, test and contribute.

> État : échafaudage du **Lot 0** (socle). Voir la feuille de route interne.

## Arborescence

```
backend/    serveur Rust + Axum, migrations SQL
frontend/   interface Svelte + Vite
Dockerfile, docker-compose.yml   déploiement
docker-compose.build.yml         construction de l'image depuis les sources
```

## Développement

Prérequis : Rust (stable), Node 22 + pnpm, PostgreSQL (ou via Docker), et
`poppler-utils` pour lire le texte, le titre et la couverture des PDF
(see [docs/search.md](docs/search.md) and [docs/uploads.md](docs/uploads.md)).

Filters, sorting and the reading status are described in
[docs/browsing.md](docs/browsing.md),
[docs/display.md](docs/display.md), imports and exports in
[docs/calibre.md](docs/calibre.md), completing records from
public sources or with AI in [docs/metadata.md](docs/metadata.md),
recommendations in [docs/recommendations.md](docs/recommendations.md).
Two-factor authentication, API tokens and reading applications (OPDS):
[docs/account-security.md](docs/account-security.md).

```bash
# 1. Configuration, avec une clé pour chiffrer les fichiers
cp .env.example .env
echo "RAYONNE_MASTER_KEY=$(openssl rand -hex 32)" >> .env

# 2. Base de données
docker compose up -d db

# 3. Backend (port 8080)
cd backend && cargo run

# 4. Frontend (port 5173, proxie /api vers 8080)
cd frontend && pnpm install && pnpm dev
```

## Production

Published images run on amd64 and arm64 without compiling anything. See
[docs/deployment.md](docs/deployment.md) for installing, backups and upgrades.

## Stockage objet

Les fichiers (livres, couvertures) sont chiffrés **côté client** (AES-256-GCM,
clé par objet enveloppée par la clé maîtresse) puis confiés à un dorsal de
stockage. Deux dorsaux sont disponibles :

- **Disque local** (par défaut) : `RAYONNE_STORAGE_DIR`.
- **S3-compatible** (AWS S3, MinIO, …) : activé dès que `RAYONNE_S3_BUCKET`
  est défini (voir `.env.example` pour les variables). Le bucket ne contient
  jamais que du chiffré, sous des noms d'objets neutres.

See [docs/encryption.md](docs/encryption.md) for the offline recovery key, the
change of master key, and the stored format.

### Migration du local vers S3

Les objets portent les mêmes noms (neutres) quel que soit le dorsal et le
chiffrement est identique (il dépend de la clé maîtresse, pas du dorsal). Pour
migrer un stockage local existant vers S3 :

1. Conserver la même `RAYONNE_MASTER_KEY`.
2. Copier le contenu de `RAYONNE_STORAGE_DIR` à la racine du bucket, en
   préservant les noms de fichiers (p. ex. `aws s3 sync ./data/objects
   s3://<bucket>/` ou `mc mirror` pour MinIO).
3. Définir les variables `RAYONNE_S3_*` puis redémarrer : les objets sont
   relus et déchiffrés à l'identique.

## Audit log

Sign-ins and changes to accounts, access, settings and books are recorded, and
kept for a year by default. See [docs/audit.md](docs/audit.md).

## Calibre folder on the server

Calibre libraries can be imported over WebDAV (e.g. Nextcloud). Importing from a
folder of the server itself is disabled by default. To enable it, create a
dedicated folder and set `RAYONNE_CALIBRE_DIR` to its path:

- Imports cannot leave this folder. Paths are relative to it.
- With Docker, mount the folder into the `app` container.

Any user can create a library, and can therefore import from this folder. Only
put in it what all users may read.

## Internationalisation

Interface en français et en anglais.
