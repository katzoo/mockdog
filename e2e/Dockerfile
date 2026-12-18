# Image for the real CLI E2E tests (scripts/e2e-docker.sh).
#
# Build it locally or in CI and never push it to a registry. It contains vendor CLIs.
# mockdog does not redistribute them. CLI versions are pinned so a test run is repeatable.
# Change them with --build-arg (the script passes CLAUDE_CODE_VERSION, CODEX_VERSION,
# GEMINI_CLI_VERSION, OPENCODE_VERSION, AGY_URL and AGY_SHA512).

ARG RUST_IMAGE=rust:1.100-trixie
ARG NODE_IMAGE=node:24-trixie-slim

FROM ${NODE_IMAGE} AS node

FROM ${RUST_IMAGE}

ARG CLAUDE_CODE_VERSION=2.1.352
ARG CODEX_VERSION=0.179.0
ARG GEMINI_CLI_VERSION=0.74.1
# OpenCode 2 ships as @opencode/cli. The opencode-ai package is OpenCode 1.
ARG OPENCODE_VERSION=2.6.4
# Antigravity CLI 1.6.0. The official installer always takes the latest release, so the
# image downloads the archive the release manifest names and checks its SHA-512.
ARG AGY_URL=https://storage.googleapis.com/antigravity-public/antigravity-cli/1.6.0-6289397793030144/linux-x64/cli_linux_x64.tar.gz
ARG AGY_SHA512=213ec4765c6d34a570a65755ab67ffb3f64888be7481e2359873aaaa828a99bda23e8b982375a560d05026b52fa12a4750e791b129b78659a35a4fc0669ca843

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
