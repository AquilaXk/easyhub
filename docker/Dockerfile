# syntax=docker/dockerfile:1.7
# Minimal self-hosted EasyHub daemon container.
# - Multi-stage build using the repository's pinned Rust toolchain (rust-toolchain.toml).
# - Non-root runtime user (UID/GID 10001).
# - Fail-closed exposure guard in /usr/local/bin/easyhub-entrypoint.sh: binding outside
#   loopback requires EASYHUB_AUTH_TOKEN (or EASYHUB_AUTH_TOKEN_FILE) >= 32 chars.

FROM rust:1.99.1-bookworm@sha256:e6f2cff35d0f309acf8433b4f05878ed77092602c5065cc81801177da0bb3a9c AS builder

WORKDIR /src

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
       ca-certificates \
       cmake \
       g++ \
       libssl-dev \
       pkg-config \
    && rm -rf /var/lib/apt/lists/*

COPY rust-toolchain.toml ./
# Compile-time include_str!/include_bytes! assets referenced outside native/ by native/core crates.
COPY apps/desktop/src/shared/native-ui-catalogs.json apps/desktop/src/shared/native-ui-catalogs.json
COPY src/defaults/agents.json src/defaults/agents.json
COPY src/rules/agent/40-cycle1-agent.md src/rules/agent/40-cycle1-agent.md
COPY src/rules/agent/43-title-agent.md src/rules/agent/43-title-agent.md
COPY src/runtime/agent/orchestrator/tools/graph-manifest.json src/runtime/agent/orchestrator/tools/graph-manifest.json
COPY src/runtime/effort-judge/model-manifest.json src/runtime/effort-judge/model-manifest.json
COPY src/runtime/memory/data/runtime-manifest.json src/runtime/memory/data/runtime-manifest.json
COPY src/runtime/shared/secret-search.json src/runtime/shared/secret-search.json
COPY native ./native

# shiguredo_libvpx reads LIBVPX_TARGET to select its prebuilt static libvpx archive on Debian bookworm.
RUN set -eu; \
    arch="$(uname -m)"; \
    case "$arch" in \
      x86_64) export LIBVPX_TARGET=ubuntu-22.04_x86_64 ;; \
      aarch64) export LIBVPX_TARGET=ubuntu-22.04_arm64 ;; \
    esac; \
    cargo build \
      --locked \
      --release \
      --manifest-path native/core/Cargo.toml \
      -p easyhub-cli \
      --bin easyhubd

FROM debian:bookworm-slim AS runtime

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
       ca-certificates \
       libssl3 \
       tzdata \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 --system easyhub \
    && useradd --uid 10001 --gid 10001 --system --home-dir /var/lib/easyhub --shell /usr/sbin/nologin easyhub \
    && mkdir -p /var/lib/easyhub/data/config /var/lib/easyhub/runtime /srv/easyhub/web \
    && chown -R 10001:10001 /var/lib/easyhub /srv/easyhub

COPY --from=builder --chmod=0755 /src/native/core/target/release/easyhubd /usr/local/bin/easyhubd
COPY --chmod=0755 docker/entrypoint.sh /usr/local/bin/easyhub-entrypoint.sh

ENV EASYHUB_BIND_HOST=127.0.0.1 \
    EASYHUB_HOME=/var/lib/easyhub/data \
    EASYHUB_DATA_DIR=/var/lib/easyhub/data \
    EASYHUB_CONFIG_DIR=/var/lib/easyhub/data/config \
    EASYHUB_RUNTIME_ROOT=/var/lib/easyhub/runtime \
    EASYHUB_WEB_UI_DIR=/srv/easyhub/web \
    EASYHUB_DAEMON_ALLOW_STDERR=1

WORKDIR /var/lib/easyhub

EXPOSE 8787

VOLUME ["/var/lib/easyhub/data"]

USER 10001:10001

HEALTHCHECK --interval=30s --timeout=5s --start-period=15s --retries=3 \
    CMD ["/usr/local/bin/easyhubd", "ctl", "status", "--json"]

ENTRYPOINT ["/usr/local/bin/easyhub-entrypoint.sh"]
CMD ["serve"]
