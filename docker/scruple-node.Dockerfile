# syntax=docker/dockerfile:1.7

# Embedded upstream Scruple validating node (zero modifications to Scruple)
ARG SCRUPLE_REPO=https://github.com/scruple-money/scruple.git
ARG SCRUPLE_REF=v0.0.2

# Stage 1: Build upstream `scruple` CLI/node binary from source (no GUI deps)
FROM rust:1-bookworm AS builder

ARG SCRUPLE_REPO
ARG SCRUPLE_REF

RUN apt-get update \
    && apt-get install -y --no-install-recommends cmake g++ pkg-config git \
    && rm -rf /var/lib/apt/lists/*

WORKDIR /src

RUN git clone --depth 1 --branch "${SCRUPLE_REF}" "${SCRUPLE_REPO}" . \
    || (git clone "${SCRUPLE_REPO}" . && git checkout "${SCRUPLE_REF}")

RUN cargo build --release --bin scruple --locked

# Stage 2: Minimal non-root runtime image (UID/GID 1000:1000 matches scruple-pay
# so the shared mode-0600 RPC .cookie file is readable across both containers)
FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 1000 scruple \
    && useradd --uid 1000 --gid 1000 --home-dir /data --shell /usr/sbin/nologin scruple \
    && mkdir -p /data /cookie \
    && chown -R 1000:1000 /data /cookie

COPY --from=builder --chown=1000:1000 /src/target/release/scruple /usr/local/bin/scruple
COPY --chown=1000:1000 docker/scruple-node-entrypoint.sh /usr/local/bin/scruple-node-entrypoint.sh
RUN chmod 0755 /usr/local/bin/scruple-node-entrypoint.sh

ENV SCRUPLE_NETWORK=mainnet \
    SCRUPLE_P2P_PORT=18333 \
    SCRUPLE_RPC_PORT=18332 \
    SCRUPLE_DATA_DIR=/data \
    SCRUPLE_RPC_COOKIE=/cookie/.cookie

USER 1000:1000

WORKDIR /data

# P2P ports (mainnet/devnet: 18333, testnet: 28333). RPC stays internal to Docker network.
EXPOSE 18333 28333

HEALTHCHECK --interval=15s --timeout=5s --start-period=20s --retries=5 \
    CMD scruple info --rpc "127.0.0.1:${SCRUPLE_RPC_PORT:-18332}" --cookie "${SCRUPLE_RPC_COOKIE:-/cookie/.cookie}" >/dev/null || exit 1

ENTRYPOINT ["/usr/local/bin/scruple-node-entrypoint.sh"]
