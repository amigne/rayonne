# syntax=docker/dockerfile:1

# --- Build de l'interface web (Svelte) ---
FROM node:22-slim AS frontend
WORKDIR /app/frontend
RUN corepack enable
COPY frontend/package.json frontend/pnpm-lock.yaml frontend/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY frontend/ ./
RUN pnpm build

# --- Build du serveur (Rust) ---
FROM rust:1-slim AS backend
WORKDIR /app/backend
COPY backend/ ./
RUN cargo build --release

# --- Image d'exécution ---
FROM debian:bookworm-slim AS runtime
WORKDIR /app
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates poppler-utils \
    && rm -rf /var/lib/apt/lists/*
COPY --from=backend /app/backend/target/release/rayonne /usr/local/bin/rayonne
COPY --from=frontend /app/frontend/dist ./frontend/dist
ENV RAYONNE_BIND=0.0.0.0:8080
ENV RAYONNE_STATIC_DIR=/app/frontend/dist
EXPOSE 8080
CMD ["rayonne"]
