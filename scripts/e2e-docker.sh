#!/bin/sh
# Runs the real-CLI E2E tests in a Docker container built from e2e/Dockerfile.
#
# The container gets nothing from the host except the repo (read-only) and two volumes for
# the cargo cache and build output. No host home, no host /etc, no host processes. Tests
# run with --network none: the CLIs reach mockdog on loopback and nothing else.
#
# Usage: scripts/e2e-docker.sh [test name filter and libtest flags]
#   scripts/e2e-docker.sh                   # all E2E tests
#   scripts/e2e-docker.sh stop_hook         # only tests whose name contains "stop_hook"
#
# Pin other CLI versions with CLAUDE_CODE_VERSION=... CODEX_VERSION=... GEMINI_CLI_VERSION=...
# OPENCODE_VERSION=... in the environment. Antigravity CLI needs AGY_URL=... and AGY_SHA512=... together.
set -eu

cd "$(dirname "$0")/.."

image=mockdog-e2e:local
tests="--test claude_code_e2e --test codex_e2e --test gemini_cli_e2e --test antigravity_cli_e2e \
  --test opencode_e2e --test hook_bridge_e2e --test sandbox_e2e"

build_args=""
if [ -n "${CLAUDE_CODE_VERSION:-}" ]; then
  build_args="$build_args --build-arg CLAUDE_CODE_VERSION=$CLAUDE_CODE_VERSION"
fi
if [ -n "${CODEX_VERSION:-}" ]; then
  build_args="$build_args --build-arg CODEX_VERSION=$CODEX_VERSION"
fi
if [ -n "${OPENCODE_VERSION:-}" ]; then
  build_args="$build_args --build-arg OPENCODE_VERSION=$OPENCODE_VERSION"
fi
if [ -n "${GEMINI_CLI_VERSION:-}" ]; then
  build_args="$build_args --build-arg GEMINI_CLI_VERSION=$GEMINI_CLI_VERSION"
fi
if [ -n "${AGY_URL:-}" ] || [ -n "${AGY_SHA512:-}" ]; then
  if [ -z "${AGY_URL:-}" ] || [ -z "${AGY_SHA512:-}" ]; then
    echo "e2e-docker: set AGY_URL and AGY_SHA512 together" >&2
    exit 1
  fi
  build_args="$build_args --build-arg AGY_URL=$AGY_URL --build-arg AGY_SHA512=$AGY_SHA512"
fi

# shellcheck disable=SC2086
docker build --tag "$image" $build_args e2e

run() {
  network=$1
  shift
  docker run --rm \
    --network "$network" \
    --cap-drop ALL \
    --security-opt no-new-privileges \
    --volume "$PWD:/src:ro" \
    --volume mockdog-e2e-cache:/cache \
    --volume mockdog-e2e-target:/target \
    "$image" "$@"
}

# Build with network (crates.io), then test without it.
# shellcheck disable=SC2086
run bridge cargo test --locked -p mockdog $tests --no-run
# shellcheck disable=SC2086
run none cargo test --locked --offline -p mockdog $tests -- --ignored "$@"
