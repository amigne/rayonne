# syntax=docker/dockerfile:1

# --- Web interface (Svelte) ---
# The same files for all architectures: built once, on the one of the builder.
FROM --platform=$BUILDPLATFORM node:22.23.2-slim AS frontend
WORKDIR /app/frontend
RUN corepack enable
# `packageManager` in package.json gives the version of pnpm.
COPY frontend/package.json frontend/pnpm-lock.yaml frontend/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY frontend/ ./
RUN pnpm build

# --- Server (Rust) ---
# Must be the same release of Debian as the runtime image, for the C library.
FROM rust:1.100.1-slim-trixie AS backend
WORKDIR /app/backend
# Dependencies first: they take most of the time and change less often.
COPY backend/Cargo.toml backend/Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs \
    && cargo build --release --locked && rm -r src
COPY backend/ ./
# Cargo compares dates, and those of the sources may be older.
RUN touch src/main.rs && cargo build --release --locked

# --- Runtime image ---
FROM debian:trixie-slim AS runtime
LABEL org.opencontainers.image.source="https://github.com/amigne/rayonne"
LABEL org.opencontainers.image.description="Multi-user library of ebooks"
LABEL org.opencontainers.image.licenses="AGPL-3.0-or-later"
WORKDIR /app
# Debian removes old versions of its packages, so pinning them would break the build.
# hadolint ignore=DL3008
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libjpeg-turbo-progs \
        poppler-utils tesseract-ocr tesseract-ocr-deu tesseract-ocr-eng tesseract-ocr-fra \
        tesseract-ocr-ita tesseract-ocr-spa \
    && rm -rf /var/lib/apt/lists/*
COPY --from=backend /app/backend/target/release/rayonne /usr/local/bin/rayonne
COPY --from=frontend /app/frontend/dist ./frontend/dist
# With a fixed number, so that volumes keep their owner from one image to the next.
# A new volume takes the owner of the folder that it covers.
RUN useradd --system --uid 10001 --user-group --no-create-home --shell /usr/sbin/nologin rayonne \
    && install -d -o rayonne -g rayonne /data /data/objects
ENV RAYONNE_BIND=0.0.0.0:8080
ENV RAYONNE_STATIC_DIR=/app/frontend/dist
EXPOSE 8080
USER rayonne
CMD ["rayonne"]
