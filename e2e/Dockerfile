# Image for the real CLI E2E tests (scripts/e2e-docker.sh).
#
# Build it locally or in CI and never push it to a registry. It contains vendor CLIs.
# mockdog does not redistribute them. CLI versions are pinned so a test run is repeatable.
# Change them with --build-arg (the script passes CLAUDE_CODE_VERSION, CODEX_VERSION and
# GEMINI_CLI_VERSION).

ARG RUST_IMAGE=rust:1.95-bookworm
ARG NODE_IMAGE=node:24-bookworm-slim

FROM ${NODE_IMAGE} AS node

FROM ${RUST_IMAGE}

ARG CLAUDE_CODE_VERSION=2.1.351
ARG CODEX_VERSION=0.178.0
ARG GEMINI_CLI_VERSION=0.74.0

# Node and npm for Codex and Gemini CLI. Both are Apache-2.0.
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules/npm /usr/local/lib/node_modules/npm
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && npm install --global --no-fund --no-audit \
        "@openai/codex@${CODEX_VERSION}" "@google/gemini-cli@${GEMINI_CLI_VERSION}" \
    && npm cache clean --force

# Non-root user: Claude Code refuses bypassPermissions as root.
# /etc/mockdog-e2e-image marks this image. The E2E tests refuse to run without it.
RUN useradd --create-home --uid 1000 --shell /bin/sh e2e \
    && mkdir -p /cache /target \
    && chown e2e:e2e /cache /target \
    && touch /etc/mockdog-e2e-image

USER e2e

# Official native installer, pinned version.
RUN curl -fsSL https://claude.ai/install.sh | bash -s "${CLAUDE_CODE_VERSION}"

ENV PATH=/home/e2e/.local/bin:${PATH} \
    CARGO_HOME=/cache/cargo \
    CARGO_TARGET_DIR=/target \
    DISABLE_UPDATES=1

WORKDIR /src
