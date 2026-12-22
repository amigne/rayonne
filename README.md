# Rayonne

Application web multi-utilisateur de gestion de bibliothèques d'ebooks, avec
import/export au format Calibre, stockage objet chiffré, consultation web,
annotations, recherche sémantique et recommandations.

- **Serveur / API :** Rust + Axum
- **Base de données :** PostgreSQL (plein texte, `pg_trgm`, `pgvector`)
- **Interface web :** Svelte, servie par le même binaire
- **Déploiement :** Docker Compose (images amd64 et arm64)
- **Licence :** AGPL-3.0

> État : échafaudage du **Lot 0** (socle). Voir la feuille de route interne.

## Arborescence

```
backend/    serveur Rust + Axum, migrations SQL
frontend/   interface Svelte + Vite
Dockerfile, docker-compose.yml   déploiement
```

## Développement

Prérequis : Rust (stable), Node 22 + pnpm, PostgreSQL (ou via Docker).

```bash
# 1. Base de données
docker compose up -d db

# 2. Backend (port 8080)
cp .env.example .env
cd backend && cargo run

# 3. Frontend (port 5173, proxie /api vers 8080)
cd frontend && pnpm install && pnpm dev
```

## Production

```bash
docker compose up --build
```

L'application est alors disponible sur `http://localhost:8080` (interface web
et API servies par le même binaire).

## Internationalisation

Interface en français et en anglais.
