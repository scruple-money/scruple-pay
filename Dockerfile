# syntax=docker/dockerfile:1.7

# Stage 1: Build Svelte 5 static frontend bundle
FROM node:22-slim AS frontend-builder

WORKDIR /app/frontend

COPY frontend/package.json frontend/package-lock.json ./
RUN npm ci

COPY frontend/ ./
RUN npm run build

# Stage 2: Build Rust backend release binary with cached dependency layer
FROM rust:1-bookworm AS backend-builder

# Ensure git and CA certificates are present for fetching pinned git dependencies
# (e.g. `scruple-mint` crates pinned by commit rev in `backend/Cargo.toml`).
RUN apt-get update \
    && apt-get install -y --no-install-recommends git ca-certificates \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /app

# Cache dependency compilation using workspace manifests + minimal stubs
# (`sqisign-rs 0.6.1` and the pinned `scruple-mint` SIP-0002 crates are pure Rust;
# `blake3` and bundled SQLite compile with the C toolchain already included in `rust:1-bookworm`.)
COPY Cargo.toml Cargo.lock ./
COPY backend/Cargo.toml backend/Cargo.toml
RUN mkdir -p backend/src \
    && printf 'pub fn _stub() {}\n' > backend/src/lib.rs \
    && printf 'fn main() {}\n' > backend/src/main.rs \
    && cargo build --release --locked --bin scruplepay \
    && rm -rf backend/src \
        target/release/.fingerprint/scruplepay-* \
        target/release/deps/scruplepay-* \
        target/release/deps/libscruplepay-* \
        target/release/scruplepay

# Build actual backend binary with embedded SQLite migrations (`backend/migrations/*.sql`)
COPY backend/ backend/
RUN touch backend/src/lib.rs backend/src/main.rs \
    && cargo build --release --locked --bin scruplepay

# Stage 3: Minimal non-root runtime image (UID/GID 1000:1000 matches scruple-node)
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 1000 scruple \
    && useradd --uid 1000 --gid 1000 --home-dir /app --shell /usr/sbin/nologin scruple \
    && mkdir -p /app/frontend/dist /data /cookie \
    && chown -R 1000:1000 /app /data /cookie

WORKDIR /app

COPY --from=backend-builder --chown=1000:1000 /app/target/release/scruplepay /usr/local/bin/scruplepay
COPY --from=frontend-builder --chown=1000:1000 /app/frontend/dist /app/frontend/dist

ENV SCRUPLEPAY_BIND_ADDR=0.0.0.0:8080 \
    SCRUPLEPAY_DATA_DIR=/data \
    SCRUPLEPAY_STATIC_DIR=/app/frontend/dist \
    RUST_LOG=scruplepay=info,tower_http=info

USER 1000:1000

EXPOSE 8080

HEALTHCHECK --interval=15s --timeout=5s --start-period=10s --retries=3 \
    CMD curl -fsS http://127.0.0.1:8080/healthz >/dev/null || exit 1

ENTRYPOINT ["/usr/local/bin/scruplepay"]
