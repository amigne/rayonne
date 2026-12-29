# syntax=docker/dockerfile:1@sha256:572cebbc2b15e6f84c077742952674889cb63cd5e9b80abdffcbe587b6f19183

# --- Web interface (Svelte) ---
# The same files for all architectures: built once, on the one of the builder.
FROM --platform=$BUILDPLATFORM node:22.23.2-slim@sha256:48e4b67d85f87bd551df43704e24d252f56cc5f8e9718841aace50f19948f0f9 AS frontend
WORKDIR /app/frontend
RUN corepack enable
# `packageManager` in package.json gives the version of pnpm.
COPY frontend/package.json frontend/pnpm-lock.yaml frontend/pnpm-workspace.yaml ./
RUN pnpm install --frozen-lockfile
COPY frontend/ ./
RUN pnpm build

# --- Server (Rust) ---
# Must be the same release of Debian as the runtime image, for the C library.
FROM rust:1.100.1-slim-trixie@sha256:ad7ede69a91f2774ba938f9beeb7971568f056854f269b7be7b27cfb4d72062e AS backend
WORKDIR /app/backend
# Dependencies first: they take most of the time and change less often.
COPY backend/Cargo.toml backend/Cargo.lock ./
RUN mkdir src && echo 'fn main() {}' > src/main.rs \
    && cargo build --release --locked && rm -r src
COPY backend/ ./
# Cargo compares dates, and those of the sources may be older.
RUN touch src/main.rs && cargo build --release --locked
# What the notices are made from.
RUN cargo metadata --format-version 1 --locked \
        --filter-platform "$(rustc --print host-tuple)" > /app/metadata.json \
    && cp -R "$(rustc --print sysroot)/share/doc/rust" /app/rust

# --- Licences and copyrights of what the image has from others ---
FROM frontend AS notices
COPY --from=backend /usr/local/cargo/registry/src /usr/local/cargo/registry/src
COPY --from=backend /app/metadata.json /app/metadata.json
RUN node notices.ts < /app/metadata.json >> dist/notices.txt

# --- Runtime image ---
FROM debian:trixie-slim@sha256:faa19aad47c2bab02ff384beff2e98af8a452d6a089015a639b502e123d48979 AS runtime
LABEL org.opencontainers.image.source="https://github.com/amigne/rayonne"
LABEL org.opencontainers.image.description="Multi-user library of ebooks"
LABEL org.opencontainers.image.licenses="AGPL-3.0-or-later"
WORKDIR /app
# Debian removes old versions of its packages, so pinning them would break the build.
# hadolint ignore=DL3008
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates libjpeg-turbo-progs \
        poppler-utils qpdf tesseract-ocr tesseract-ocr-deu tesseract-ocr-eng tesseract-ocr-fra \
        tesseract-ocr-ita tesseract-ocr-spa \
    && rm -rf /var/lib/apt/lists/* \
    && mkdir -p /usr/share/rayonne/pp-ocr
# The models that read difficult scans again, published by PaddlePaddle under the licence
# Apache 2.0. The server checks them too (`backend/src/scans/paddle.rs`), and
# `.github/get-models.sh` reads these lines. `ADD` would give their mode to a new folder too.
ADD --chmod=644 --checksum=sha256:d73e0058b7a8086bbd57f3d10b8bcd4ff95363f67e06e2762b5e814fe9c9410e \
    https://huggingface.co/PaddlePaddle/PP-OCRv6_small_det_onnx/resolve/28fe5895c24fd108c19eb3e8479f4ab385fbfc62/inference.onnx \
    /usr/share/rayonne/pp-ocr/det.onnx
ADD --chmod=644 --checksum=sha256:5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634 \
    https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.onnx \
    /usr/share/rayonne/pp-ocr/rec.onnx
ADD --chmod=644 --checksum=sha256:ab078671bb49f06228eadccd34f1bb501e157f7a047095ffb943ba81512c77d1 \
    https://huggingface.co/PaddlePaddle/PP-OCRv6_small_rec_onnx/resolve/b8f84f0b80c529de40b4fbb3544b84fa7233a513/inference.yml \
    /usr/share/rayonne/pp-ocr/rec.yml
COPY --from=backend /app/backend/target/release/rayonne /usr/local/bin/rayonne
COPY --from=notices /app/frontend/dist ./frontend/dist
# Debian has those of its packages in the folders next to this one.
COPY LICENSE /usr/share/doc/rayonne/
COPY --from=backend /app/rust /usr/share/doc/rayonne/rust
RUN ln -s /app/frontend/dist/notices.txt /usr/share/doc/rayonne/notices.txt
# With a fixed number, so that volumes keep their owner from one image to the next.
# A new volume takes the owner of the folder that it covers.
RUN useradd --system --uid 10001 --user-group --no-create-home --shell /usr/sbin/nologin rayonne \
    && install -d -o rayonne -g rayonne /data /data/objects
ENV RAYONNE_BIND=0.0.0.0:8080
ENV RAYONNE_STATIC_DIR=/app/frontend/dist
EXPOSE 8080
USER rayonne
CMD ["rayonne"]
