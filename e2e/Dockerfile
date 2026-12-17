# Image for the real CLI E2E tests (scripts/e2e-docker.sh).
#
# Build it locally or in CI and never push it to a registry. It contains vendor CLIs.
# mockdog does not redistribute them. CLI versions are pinned so a test run is repeatable.
# Change them with --build-arg (the script passes CLAUDE_CODE_VERSION, CODEX_VERSION,
# GEMINI_CLI_VERSION, OPENCODE_VERSION, AGY_URL and AGY_SHA512).

ARG RUST_IMAGE=rust:1.95-bookworm
ARG NODE_IMAGE=node:24-bookworm-slim

FROM ${NODE_IMAGE} AS node

FROM ${RUST_IMAGE}

ARG CLAUDE_CODE_VERSION=2.1.351
ARG CODEX_VERSION=0.178.0
ARG GEMINI_CLI_VERSION=0.74.0
# OpenCode 2 ships as @opencode/cli. The opencode-ai package is OpenCode 1.
ARG OPENCODE_VERSION=2.6.1
# Antigravity CLI 1.5.32. The official installer always takes the latest release, so the
# image downloads the archive the release manifest names and checks its SHA-512.
ARG AGY_URL=https://storage.googleapis.com/antigravity-public/antigravity-cli/1.5.32-6473668667244544/linux-x64/cli_linux_x64.tar.gz
ARG AGY_SHA512=f6ad9a71eaedf44327e9923336b5997566d2c42a960871b7dc900b38fd6a8087b37f5d2a69d155ef885292c76de655cd70d0c4c29c9e0f5592bb7f6895125545

# Node and npm for Codex, Gemini CLI (both Apache-2.0) and OpenCode (MIT).
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules/npm /usr/local/lib/node_modules/npm
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && npm install --global --no-fund --no-audit \
        "@openai/codex@${CODEX_VERSION}" "@google/gemini-cli@${GEMINI_CLI_VERSION}" \
        "@opencode/cli@${OPENCODE_VERSION}" \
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

RUN mkdir -p /home/e2e/.local/bin /tmp/agy \
    && curl -fsSL -o /tmp/agy/agy.tar.gz "${AGY_URL}" \
    && echo "${AGY_SHA512}  /tmp/agy/agy.tar.gz" | sha512sum -c - \
    && tar -xzf /tmp/agy/agy.tar.gz -C /tmp/agy antigravity \
    && mv /tmp/agy/antigravity /home/e2e/.local/bin/agy \
    && rm -r /tmp/agy

ENV PATH=/home/e2e/.local/bin:${PATH} \
    CARGO_HOME=/cache/cargo \
    CARGO_TARGET_DIR=/target \
    DISABLE_UPDATES=1

WORKDIR /src
